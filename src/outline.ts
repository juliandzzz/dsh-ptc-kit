import type { Context } from "@deepseek-ai/cordis";
import { FsError } from "@deepseek-ai/dsh-fs";
import { ToolArgsError, defineTool } from "@deepseek-ai/dsh-tools";
import type { GenericCallView } from "@deepseek-ai/dsh-tools";
import { runKitJson, sessionCwd } from "./kit.js";

interface RawOutlineItem {
  kind: string;
  name: string;
  parent?: string | null;
  qualified_name: string;
  signature: string;
  public?: boolean;
  depth: number;
  start: number;
  end: number;
  ref: string;
  endRef: string;
}

interface RawOutlineResponse {
  path: string;
  language: string;
  unsupported?: boolean;
  total_lines: number;
  error_count?: number;
  items?: RawOutlineItem[];
}

export interface OutlineItem {
  kind: string;
  name: string;
  parent: string | null;
  qualifiedName: string;
  signature: string;
  public: boolean;
  depth: number;
  start: number;
  end: number;
  ref: string;
  endRef: string;
}

interface OutlineArgs {
  path: string;
  depth?: number;
  public?: boolean;
  fields?: boolean;
  atLine?: number;
}

const OUTLINE_ITEM_SCHEMA = {
  type: "object" as const,
  additionalProperties: false,
  properties: {
    kind: { type: "string" as const, required: true as const },
    name: { type: "string" as const, required: true as const },
    parent: {
      oneOf: [{ type: "string" as const }, { type: "null" as const }] as const,
      required: true as const,
    },
    qualifiedName: { type: "string" as const, required: true as const },
    signature: { type: "string" as const, required: true as const },
    public: { type: "boolean" as const, required: true as const },
    depth: { type: "integer" as const, required: true as const },
    start: { type: "integer" as const, required: true as const },
    end: { type: "integer" as const, required: true as const },
    ref: { type: "string" as const, required: true as const },
    endRef: { type: "string" as const, required: true as const },
  },
};

function findEnclosing(items: readonly OutlineItem[], lineNo: number): OutlineItem | null {
  let best: OutlineItem | null = null;
  for (const it of items) {
    if (lineNo < it.start || lineNo > it.end) continue;
    if (
      best === null ||
      it.depth > best.depth ||
      (it.depth === best.depth && it.end - it.start < best.end - best.start)
    ) {
      best = it;
    }
  }
  return best;
}

function formatOutline(
  path: string,
  supported: boolean,
  language: string | null,
  totalLines: number,
  errorCount: number,
  items: readonly OutlineItem[],
): string {
  if (!supported) {
    return `# ${path} [unsupported] (outline not supported for this file type; use read)`;
  }
  const hdr =
    errorCount > 0
      ? `# ${path} [${language}, ${totalLines}L, ${errorCount} parse err]`
      : `# ${path} [${language}, ${totalLines}L]`;
  return [
    hdr,
    ...items.map(
      (it) =>
        `${"  ".repeat(it.depth)}${it.start === it.end ? it.ref : `${it.ref}-${it.endRef}`}  ${it.signature || `${it.kind} ${it.name}`}`,
    ),
  ].join("\n");
}

export function applyOutlineTool(ctx: Context, binary: string): void {
  ctx.tools.register(
    defineTool({
      name: "outline",
      description:
        "Extract a structural outline with line#hash spans for a single file (55 languages/formats: code, build scripts, config, Markdown, Typst, LaTeX). Unsupported extensions resolve cleanly with supported: false. Pass atLine to resolve the innermost enclosing declaration for a line number.",
      parameters: {
        path: { type: "string", required: true, description: "Single file path to outline." },
        depth: { type: "integer", description: "Maximum nesting depth (0 = top-level only)." },
        public: {
          type: "boolean",
          description: "Include only public/exported declarations. Default false.",
        },
        fields: {
          type: "boolean",
          description: "Include struct/class fields and enum variants. Default false.",
        },
        atLine: {
          type: "integer",
          description:
            "Optional 1-based line number to resolve its innermost enclosing declaration into the enclosing field.",
        },
      },
      output: {
        schema: {
          type: "object",
          additionalProperties: false,
          properties: {
            path: { type: "string", required: true },
            supported: { type: "boolean", required: true },
            language: { oneOf: [{ type: "string" }, { type: "null" }], required: true },
            totalLines: { type: "integer", required: true },
            errorCount: { type: "integer", required: true },
            items: { type: "array", required: true, items: OUTLINE_ITEM_SCHEMA },
            enclosing: { oneOf: [OUTLINE_ITEM_SCHEMA, { type: "null" }] },
            formatted: { type: "string", required: true },
          },
        },
        render: (_args, value) => {
          const v = value as { formatted: string };
          return [{ type: "text", text: v.formatted }];
        },
      },
      isConcurrencySafe: () => true,
      async execute(args: OutlineArgs, exec) {
        if (args.path.trim().length === 0) {
          throw new ToolArgsError(["path must be a non-empty string"]);
        }
        if (args.depth !== undefined && (!Number.isSafeInteger(args.depth) || args.depth < 0)) {
          throw new ToolArgsError(["depth must be a non-negative integer"]);
        }
        if (args.atLine !== undefined && (!Number.isSafeInteger(args.atLine) || args.atLine < 1)) {
          throw new ToolArgsError(["atLine must be a positive integer"]);
        }
        const cwd = await sessionCwd(ctx, exec);
        const target = await ctx.fs.resolve(args.path, { cwd, signal: exec.signal });
        const info = await ctx.fs.stat(target, exec.signal);
        if (info === undefined) {
          ctx.emit("fs/observed", target, { kind: "absent" }, exec);
          throw new FsError(`cannot outline "${target.displayPath}": not found`, "FS_NOT_FOUND");
        }
        if (info.type !== "file") {
          throw new FsError(
            `cannot outline "${target.displayPath}": not a regular file`,
            "FS_NOT_REGULAR_FILE",
          );
        }
        const processPath = ctx.fs.processPath(target);
        const kitArgs = ["outline", "--json"];
        if (args.depth !== undefined) kitArgs.push("--depth", String(args.depth));
        if (args.public) kitArgs.push("--public");
        if (args.fields) kitArgs.push("--fields");
        kitArgs.push("--", processPath);

        const parsed = await runKitJson<RawOutlineResponse>(binary, kitArgs, {
          cwd,
          signal: exec.signal,
          caller: "outline",
        });
        const supported = !parsed.unsupported && parsed.language !== "unsupported";
        const language = supported ? parsed.language : null;
        const items: OutlineItem[] = (parsed.items ?? []).map((it) => ({
          kind: it.kind,
          name: it.name,
          parent: it.parent ?? null,
          qualifiedName: it.qualified_name,
          signature: it.signature,
          public: Boolean(it.public),
          depth: it.depth,
          start: it.start,
          end: it.end,
          ref: it.ref,
          endRef: it.endRef,
        }));
        const errorCount = parsed.error_count ?? 0;
        if (supported) {
          ctx.emit("fs/observed", target, { kind: "present", version: info.version }, exec);
        }
        const formatted = formatOutline(
          args.path,
          supported,
          language,
          parsed.total_lines,
          errorCount,
          items,
        );
        return {
          path: args.path,
          supported,
          language,
          totalLines: parsed.total_lines,
          errorCount,
          items,
          ...(args.atLine !== undefined ? { enclosing: findEnclosing(items, args.atLine) } : {}),
          formatted,
        };
      },
      presentCall(args: OutlineArgs): GenericCallView {
        return {
          card: "generic",
          kind: "read",
          title: `Outline ${args.path}`,
          locations: [{ path: args.path }],
        };
      },
    }),
  );
}
