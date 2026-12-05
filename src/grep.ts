import type { Context } from "@deepseek-ai/cordis";
import { ToolArgsError, defineTool } from "@deepseek-ai/dsh-tools";
import type { GenericCallView } from "@deepseek-ai/dsh-tools";
import type { CallEnvironment } from "./environment.js";
import { assertHostSearch, expandTilde, runKit, sessionCwd } from "./kit.js";
import { remoteGrep } from "./remote-search.js";

interface KitGrepMatch {
  path: string;
  lineNumber: number;
  line: string;
  ref: string;
}

interface KitGrepResponse {
  ok: boolean;
  matches: KitGrepMatch[];
  truncated: boolean;
  code?: string;
  error?: string;
}

interface GrepArgs {
  pattern: string;
  path?: string;
  include?: string;
  literal?: boolean;
  ignoreCase?: boolean;
  ignored?: boolean;
  followLinks?: boolean;
  maxMatches?: number;
}

function formatGrepMatches(matches: readonly KitGrepMatch[]): string {
  return matches.map((m) => `${m.path}:${m.ref}: ${m.line.trim()}`).join("\n");
}

export function applyGrepTool(ctx: Context, env: CallEnvironment, defaultMaxMatches: number): void {
  ctx.tools.register(
    defineTool({
      name: "grep",
      description:
        'Search UTF-8 text files under path (file or directory, default ".") in one pass and attach verified line#hash refs to every match. Supports regex (default) or literal fixed-string search, path-relative include glob, case-insensitive matching, and respects .gitignore by default.',
      parameters: {
        pattern: {
          type: "string",
          required: true,
          description:
            "Regex pattern (or literal text when literal: true). In run_code, use String.raw`...` for backslash regexes.",
        },
        path: {
          type: "string",
          description: "File or directory to search in (default session working directory).",
        },
        include: {
          type: "string",
          description:
            'Glob filter matched relative to path (e.g. "*.ts", "sub/*.rs", "*.{js,tsx}").',
        },
        literal: {
          type: "boolean",
          description: "Treat pattern as a literal fixed string instead of regex. Default false.",
        },
        ignoreCase: { type: "boolean", description: "Case-insensitive matching. Default false." },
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
                  lineNumber: { type: "integer", required: true },
                  line: { type: "string", required: true },
                  ref: { type: "string", required: true },
                },
              },
            },
            truncated: { type: "boolean", required: true },
            formatted: { type: "string", required: true },
          },
        },
        render: (_args, value) => {
          const v = value as { matches: KitGrepMatch[]; truncated: boolean; formatted: string };
          if (v.matches.length === 0) return [{ type: "text", text: "No matches found." }];
          const note = v.truncated ? ` (truncated at ${v.matches.length})` : "";
          return [
            { type: "text", text: `Found ${v.matches.length} match(es)${note}:\n${v.formatted}` },
          ];
        },
      },
      environment: "bound",
      isConcurrencySafe: () => true,
      async execute(args: GrepArgs, exec) {
        if (args.pattern.length === 0) {
          throw new ToolArgsError(["pattern must be a non-empty string"]);
        }
        if (args.path !== undefined && args.path.trim().length === 0) {
          throw new ToolArgsError(["path must be a non-empty string when given"]);
        }
        const maxMatches = args.maxMatches === undefined ? defaultMaxMatches : args.maxMatches;
        if (!Number.isSafeInteger(maxMatches) || maxMatches < 0) {
          throw new ToolArgsError(["maxMatches must be a non-negative integer"]);
        }
        const req = {
          pattern: args.pattern,
          ...(args.path !== undefined ? { path: expandTilde(args.path) } : {}),
          ...(args.include !== undefined && args.include.length > 0
            ? { include: args.include }
            : {}),
          literal: args.literal ?? false,
          ignoreCase: args.ignoreCase ?? false,
          ignored: args.ignored ?? false,
          followLinks: args.followLinks ?? false,
          maxMatches,
        };
        if (exec.environment !== undefined) {
          const remote = await remoteGrep(env, exec, exec.environment, req);
          return { ...remote, formatted: formatGrepMatches(remote.matches) };
        }
        const cwd = await sessionCwd(ctx, exec);
        assertHostSearch(ctx, cwd, req.path);
        const resp = await runKit<KitGrepResponse>("grep", req, {
          cwd,
          signal: exec.signal,
          caller: "grep",
        });
        if (!resp.ok) {
          throw new Error(resp.error ?? `grep failed for pattern "${args.pattern}"`);
        }
        return {
          matches: resp.matches,
          truncated: resp.truncated,
          formatted: formatGrepMatches(resp.matches),
        };
      },
      presentCall(args: GrepArgs): GenericCallView {
        const where = args.path !== undefined ? ` in ${args.path}` : "";
        return { card: "generic", kind: "search", title: `Grep ${args.pattern}${where}` };
      },
    }),
  );
}
