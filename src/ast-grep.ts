import type { Context } from "@deepseek-ai/cordis";
import { ToolArgsError, defineTool } from "@deepseek-ai/dsh-tools";
import type { GenericCallView } from "@deepseek-ai/dsh-tools";
import { assertHostSearch, expandTilde, runKit, sessionCwd } from "./kit.js";

const AST_STRICTNESS_VALUES = ["cst", "smart", "ast", "relaxed", "signature", "template"] as const;

interface KitAstGrepMatch {
  path: string;
  language: string;
  startLine: number;
  endLine: number;
  startRef: string;
  endRef: string;
  text: string;
  captures?: Record<string, string>;
  enclosing?: string;
}

interface KitAstGrepResponse {
  ok: boolean;
  matches: KitAstGrepMatch[];
  truncated: boolean;
  code?: string;
  error?: string;
}

interface AstGrepArgs {
  pattern: string;
  path?: string;
  lang?: string;
  include?: string;
  selector?: string;
  strictness?: (typeof AST_STRICTNESS_VALUES)[number];
  ignored?: boolean;
  followLinks?: boolean;
  maxMatches?: number;
}

function formatAstGrepMatches(matches: readonly KitAstGrepMatch[]): string {
  return matches
    .map((m) => {
      const range = m.startLine === m.endLine ? m.startRef : `${m.startRef}-${m.endRef}`;
      const scope = m.enclosing !== undefined ? ` [${m.enclosing}]` : "";
      const preview = m.text.replace(/\s+/g, " ").trim();
      const clipped = preview.length > 140 ? `${preview.slice(0, 140)}…` : preview;
      return `${m.path}:${range}${scope}: ${clipped}`;
    })
    .join("\n");
}

export function applyAstGrepTool(ctx: Context, defaultMaxMatches: number): void {
  ctx.tools.register(
    defineTool({
      name: "ast_grep",
      description:
        "Search source files by tree-sitter AST pattern with metavariables ($VAR for single node, $$$ARGS for variadic list, $_ wildcard), ignoring comments/strings and formatting. Attaches verified startRef/endRef (line#hash), captured metavariables, and enclosing symbol names; pairs with patch({ edits: [{ ast, rewrite }] }) for syntax-safe multi-file refactors.",
      parameters: {
        pattern: {
          type: "string",
          required: true,
          description:
            'Code pattern in target syntax with optional metavariables (e.g. "createClient($HOST, $$$OPTS)", "await fetch($URL)").',
        },
        path: {
          type: "string",
          description: "File or directory to search in (default session working directory).",
        },
        lang: {
          type: "string",
          description:
            'Optional language code or name (e.g. "ts", "tsx", "rs", "py", "go"); auto-inferred per file when omitted.',
        },
        include: {
          type: "string",
          description: 'Glob filter matched relative to path (e.g. "*.ts", "src/**/*.rs").',
        },
        selector: {
          type: "string",
          description:
            'Optional tree-sitter node kind to extract from pattern when matching non-statement fragments (e.g. "field_declaration").',
        },
        strictness: {
          type: "string",
          enum: [...AST_STRICTNESS_VALUES],
          description:
            'Match strictness: "smart" (default), "cst", "ast", "relaxed", "signature", or "template".',
        },
        ignored: {
          type: "boolean",
          description:
            "Include gitignored and hidden files (still excludes VCS dirs). Default false.",
        },
        followLinks: {
          type: "boolean",
          description: "Follow symbolic links when traversing directories. Default false.",
        },
        maxMatches: {
          type: "integer",
          description: `Maximum matches to return (0 = unlimited, default ${defaultMaxMatches}).`,
        },
      },
      output: {
        schema: {
          type: "object",
          additionalProperties: false,
          properties: {
            matches: {
              type: "array",
              required: true,
              items: {
                type: "object",
                additionalProperties: false,
                properties: {
                  path: { type: "string", required: true },
                  language: { type: "string", required: true },
                  startLine: { type: "integer", required: true },
                  endLine: { type: "integer", required: true },
                  startRef: { type: "string", required: true },
                  endRef: { type: "string", required: true },
                  text: { type: "string", required: true },
                  captures: { type: "object", additionalProperties: true },
                  enclosing: { type: "string" },
                },
              },
            },
            truncated: { type: "boolean", required: true },
            formatted: { type: "string", required: true },
          },
        },
        render: (_args, value) => {
          const v = value as {
            matches: KitAstGrepMatch[];
            truncated: boolean;
            formatted: string;
          };
          if (v.matches.length === 0) return [{ type: "text", text: "No AST matches found." }];
          const note = v.truncated ? ` (truncated at ${v.matches.length})` : "";
          return [
            {
              type: "text",
              text: `Found ${v.matches.length} AST match(es)${note}:\n${v.formatted}`,
            },
          ];
        },
      },
      isConcurrencySafe: () => true,
      async execute(args: AstGrepArgs, exec) {
        if (args.pattern.trim().length === 0) {
          throw new ToolArgsError(["pattern must be a non-empty string"]);
        }
        if (args.path !== undefined && args.path.trim().length === 0) {
          throw new ToolArgsError(["path must be a non-empty string when given"]);
        }
        const maxMatches = args.maxMatches === undefined ? defaultMaxMatches : args.maxMatches;
        if (!Number.isSafeInteger(maxMatches) || maxMatches < 0) {
          throw new ToolArgsError(["maxMatches must be a non-negative integer"]);
        }
        const cwd = await sessionCwd(ctx, exec);
        const req = {
          pattern: args.pattern,
          ...(args.path !== undefined ? { path: expandTilde(args.path) } : {}),
          ...(args.lang !== undefined && args.lang.trim().length > 0 ? { lang: args.lang } : {}),
          ...(args.include !== undefined && args.include.length > 0
            ? { include: args.include }
            : {}),
          ...(args.selector !== undefined && args.selector.trim().length > 0
            ? { selector: args.selector }
            : {}),
          ...(args.strictness !== undefined ? { strictness: args.strictness } : {}),
          ignored: args.ignored ?? false,
          followLinks: args.followLinks ?? false,
          maxMatches,
        };
        assertHostSearch(ctx, cwd, req.path);
        const resp = await runKit<KitAstGrepResponse>("astGrep", req, {
          cwd,
          signal: exec.signal,
          caller: "ast_grep",
        });
        if (!resp.ok) {
          throw new Error(resp.error ?? `ast_grep failed for pattern "${args.pattern}"`);
        }
        return {
          matches: resp.matches,
          truncated: resp.truncated,
          formatted: formatAstGrepMatches(resp.matches),
        };
      },
      presentCall(args: AstGrepArgs): GenericCallView {
        const where = args.path !== undefined ? ` in ${args.path}` : "";
        return { card: "generic", kind: "search", title: `AST grep ${args.pattern}${where}` };
      },
    }),
  );
}
