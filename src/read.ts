import type { Context } from "@deepseek-ai/cordis";
import { FsError } from "@deepseek-ai/dsh-fs";
import { ToolArgsError, defineTool } from "@deepseek-ai/dsh-tools";
import type { GenericCallView } from "@deepseek-ai/dsh-tools";
import { lineHash, runKitJson, sessionCwd, splitLines } from "./kit.js";

interface KitReadLine {
  number: number;
  text: string;
  hash: string;
  ref: string;
}

interface KitReadResponse {
  ok: boolean;
  resolvedPath?: string;
  totalLines: number;
  lines: KitReadLine[];
  code?: string;
  error?: string;
}

interface ReadArgs {
  path: string;
  start?: number;
  end?: number;
  around?: number;
  ctx?: number;
}

function assertPosInt(val: number, label: string): number {
  if (!Number.isSafeInteger(val) || val < 1) {
    throw new ToolArgsError([`${label} must be a positive integer`]);
  }
  return val;
}

function resolveRange(args: ReadArgs): { start?: number; end?: number } {
  if (args.around !== undefined) {
    if (args.start !== undefined || args.end !== undefined) {
      throw new ToolArgsError(["around cannot be combined with start or end"]);
    }
    const around = assertPosInt(args.around, "around");
    const context = args.ctx === undefined ? 6 : args.ctx;
    if (!Number.isSafeInteger(context) || context < 0) {
      throw new ToolArgsError(["ctx must be a non-negative integer"]);
    }
    return { start: Math.max(1, around - context), end: around + context };
  }
  if (args.ctx !== undefined) {
    throw new ToolArgsError(["ctx requires around"]);
  }
  if (args.start === undefined) {
    if (args.end !== undefined) {
      throw new ToolArgsError(["end requires start"]);
    }
    return {};
  }
  const start = assertPosInt(args.start, "start");
  if (args.end === undefined) {
    return { start, end: start };
  }
  const end = assertPosInt(args.end, "end");
  if (end < start) {
    throw new ToolArgsError([
      `end (${end}) must be >= start (${start}); both are 1-based inclusive line numbers`,
    ]);
  }
  return { start, end };
}

function formatHashedLines(lines: readonly KitReadLine[]): string {
  return lines.map((l) => `${l.ref}| ${l.text}`).join("\n");
}

export function applyReadTool(ctx: Context, binary: string): void {
  ctx.tools.register(
    defineTool({
      name: "read",
      description:
        "Read a UTF-8 text file (whole file or 1-based inclusive line slice) and return lines with verified line#hash refs ready for patch. Slicing past EOF returns an empty lines array with the true totalLines instead of throwing.",
      parameters: {
        path: {
          type: "string",
          required: true,
          description: "File path to read (relative to the session working directory or absolute).",
        },
        start: {
          type: "integer",
          description:
            "1-based inclusive start line. Omit with end to read the full file; omit end alone to read only line start.",
        },
        end: {
          type: "integer",
          description: "1-based inclusive end line (clamped to totalLines). Requires start.",
        },
        around: {
          type: "integer",
          description:
            "1-based center line to read a symmetric context window around. Mutually exclusive with start/end.",
        },
        ctx: {
          type: "integer",
          description: "Context lines above and below around (default 6). Requires around.",
        },
      },
      output: {
        schema: {
          type: "object",
          additionalProperties: false,
          properties: {
            path: { type: "string", required: true, description: "Requested file path." },
            totalLines: {
              type: "integer",
              required: true,
              description: "Total line count of the file.",
            },
            lines: {
              type: "array",
              required: true,
              items: {
                type: "object",
                additionalProperties: false,
                properties: {
                  number: { type: "integer", required: true },
                  text: { type: "string", required: true },
                  hash: { type: "string", required: true },
                  ref: { type: "string", required: true },
                },
              },
            },
            text: {
              type: "string",
              required: true,
              description: "Joined plain text of the returned lines.",
            },
            formatted: {
              type: "string",
              required: true,
              description: 'Hashed lines formatted as "line#hash| text" for inspection.',
            },
          },
        },
        render: (_args, value) => {
          const v = value as {
            path: string;
            totalLines: number;
            lines: KitReadLine[];
            formatted: string;
          };
          if (v.lines.length === 0) {
            return [{ type: "text", text: `${v.path} (${v.totalLines} lines, empty slice)` }];
          }
          const first = v.lines[0]!.number;
          const last = v.lines[v.lines.length - 1]!.number;
          return [
            { type: "text", text: `${v.path} (${first}-${last}/${v.totalLines})\n${v.formatted}` },
          ];
        },
      },
      isConcurrencySafe: () => true,
      async execute(args: ReadArgs, exec) {
        if (args.path.trim().length === 0) {
          throw new ToolArgsError(["path must be a non-empty string"]);
        }
        const range = resolveRange(args);
        const cwd = await sessionCwd(ctx, exec);
        const target = await ctx.fs.resolve(args.path, { cwd, signal: exec.signal });
        const info = await ctx.fs.stat(target, exec.signal);
        if (info === undefined) {
          ctx.emit("fs/observed", target, { kind: "absent" }, exec);
          throw new FsError(`cannot read "${target.displayPath}": not found`, "FS_NOT_FOUND");
        }
        if (info.type !== "file") {
          throw new FsError(
            `cannot read "${target.displayPath}": not a regular file`,
            "FS_NOT_REGULAR_FILE",
          );
        }

        const processPath = ctx.fs.processPath(target);
        let lines: KitReadLine[] | undefined;
        let totalLines = 0;

        if (processPath.length > 0) {
          const kitArgs = ["read", "--display", args.path];
          if (range.start !== undefined) {
            kitArgs.push("--start", String(range.start), "--end", String(range.end ?? range.start));
          }
          kitArgs.push("--", processPath);
          const resp = await runKitJson<KitReadResponse>(binary, kitArgs, {
            cwd,
            signal: exec.signal,
            caller: "read",
          });
          if (resp.ok) {
            lines = resp.lines;
            totalLines = resp.totalLines;
          } else if (resp.code !== "EACCES") {
            throw new Error(resp.error ?? `cannot read "${args.path}"`);
          }
        }

        if (lines === undefined) {
          const rawText = await ctx.fs.readText(target, exec.signal);
          const all = splitLines(rawText);
          totalLines = all.length;
          const s = range.start ?? 1;
          const e = range.start === undefined ? totalLines : Math.min(range.end ?? s, totalLines);
          lines = [];
          for (let n = s; n <= e; n++) {
            const text = all[n - 1] ?? "";
            const hash = lineHash(text);
            lines.push({ number: n, text, hash, ref: `${n}#${hash}` });
          }
        }

        ctx.emit("fs/observed", target, { kind: "present", version: info.version }, exec);
        const text = lines.map((l) => l.text).join("\n");
        const formatted = formatHashedLines(lines);
        return { path: args.path, totalLines, lines, text, formatted };
      },
      presentCall(args: ReadArgs): GenericCallView {
        const loc = args.around ?? args.start ?? 1;
        const rangeLabel =
          args.around !== undefined
            ? ` (~${args.around})`
            : args.start !== undefined
              ? args.end !== undefined && args.end !== args.start
                ? ` (${args.start}-${args.end})`
                : ` (${args.start})`
              : "";
        return {
          card: "generic",
          kind: "read",
          title: `Read ${args.path}${rangeLabel}`,
          locations: [{ path: args.path, line: loc }],
        };
      },
    }),
  );
}
