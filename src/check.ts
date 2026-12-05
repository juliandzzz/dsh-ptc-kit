import { isAbsolute, resolve } from "node:path";
import type { Context } from "@deepseek-ai/cordis";
import { ToolArgsError, defineTool } from "@deepseek-ai/dsh-tools";
import type {
  TerminalCallView,
  ToolEnvironmentTarget,
  ToolExecution,
} from "@deepseek-ai/dsh-tools";
import type { SandboxExecutionPolicy } from "@deepseek-ai/dsh-sandbox";
import type {} from "@deepseek-ai/dsh-shell";
import type {} from "@deepseek-ai/dsh-shell-env";
import type {} from "@deepseek-ai/dsh-sandbox-policy";
import type { CallEnvironment } from "./environment.js";
import { expandTilde, runKit, sessionCwd } from "./kit.js";

interface DiagLocation {
  path: string;
  line: number;
  col?: number;
}

interface KitDiagResponse {
  diagnostics: string;
  locations: DiagLocation[];
  truncated: boolean;
}

interface CheckArgs {
  command: string;
  tool?: string;
  timeoutMs?: number;
  workdir?: string;
  pattern?: string;
  maxChars?: number;
}

const SUPPORTED_DIAG_TOOLS = [
  "cargo",
  "tsc",
  "python",
  "go",
  "node",
  "lean",
  "cc",
  "typst",
  "latex",
  "dotnet",
  "jvm",
  "cmake",
  "terraform",
  "ocaml",
  "coq",
  "isabelle",
  "tla",
  "smtlib2",
  "generic",
] as const;

function sliceCustomPattern(
  merged: string,
  re: RegExp,
  maxChars: number,
): { diagnostics: string; truncated: boolean } {
  const lines = merged.split("\n");
  const hits: string[] = [];
  for (let i = 0; i < lines.length; i++) {
    if (re.test(lines[i] ?? "")) {
      const start = Math.max(0, i - 1);
      const end = Math.min(lines.length, i + 4);
      hits.push(lines.slice(start, end).join("\n"));
      i = end - 1;
    }
  }
  const raw = hits.length > 0 ? hits.join("\n---\n") : merged.slice(-maxChars);
  if (raw.length > maxChars) {
    return { diagnostics: raw.slice(0, maxChars), truncated: true };
  }
  return { diagnostics: raw, truncated: false };
}

/** The command outcome fields `check` reads, from the local shell or an environment. */
interface CommandOutcome {
  exitCode: number | null;
  signal?: string | null;
  timedOut?: boolean;
  aborted?: boolean;
  stdout: { text: string; truncated?: boolean };
  stderr: { text: string; truncated?: boolean };
}

/**
 * Run a check command with `bash -c` in the environment the call targets. The environment returns output only after
 * the command exits, so a timed-out or cancelled run reports no output.
 */
async function runRemote(
  env: CallEnvironment,
  exec: ToolExecution,
  target: ToolEnvironmentTarget,
  args: CheckArgs,
  timeoutMs: number,
  policy: SandboxExecutionPolicy | undefined,
): Promise<CommandOutcome> {
  const timeout = AbortSignal.timeout(timeoutMs);
  const signal = AbortSignal.any([exec.signal, timeout]);
  try {
    const result = await env.exec(
      exec,
      target,
      { argv: ["/usr/bin/env", "bash", "-c", args.command], ripgrep: false, workdir: args.workdir },
      { signal, policy },
    );
    return {
      exitCode: result.exitCode,
      signal: result.signal,
      stdout: { text: result.stdout, truncated: result.stdoutTruncated },
      stderr: { text: result.stderr, truncated: result.stderrTruncated },
    };
  } catch (error) {
    if (!signal.aborted) throw error;
    const none = { text: "", truncated: true };
    return exec.signal.aborted
      ? { exitCode: null, aborted: true, stdout: none, stderr: none }
      : { exitCode: null, timedOut: true, stdout: none, stderr: none };
  }
}

export function applyCheckTool(ctx: Context, env: CallEnvironment): void {
  ctx.tools.register(
    defineTool({
      name: "check",
      description:
        "Run a build, test, lint, or typecheck command and return a compact status on pass ({ ok: true, exitCode: 0, durationMs }) or bounded diagnostics and deduped file:line locations on failure. Concurrency-safe: multiple independent check calls run in parallel under Promise.all or parallel tool calls.",
      parameters: {
        command: {
          type: "string",
          required: true,
          description:
            'Single check command; env prefixes supported (e.g. "CARGO_TARGET_DIR=... cargo test", "pnpm typecheck", "pytest").',
        },
        tool: {
          type: "string",
          enum: [...SUPPORTED_DIAG_TOOLS],
          description:
            "Optional diagnostic parser override; auto-inferred from command when omitted.",
        },
        timeoutMs: { type: "integer", description: "Timeout in milliseconds (default 120000)." },
        workdir: {
          type: "string",
          description:
            "Working directory override (relative paths resolve against the session working directory, or the target environment's directory).",
        },
        pattern: {
          type: "string",
          description:
            "Optional custom JS regex string to extract failure lines instead of the built-in diagnostic parser.",
        },
        maxChars: {
          type: "integer",
          description: "Maximum characters for failure diagnostics (default 2400).",
        },
      },
      output: {
        schema: {
          type: "object",
          additionalProperties: false,
          properties: {
            ok: { type: "boolean", required: true },
            exitCode: { oneOf: [{ type: "integer" }, { type: "null" }], required: true },
            signal: { oneOf: [{ type: "string" }, { type: "null" }] },
            timedOut: { type: "boolean" },
            aborted: { type: "boolean" },
            truncated: { type: "boolean" },
            diagnostics: { type: "string" },
            locations: {
              type: "array",
              items: {
                type: "object",
                additionalProperties: false,
                properties: {
                  path: { type: "string", required: true },
                  line: { type: "integer", required: true },
                  col: { type: "integer" },
                },
              },
            },
            durationMs: { type: "integer", required: true },
          },
        },
        render: (_args, value) => {
          const v = value as {
            ok: boolean;
            exitCode: number | null;
            timedOut?: boolean;
            diagnostics?: string;
            locations?: DiagLocation[];
            durationMs: number;
          };
          if (v.ok) return [{ type: "text", text: `Check passed (exit 0, ${v.durationMs}ms).` }];
          const header = v.timedOut
            ? `Check timed out (${v.durationMs}ms)`
            : `Check failed (exit ${v.exitCode ?? "null"}, ${v.durationMs}ms)`;
          const locs =
            v.locations && v.locations.length > 0
              ? `\nLocations:\n${v.locations.map((l) => (l.col !== undefined ? `${l.path}:${l.line}:${l.col}` : `${l.path}:${l.line}`)).join("\n")}`
              : "";
          return [{ type: "text", text: `${header}\n${v.diagnostics ?? ""}${locs}` }];
        },
      },
      environment: "bound",
      // Independent checks are safe to overlap in Promise.all and parallel tool batches.
      isConcurrencySafe: () => true,
      async execute(args: CheckArgs, exec) {
        if (args.command.trim().length === 0) {
          throw new ToolArgsError(["command must be a non-empty string"]);
        }
        const timeoutMs = args.timeoutMs === undefined ? 120_000 : args.timeoutMs;
        if (!Number.isSafeInteger(timeoutMs) || timeoutMs < 1) {
          throw new ToolArgsError(["timeoutMs must be a positive integer"]);
        }
        const maxChars = args.maxChars === undefined ? 2400 : args.maxChars;
        if (!Number.isSafeInteger(maxChars) || maxChars < 1) {
          throw new ToolArgsError(["maxChars must be a positive integer"]);
        }
        let customRe: RegExp | undefined;
        if (args.pattern !== undefined) {
          try {
            customRe = new RegExp(args.pattern);
          } catch (err) {
            const msg = err instanceof Error ? err.message : String(err);
            throw new ToolArgsError([`invalid pattern regex: ${msg}`]);
          }
        }

        const sandboxPolicy =
          ctx.shell.sandboxMode !== undefined
            ? ctx.get("sandboxPolicy")?.resolve(exec.agent ? { session: exec.agent.session } : {})
            : undefined;
        const t0 = Date.now();
        let res: CommandOutcome;
        let diagCwd: string;
        if (exec.environment !== undefined) {
          res = await runRemote(env, exec, exec.environment, args, timeoutMs, sandboxPolicy);
          diagCwd = process.cwd();
        } else {
          const baseCwd = await sessionCwd(ctx, exec);
          const workdir =
            args.workdir === undefined
              ? baseCwd
              : (() => {
                  const expanded = expandTilde(args.workdir);
                  return isAbsolute(expanded) ? expanded : resolve(baseCwd, expanded);
                })();
          const dshEnv = ctx.get("shellEnv")?.collect(exec);
          const spec = ctx.shell.resolve({
            command: args.command,
            workdir,
            timeoutMs,
            onExpiry: "kill",
            signal: exec.signal,
            ...(dshEnv !== undefined ? { dshEnv } : {}),
            ...(sandboxPolicy !== undefined ? { sandboxPolicy } : {}),
          });
          const execution = await ctx.shell.execute(spec);
          res = await execution.result();
          diagCwd = workdir;
        }
        const durationMs = Date.now() - t0;

        if (!res.timedOut && !res.aborted && res.exitCode === 0) {
          return { ok: true, exitCode: 0, durationMs };
        }

        const merged = [res.stdout.text, res.stderr.text].filter(Boolean).join("\n").trim();
        let diagnostics = "";
        let locations: DiagLocation[] = [];
        let truncated = Boolean(res.stdout.truncated || res.stderr.truncated);

        if (merged.length > 0) {
          const req = {
            text: merged,
            command: args.command,
            ...(args.tool !== undefined ? { tool: args.tool } : {}),
            max_chars: maxChars,
            skip_diagnostics: customRe !== undefined,
          };
          const diagResp = await runKit<KitDiagResponse>("diag", req, {
            cwd: diagCwd,
            signal: exec.signal,
            caller: "check",
          });
          locations = diagResp.locations;
          if (customRe !== undefined) {
            const custom = sliceCustomPattern(merged, customRe, maxChars);
            diagnostics = custom.diagnostics;
            truncated = truncated || custom.truncated;
          } else {
            diagnostics = diagResp.diagnostics;
            truncated = Boolean(truncated || diagResp.truncated);
          }
        }

        return {
          ok: false,
          exitCode: res.exitCode ?? null,
          signal: res.signal ?? null,
          timedOut: Boolean(res.timedOut),
          aborted: Boolean(res.aborted),
          truncated,
          diagnostics,
          locations,
          durationMs,
        };
      },
      presentCall(args: CheckArgs): TerminalCallView {
        return {
          card: "terminal",
          title: args.command,
          ...(args.workdir !== undefined ? { cwd: args.workdir } : {}),
        };
      },
    }),
  );
}
