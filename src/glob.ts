import type { Context } from "@deepseek-ai/cordis";
import { ToolArgsError, defineTool } from "@deepseek-ai/dsh-tools";
import type { GenericCallView } from "@deepseek-ai/dsh-tools";
import type { CallEnvironment } from "./environment.js";
import { assertHostSearch, expandTilde, runKit, sessionCwd } from "./kit.js";
import { remoteGlob } from "./remote-search.js";

interface KitGlobResponse {
  ok: boolean;
  root: string;
  paths: string[];
  total: number;
  truncated: boolean;
  code?: string;
  error?: string;
}

interface GlobArgs {
  pattern: string;
  path?: string;
  ignored?: boolean;
  followLinks?: boolean;
  maxResults?: number;
}

export function applyGlobTool(ctx: Context, env: CallEnvironment, defaultMaxResults: number): void {
  ctx.tools.register(
    defineTool({
      name: "glob",
      description:
        'Discover files matching a glob pattern relative to path (default "."), sorted by modification time (newest first). Patterns without "/" match the basename at any depth; patterns with "/" match paths relative to path. Respects .gitignore and skips .git by default; pass ignored: true to include hidden and gitignored files.',
      parameters: {
        pattern: {
          type: "string",
          required: true,
          description:
            'Glob pattern matched relative to path (e.g. "*.ts", "core/*.typ", "**/*.test.js").',
        },
        path: {
          type: "string",
          description: "Directory to search in (default session working directory).",
        },
        ignored: {
          type: "boolean",
          description:
            "Include gitignored and hidden files (still excludes VCS dirs like .git). Default false.",
        },
        followLinks: {
          type: "boolean",
          description: "Follow symbolic links when traversing directories. Default false.",
        },
        maxResults: {
          type: "integer",
          description: `Maximum paths to return (0 = unlimited, default ${defaultMaxResults}).`,
        },
      },
      output: {
        schema: {
          type: "object",
          additionalProperties: false,
          properties: {
            root: { type: "string", required: true },
            paths: { type: "array", required: true, items: { type: "string" } },
            total: { type: "integer", required: true },
            truncated: { type: "boolean", required: true },
          },
        },
        render: (_args, value) => {
          const v = value as { root: string; paths: string[]; total: number; truncated: boolean };
          if (v.paths.length === 0)
            return [{ type: "text", text: `No files matched under ${v.root}.` }];
          const header = v.truncated
            ? `Showing ${v.paths.length} of ${v.total} files under ${v.root}:`
            : `Found ${v.total} file(s) under ${v.root}:`;
          return [{ type: "text", text: `${header}\n${v.paths.join("\n")}` }];
        },
      },
      environment: "bound",
      isConcurrencySafe: () => true,
      async execute(args: GlobArgs, exec) {
        if (args.pattern.trim().length === 0) {
          throw new ToolArgsError(["pattern must be a non-empty string"]);
        }
        if (args.path !== undefined && args.path.trim().length === 0) {
          throw new ToolArgsError(["path must be a non-empty string when given"]);
        }
        const maxResults = args.maxResults === undefined ? defaultMaxResults : args.maxResults;
        if (!Number.isSafeInteger(maxResults) || maxResults < 0) {
          throw new ToolArgsError(["maxResults must be a non-negative integer"]);
        }
        const req = {
          pattern: args.pattern,
          ...(args.path !== undefined ? { path: expandTilde(args.path) } : {}),
          ignored: args.ignored ?? false,
          followLinks: args.followLinks ?? false,
          maxResults,
        };
        if (exec.environment !== undefined) {
          return remoteGlob(env, exec, exec.environment, req);
        }
        const cwd = await sessionCwd(ctx, exec);
        assertHostSearch(ctx, cwd, req.path);
        const resp = await runKit<KitGlobResponse>("glob", req, {
          cwd,
          signal: exec.signal,
          caller: "glob",
        });
        if (!resp.ok) {
          throw new Error(resp.error ?? `glob failed for pattern "${args.pattern}"`);
        }
        return {
          root: resp.root,
          paths: resp.paths,
          total: resp.total,
          truncated: resp.truncated,
        };
      },
      presentCall(args: GlobArgs): GenericCallView {
        const where = args.path !== undefined ? ` in ${args.path}` : "";
        return { card: "generic", kind: "search", title: `Glob ${args.pattern}${where}` };
      },
    }),
  );
}
