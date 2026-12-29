import type { Context } from "@deepseek-ai/cordis";
import { FsError } from "@deepseek-ai/dsh-fs";
import type { FsInfo, FsTarget, FsWriteIntent } from "@deepseek-ai/dsh-fs";
import { ToolArgsError, defineTool } from "@deepseek-ai/dsh-tools";
import type { DiffResultView, FileDiff, GenericCallView, ToolResult } from "@deepseek-ai/dsh-tools";
import type { CallEnvironment } from "./environment.js";
import { runKit, splitLines } from "./kit.js";
import { PATCH_DIFF_META_MAX_BYTES, computeBoundedHunkDiffs, diffsFromMeta } from "./patch-diff.js";
import { PatchSandboxController } from "./sandbox.js";
import type { FsEscalationArgs } from "./sandbox.js";

type PatchOp =
  | { symbol: string; lines: string[] }
  | { beforeSymbol: string; lines: string[] }
  | { afterSymbol: string; lines: string[] }
  | { from: string; to?: string; lines: string[] }
  | { before: string; lines: string[] }
  | { after: string; lines: string[] }
  | { in?: string; find: string; replace: string; all?: boolean }
  | {
      in?: string;
      ast: string;
      rewrite: string;
      all?: boolean;
      selector?: string;
      strictness?: "cst" | "smart" | "ast" | "relaxed" | "signature" | "template";
    };

interface FileEditsSpec {
  path: string;
  edits: PatchOp[];
}

interface PatchArgs extends FsEscalationArgs {
  files: FileEditsSpec[];
  allowSyntaxErrors?: boolean;
}

interface KitEditSummary {
  oldRange: string;
  newRange: string;
  removed: number;
  added: number;
  delta: number;
  skipped?: boolean;
}

interface KitSyntaxWarning {
  before: number;
  after: number;
  lines: number[];
}

interface KitFileStageSummary {
  path: string;
  applied: number;
  skipped: number;
  totalLines?: number;
  netDelta: number;
  syntaxWarning?: KitSyntaxWarning;
  afterContent?: string;
  edits: KitEditSummary[];
}

interface KitStageResponse {
  ok: boolean;
  skipped: boolean;
  files: KitFileStageSummary[];
  error?: string;
}

const REF_RE = /^[1-9]\d*#[0-9a-fA-F]{3}$/;

const PATCH_OP_SCHEMA = {
  oneOf: [
    {
      type: "object" as const,
      additionalProperties: false,
      description:
        "Replace or delete (lines: []) a symbol span cleanly including attributes and doc comments.",
      properties: {
        symbol: {
          type: "string" as const,
          required: true as const,
          description:
            'Exact symbol or qualifiedName from outline (e.g. "Class.method" in TS/Py, "Engine::run" in Rust).',
        },
        lines: {
          type: "array" as const,
          required: true as const,
          items: { type: "string" as const },
          description: "Replacement lines (empty array deletes the symbol).",
        },
      },
    },
    {
      type: "object" as const,
      additionalProperties: false,
      description: "Insert lines immediately before a symbol.",
      properties: {
        beforeSymbol: {
          type: "string" as const,
          required: true as const,
          description: "Exact symbol or qualifiedName from outline to insert before.",
        },
        lines: {
          type: "array" as const,
          required: true as const,
          items: { type: "string" as const },
        },
      },
    },
    {
      type: "object" as const,
      additionalProperties: false,
      description: "Insert lines immediately after a symbol.",
      properties: {
        afterSymbol: {
          type: "string" as const,
          required: true as const,
          description: "Exact symbol or qualifiedName from outline to insert after.",
        },
        lines: {
          type: "array" as const,
          required: true as const,
          items: { type: "string" as const },
        },
      },
    },
    {
      type: "object" as const,
      additionalProperties: false,
      description:
        "Replace or delete (lines: []) a verified 1-based inclusive line#hash span (use for local blocks; prefer { symbol } from outline for whole declarations).",
      properties: {
        from: {
          type: "string" as const,
          required: true as const,
          description: 'Start ref "line#hash" (e.g. "42#a7f").',
        },
        to: {
          type: "string" as const,
          description: 'Inclusive end ref "line#hash". Omit for a single line.',
        },
        lines: {
          type: "array" as const,
          required: true as const,
          items: { type: "string" as const },
        },
      },
    },
    {
      type: "object" as const,
      additionalProperties: false,
      description: "Insert lines immediately before a verified line#hash ref.",
      properties: {
        before: {
          type: "string" as const,
          required: true as const,
          description: 'Anchor ref "line#hash".',
        },
        lines: {
          type: "array" as const,
          required: true as const,
          items: { type: "string" as const },
        },
      },
    },
    {
      type: "object" as const,
      additionalProperties: false,
      description: "Insert lines immediately after a verified line#hash ref.",
      properties: {
        after: {
          type: "string" as const,
          required: true as const,
          description: 'Anchor ref "line#hash".',
        },
        lines: {
          type: "array" as const,
          required: true as const,
          items: { type: "string" as const },
        },
      },
    },
    {
      type: "object" as const,
      additionalProperties: false,
      description: "Literal find/replace, optionally scoped inside a symbol.",
      properties: {
        in: {
          type: "string" as const,
          description: "Optional symbol name to scope the search to.",
        },
        find: {
          type: "string" as const,
          required: true as const,
          description:
            "Short single-line unique literal anchor to replace (use symbol or from/to for multi-line spans).",
        },
        replace: {
          type: "string" as const,
          required: true as const,
          description: "Replacement text.",
        },
        all: {
          type: "boolean" as const,
          description: "Replace all matches instead of requiring uniqueness. Default false.",
        },
      },
    },
    {
      type: "object" as const,
      additionalProperties: false,
      description:
        "Tree-sitter AST pattern rewrite with metavariables ($VAR, $$$ARGS), optionally scoped inside a symbol.",
      properties: {
        in: {
          type: "string" as const,
          description: "Optional symbol name to scope the AST rewrite to.",
        },
        ast: {
          type: "string" as const,
          required: true as const,
          description:
            'AST pattern in target language syntax with optional $VAR / $$$ARGS metavariables (e.g. "oldApi($A, $B)").',
        },
        rewrite: {
          type: "string" as const,
          required: true as const,
          description:
            'Replacement template referencing captured metavariables (e.g. "newApi({ b: $B, a: $A })").',
        },
        all: {
          type: "boolean" as const,
          description: "Rewrite all AST matches instead of requiring uniqueness. Default false.",
        },
        selector: {
          type: "string" as const,
          description:
            "Optional tree-sitter node kind selector for non-statement fragment patterns.",
        },
        strictness: {
          type: "string" as const,
          enum: ["cst", "smart", "ast", "relaxed", "signature", "template"] as const,
          description: 'Match strictness ("smart" default).',
        },
      },
    },
  ] as const,
};

export function applyPatchTool(ctx: Context, env: CallEnvironment): void {
  const sandbox = new PatchSandboxController(ctx);
  const diffsByArgs = new WeakMap<object, FileDiff[]>();

  ctx.tools.register(
    defineTool({
      name: "patch",
      description:
        "Atomically verify and apply edits to one or more existing UTF-8 text files. Prefer { symbol } (from outline) for whole-declaration replace/delete, { from, to } line#hash (from read/grep/ast_grep) for local blocks, before/after for insertions, literal or symbol-scoped find/replace, and tree-sitter AST rewrites ({ ast, rewrite }). All files and ops are verified before any file is written; hash mismatches report drift hints and closest lines, and edits that introduce new tree-sitter syntax errors are rejected atomically unless allowSyntaxErrors: true.",
      parameters: {
        files: {
          type: "array",
          required: true,
          description: "One or more files and their edits, verified atomically before writing.",
          items: {
            type: "object",
            additionalProperties: false,
            properties: {
              path: { type: "string", required: true },
              edits: {
                type: "array",
                required: true,
                description:
                  "Non-overlapping edits for this file (merge adjacent ranges; prefer { symbol } from outline for whole declarations, from/to line#hash for local blocks, and before/after for insertions).",
                items: PATCH_OP_SCHEMA,
              },
            },
          },
        },
        allowSyntaxErrors: {
          type: "boolean",
          description:
            "Allow writing files even when the edit introduces new tree-sitter syntax errors (default false). Use only for intentional partial edits or tree-sitter grammar limitations.",
        },
        ...sandbox.schemaFields(),
      },
      output: {
        schema: {
          type: "object",
          additionalProperties: false,
          properties: {
            ok: { type: "boolean", required: true },
            skipped: { type: "boolean", required: true },
            affectedPaths: { type: "array", required: true, items: { type: "string" } },
            files: {
              type: "array",
              required: true,
              items: {
                type: "object",
                additionalProperties: false,
                properties: {
                  path: { type: "string", required: true },
                  applied: { type: "integer", required: true },
                  skipped: { type: "integer", required: true },
                  totalLines: { type: "integer" },
                  netDelta: { type: "integer", required: true },
                  syntaxWarning: {
                    type: "object",
                    additionalProperties: false,
                    properties: {
                      before: { type: "integer", required: true },
                      after: { type: "integer", required: true },
                      lines: { type: "array", required: true, items: { type: "integer" } },
                    },
                  },
                  edits: {
                    type: "array",
                    required: true,
                    items: {
                      type: "object",
                      additionalProperties: false,
                      properties: {
                        oldRange: { type: "string", required: true },
                        newRange: { type: "string", required: true },
                        removed: { type: "integer", required: true },
                        added: { type: "integer", required: true },
                        delta: { type: "integer", required: true },
                        skipped: { type: "boolean" },
                      },
                    },
                  },
                },
              },
            },
          },
        },
        render: (_args, value) => {
          const v = value as {
            skipped: boolean;
            files: Omit<KitFileStageSummary, "afterContent">[];
          };
          if (v.skipped) return [{ type: "text", text: "Patch skipped (no effective changes)." }];
          const summary = v.files
            .map((f) => {
              const delta = f.netDelta >= 0 ? `+${f.netDelta}` : String(f.netDelta);
              const warn = f.syntaxWarning
                ? ` [syntax warning: ${f.syntaxWarning.before}->${f.syntaxWarning.after} err @ L${f.syntaxWarning.lines.join(",")}]`
                : "";
              return `${f.path}: ${f.applied} applied (${delta}L${f.totalLines !== undefined ? `, ${f.totalLines}L total` : ""})${warn}`;
            })
            .join("\n");
          return [{ type: "text", text: summary }];
        },
        presentationMeta: (args, _value) => {
          const key = typeof args === "object" && args !== null ? args : undefined;
          const diffs = key ? diffsByArgs.get(key) : undefined;
          if (key) diffsByArgs.delete(key);
          return {
            diffs: (diffs ?? []).map(({ path, oldText, newText }) => ({ path, oldText, newText })),
          };
        },
      },
      host: "bound",
      isConcurrencySafe: () => false,
      async execute(args: PatchArgs, exec) {
        const specs = normalizeFileSpecs(args);
        const files = await env.files(exec);
        const sandboxPolicy = await files.policy(await sandbox.resolvePolicy("patch", args, exec));

        interface LoadedTarget {
          spec: FileEditsSpec;
          target: FsTarget;
          info: FsInfo;
          text: string;
          intent: FsWriteIntent;
        }
        const loaded: LoadedTarget[] = await Promise.all(
          specs.map(async (spec) => {
            const target = await files.fs.resolve(spec.path, files.resolveOptions);
            const info = await files.fs.stat(target, exec.signal);
            if (info === undefined) {
              ctx.emit("fs/observed", target, { kind: "absent" }, exec);
              throw new FsError(
                `cannot patch "${target.displayPath}": file not found`,
                "FS_NOT_FOUND",
              );
            }
            if (info.type !== "file") {
              throw new FsError(
                `cannot patch "${target.displayPath}": not a regular file`,
                "FS_NOT_REGULAR_FILE",
              );
            }
            const editGuard = await ctx.waterfall("fs/edit-intent", target, exec, () => undefined);
            if (editGuard !== undefined && editGuard.version !== info.version) {
              throw new FsError(
                `cannot patch "${target.displayPath}": file changed since it was read`,
                "FS_STALE_VERSION",
              );
            }
            const version = editGuard?.version ?? info.version;
            const text = await files.fs.readText(target, exec.signal);
            if (text.includes("\0")) {
              throw new FsError(
                `cannot patch "${target.displayPath}": binary file (contains NUL byte)`,
                "FS_NOT_TEXT",
              );
            }
            return {
              spec,
              target,
              info,
              text,
              intent: { kind: "replaceIfVersion", version },
            };
          }),
        );

        const seenKeys = new Map<string, string>();
        for (const item of loaded) {
          const key = String(item.target.targetKey);
          const prev = seenKeys.get(key);
          if (prev !== undefined) {
            throw new ToolArgsError([
              `conflicting targets in files[]: "${item.spec.path}" resolves to the same path as "${prev}"`,
            ]);
          }
          seenKeys.set(key, item.spec.path);
        }

        const stageReq = {
          files: loaded.map((item) => ({
            path: item.spec.path,
            text: item.text,
            ops: item.spec.edits.map((op, i) => serializeOp(op, `${item.spec.path}[${i}]`)),
          })),
        };

        const staged = await runKit<KitStageResponse>("stagePatch", stageReq, {
          cwd: files.nativeCwd,
          signal: exec.signal,
          caller: "patch",
        });
        if (!staged.ok) {
          throw new Error(staged.error ?? "patch preflight failed");
        }
        if (args.allowSyntaxErrors !== true) {
          const syntaxFailures = staged.files.filter(
            (f): f is KitFileStageSummary & { syntaxWarning: KitSyntaxWarning } =>
              f.syntaxWarning !== undefined,
          );
          if (syntaxFailures.length > 0) {
            throw new Error(formatSyntaxErrorRejection(syntaxFailures));
          }
        }

        const byPath = new Map(loaded.map((item) => [item.spec.path, item]));
        const affectedPaths: string[] = [];
        const diffs: FileDiff[] = [];
        let remainingDiffBytes = PATCH_DIFF_META_MAX_BYTES;
        if (!staged.skipped) {
          for (const summary of staged.files) {
            if (summary.afterContent === undefined) continue;
            const item = byPath.get(summary.path);
            if (item === undefined) continue;
            const written = await files.fs.writeText(
              item.target,
              summary.afterContent,
              { createMode: 0o644, expected: item.intent },
              exec.signal,
              sandboxPolicy,
            );
            ctx.emit(
              "fs/observed",
              item.target,
              { kind: "present", version: written.version },
              exec,
            );
            affectedPaths.push(files.fs.processPath(item.target));
            if (remainingDiffBytes > 0) {
              const computed = computeBoundedHunkDiffs(
                item.spec.path,
                item.text,
                summary.afterContent,
                { maxBytes: remainingDiffBytes },
              );
              for (const d of computed.diffs) diffs.push(d);
              remainingDiffBytes = Math.max(0, remainingDiffBytes - computed.bytes);
            }
          }
        }
        if (diffs.length > 0) {
          diffsByArgs.set(args, diffs);
        }

        return {
          ok: true,
          skipped: staged.skipped,
          affectedPaths,
          files: staged.files.map((f) => ({
            path: f.path,
            applied: f.applied,
            skipped: f.skipped,
            ...(f.totalLines !== undefined ? { totalLines: f.totalLines } : {}),
            netDelta: f.netDelta,
            ...(f.syntaxWarning !== undefined ? { syntaxWarning: f.syntaxWarning } : {}),
            edits: f.edits,
          })),
        };
      },
      presentCall(args: PatchArgs): GenericCallView {
        const paths = Array.isArray(args.files) ? args.files.map((f) => f.path) : [];
        const title = paths.length === 1 ? `Patch ${paths[0]}` : `Patch ${paths.length} files`;
        return {
          card: "generic",
          kind: "edit",
          title,
          ...(paths.length > 0 ? { locations: paths.map((p) => ({ path: p })) } : {}),
        };
      },
      presentResult(_args: PatchArgs, result: ToolResult): DiffResultView | undefined {
        if (result.isError) return undefined;
        const diffs = diffsFromMeta(result.meta);
        if (diffs === undefined) return undefined;
        return { card: "diff", title: "Patch", diffs };
      },
    }),
  );
}

function serializeOp(op: PatchOp, label: string): Record<string, unknown> {
  if ("symbol" in op) {
    if (op.symbol.trim().length === 0)
      throw new ToolArgsError([`${label}.symbol must be non-empty`]);
    return { mode: "symbol", symbol: op.symbol, lines: op.lines };
  }
  if ("beforeSymbol" in op) {
    if (op.beforeSymbol.trim().length === 0)
      throw new ToolArgsError([`${label}.beforeSymbol must be non-empty`]);
    return { mode: "symbol_insert", side: "before", symbol: op.beforeSymbol, lines: op.lines };
  }
  if ("afterSymbol" in op) {
    if (op.afterSymbol.trim().length === 0)
      throw new ToolArgsError([`${label}.afterSymbol must be non-empty`]);
    return { mode: "symbol_insert", side: "after", symbol: op.afterSymbol, lines: op.lines };
  }
  if ("from" in op) {
    if (!REF_RE.test(op.from))
      throw new ToolArgsError([
        `${label}.from must match "line#hash" (e.g. "42#a7f"); got ${JSON.stringify(op.from)}`,
      ]);
    if (op.to !== undefined && !REF_RE.test(op.to))
      throw new ToolArgsError([`${label}.to must match "line#hash"; got ${JSON.stringify(op.to)}`]);
    return {
      mode: "range",
      from: op.from.toLowerCase(),
      ...(op.to !== undefined ? { to: op.to.toLowerCase() } : {}),
      lines: op.lines,
    };
  }
  if ("before" in op) {
    if (!REF_RE.test(op.before))
      throw new ToolArgsError([
        `${label}.before must match "line#hash"; got ${JSON.stringify(op.before)}`,
      ]);
    return { mode: "insert", side: "before", ref: op.before.toLowerCase(), lines: op.lines };
  }
  if ("after" in op) {
    if (!REF_RE.test(op.after))
      throw new ToolArgsError([
        `${label}.after must match "line#hash"; got ${JSON.stringify(op.after)}`,
      ]);
    return { mode: "insert", side: "after", ref: op.after.toLowerCase(), lines: op.lines };
  }
  if ("find" in op) {
    if (op.find.length === 0) throw new ToolArgsError([`${label}.find must be non-empty`]);
    return {
      mode: "find",
      find: op.find,
      replace: op.replace,
      all: Boolean(op.all),
      ...(op.in !== undefined ? { in: op.in } : {}),
    };
  }
  if ("ast" in op) {
    if (op.ast.trim().length === 0) throw new ToolArgsError([`${label}.ast must be non-empty`]);
    return {
      mode: "ast",
      ast: op.ast,
      rewrite: op.rewrite,
      all: Boolean(op.all),
      ...(op.in !== undefined ? { in: op.in } : {}),
      ...(op.selector !== undefined && op.selector.trim().length > 0
        ? { selector: op.selector }
        : {}),
      ...(op.strictness !== undefined ? { strictness: op.strictness } : {}),
    };
  }
  throw new ToolArgsError([`${label}: unrecognized patch operation`]);
}

function normalizeFileSpecs(args: PatchArgs): FileEditsSpec[] {
  if (!Array.isArray(args.files) || args.files.length === 0) {
    throw new ToolArgsError(["files must be a non-empty array"]);
  }
  const seen = new Set<string>();
  for (const entry of args.files) {
    if (entry.path.trim().length === 0)
      throw new ToolArgsError(["each files[] entry requires a non-empty path"]);
    if (!Array.isArray(entry.edits) || entry.edits.length === 0)
      throw new ToolArgsError([`files entry "${entry.path}" requires a non-empty edits array`]);
    if (seen.has(entry.path))
      throw new ToolArgsError([
        `duplicate path "${entry.path}" in files[]; combine edits for the same file`,
      ]);
    seen.add(entry.path);
  }
  return args.files;
}

const SYNTAX_PREVIEW_FILES = 3;
const SYNTAX_PREVIEW_TARGETS = 2;
const SYNTAX_PREVIEW_CONTEXT = 2;
const SYNTAX_PREVIEW_MAX_CHARS = 120;

function formatStagedSnippet(afterContent: string, errorLines: readonly number[]): string[] {
  const lines = splitLines(afterContent);
  if (lines.length === 0 || errorLines.length === 0) return [];
  const targets = errorLines.slice(0, SYNTAX_PREVIEW_TARGETS);
  const targetSet = new Set(targets);
  const windows: Array<[number, number]> = [];
  for (const line of targets) {
    const start = Math.max(1, line - SYNTAX_PREVIEW_CONTEXT);
    const end = Math.min(lines.length, line + SYNTAX_PREVIEW_CONTEXT);
    const prev = windows[windows.length - 1];
    if (prev !== undefined && start <= prev[1] + 1) {
      prev[1] = Math.max(prev[1], end);
    } else {
      windows.push([start, end]);
    }
  }
  const out: string[] = [];
  const width = String(windows[windows.length - 1]?.[1] ?? 1).length;
  for (let w = 0; w < windows.length; w++) {
    if (w > 0) out.push("  ...");
    const [start, end] = windows[w]!;
    for (let n = start; n <= end; n++) {
      const raw = lines[n - 1] ?? "";
      const text =
        raw.length > SYNTAX_PREVIEW_MAX_CHARS
          ? `${raw.slice(0, SYNTAX_PREVIEW_MAX_CHARS)}...`
          : raw;
      const marker = targetSet.has(n) ? ">" : " ";
      out.push(`  ${marker} ${String(n).padStart(width)}| ${text}`);
    }
  }
  return out;
}

function formatSyntaxErrorRejection(
  failures: ReadonlyArray<KitFileStageSummary & { syntaxWarning: KitSyntaxWarning }>,
): string {
  const lines: string[] = [];
  if (failures.length === 1) {
    const f = failures[0]!;
    const w = f.syntaxWarning;
    lines.push(
      `patch rejected: new tree-sitter syntax errors in ${f.path} (${w.before} -> ${w.after} errors @ L${w.lines.join(", ")}; zero files modified):`,
    );
    if (f.afterContent !== undefined) {
      lines.push(...formatStagedSnippet(f.afterContent, w.lines));
    }
  } else {
    lines.push(
      `patch rejected: new tree-sitter syntax errors in ${failures.length} files (zero files modified):`,
    );
    for (let i = 0; i < failures.length; i++) {
      const f = failures[i]!;
      const w = f.syntaxWarning;
      lines.push(`- ${f.path}: ${w.before} -> ${w.after} errors @ L${w.lines.join(", ")}`);
      if (i < SYNTAX_PREVIEW_FILES && f.afterContent !== undefined) {
        lines.push(...formatStagedSnippet(f.afterContent, w.lines));
      }
    }
  }
  lines.push(
    "Fix the edit (prefer outline + { symbol } for whole-declaration edits) or retry with allowSyntaxErrors: true if intentional or a tree-sitter grammar limitation.",
  );
  return lines.join("\n");
}
