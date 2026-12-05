/**
 * Per-call execution environment of the kit's tools. A local call uses `ctx.fs` in the Session's working directory and
 * may hand host paths to the native engine. A call whose `exec.environment` names a non-local environment reads and
 * writes through `ctx.environments` (`EnvironmentFiles`), runs commands and ripgrep there through one self-contained
 * function, and keeps the native engine to in-memory work on text this host received.
 * @module dsh-ptc-kit/environment
 */

import type { Context } from "@deepseek-ai/cordis";
import type {
  EnvironmentContext,
  EnvironmentRegistry,
  EnvironmentRunner,
} from "@deepseek-ai/dsh-environment";
import type { FileSystem } from "@deepseek-ai/dsh-fs";
import { EnvironmentFiles } from "@deepseek-ai/dsh-fs-env";
import { remoteSandboxPolicy } from "@deepseek-ai/dsh-sandbox";
import type { SandboxExecutionPolicy } from "@deepseek-ai/dsh-sandbox";
import { EnvironmentUnavailableError } from "@deepseek-ai/dsh-tools";
import type { ToolEnvironmentTarget, ToolExecution } from "@deepseek-ai/dsh-tools";
import { z } from "zod";
import { sessionCwd } from "./kit.js";

/** The filesystem operations the kit's file tools use. */
export type CallFileOperations = Pick<
  FileSystem,
  | "resolve"
  | "processPath"
  | "stat"
  | "lstat"
  | "readText"
  | "writeText"
  | "deleteFile"
  | "moveFile"
>;

/** Files of one call: local `ctx.fs`, or the target environment's files. */
export interface CallFiles {
  readonly fs: CallFileOperations;
  /** Directory relative paths resolve against; undefined uses the environment's default directory. */
  readonly cwd: string | undefined;
  /** Options for `fs.resolve()` and `fs.lstat()`: `cwd` when defined, and the call's cancellation. */
  readonly resolveOptions: { readonly cwd?: string; readonly signal: AbortSignal };
  /** Whether paths may be handed to the native engine on this host. */
  readonly local: boolean;
  /** Existing local directory for native in-memory work. */
  readonly nativeCwd: string;
  /**
   * Map the policy this host resolved onto the call's machine.
   * @param policy - standing or approved policy, or undefined under an unsandboxed backend.
   * @returns the policy each mutation passes.
   */
  policy(policy: SandboxExecutionPolicy | undefined): Promise<SandboxExecutionPolicy | undefined>;
}

/** One command run in an environment. */
interface RemoteExecRequest {
  readonly argv: readonly string[];
  /** Prefix the environment's ripgrep executable and `--no-config`. */
  readonly ripgrep: boolean;
  /** Base directory; undefined uses the environment's default directory. */
  readonly cwd: string | undefined;
  /** Directory relative to `cwd`, or absolute. */
  readonly workdir: string | undefined;
}

/** Outcome of {@link remoteExec}. */
export interface RemoteExecResult {
  readonly exitCode: number | null;
  readonly signal: string | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly stdoutTruncated: boolean;
  readonly stderrTruncated: boolean;
  /** Directory the command ran in. */
  readonly cwd: string;
}

/**
 * Environment side of {@link CallEnvironment.exec}; sent as source text, so it references only its parameters.
 * @param request - argv and directories.
 * @param env - the environment context the daemon passes to the function.
 * @returns the exec outcome and the directory it ran in.
 */
async function remoteExec(
  request: RemoteExecRequest,
  env: EnvironmentContext,
): Promise<RemoteExecResult> {
  let argv = request.argv;
  if (request.ripgrep) {
    const rg = env.ripgrep;
    if (rg === undefined) {
      throw new Error(`ripgrep is not installed on this ${env.platform} machine`);
    }
    argv = [rg, "--no-config", ...request.argv];
  }
  const base = request.cwd ?? env.cwd;
  const cwd = request.workdir === undefined ? base : env.path.resolve(base, request.workdir);
  const result = await env.exec(argv, { cwd });
  return {
    exitCode: result.exitCode,
    signal: result.signal,
    stdout: result.stdout,
    stderr: result.stderr,
    stdoutTruncated: result.stdoutTruncated,
    stderrTruncated: result.stderrTruncated,
    cwd,
  };
}

const remoteExecResult = z.object({
  exitCode: z.number().int().nullable(),
  signal: z.string().nullable(),
  stdout: z.string(),
  stderr: z.string(),
  stdoutTruncated: z.boolean(),
  stderrTruncated: z.boolean(),
  cwd: z.string(),
});

interface Defined {
  readonly environments: EnvironmentRegistry;
  readonly files: EnvironmentFiles;
  readonly exec: EnvironmentRunner<RemoteExecRequest, RemoteExecResult>;
}

/** Selects each call's files and runs its commands where the call targets. One instance per plugin load. */
export class CallEnvironment {
  private defined: Defined | undefined;

  /** @param ctx - plugin context supplying `ctx.fs`, the working directory, and the optional `environments` service. */
  constructor(private readonly ctx: Context) {}

  /**
   * The files one call reads and writes.
   * @param exec - the call.
   * @returns local files for a local call; the target environment's files otherwise.
   * @throws EnvironmentUnavailableError when the call targets an environment and no `environments` service is loaded.
   */
  async files(exec: ToolExecution): Promise<CallFiles> {
    const target = exec.environment;
    if (target === undefined) {
      const cwd = await sessionCwd(this.ctx, exec);
      return {
        fs: this.ctx.fs,
        cwd,
        resolveOptions: { cwd, signal: exec.signal },
        local: true,
        nativeCwd: cwd,
        policy: async (policy) => policy,
      };
    }
    const { environments, files } = this.registry(target);
    const handle = environments.handle(target.id);
    return {
      fs: files.files(handle),
      cwd: target.cwd,
      resolveOptions: {
        ...(target.cwd === undefined ? {} : { cwd: target.cwd }),
        signal: exec.signal,
      },
      local: false,
      nativeCwd: process.cwd(),
      policy: (policy) =>
        remoteSandboxPolicy(
          policy,
          target.cwd,
          async () => (await environments.capabilities(handle, { signal: exec.signal })).cwd,
        ),
    };
  }

  /**
   * Run one command in the environment a call targets.
   * @param exec - the call; supplies cancellation.
   * @param target - the call's `exec.environment`.
   * @param request - argv, whether it is a ripgrep run, and its directory relative to the target's.
   * @param options - extra cancellation and the policy this host resolved for the call.
   * @returns the command outcome.
   * @throws EnvironmentUnavailableError when no `environments` service is loaded.
   */
  async exec(
    exec: ToolExecution,
    target: ToolEnvironmentTarget,
    request: { argv: readonly string[]; ripgrep: boolean; workdir?: string | undefined },
    options: { signal?: AbortSignal; policy?: SandboxExecutionPolicy | undefined } = {},
  ): Promise<RemoteExecResult> {
    const { environments, exec: run } = this.registry(target);
    const handle = environments.handle(target.id);
    const signal = options.signal ?? exec.signal;
    const sandbox = await remoteSandboxPolicy(
      options.policy,
      target.cwd,
      async () => (await environments.capabilities(handle, { signal })).cwd,
    );
    return run(
      handle,
      {
        argv: [...request.argv],
        ripgrep: request.ripgrep,
        cwd: target.cwd,
        workdir: request.workdir,
      },
      { signal, ...(sandbox === undefined ? {} : { sandbox }) },
    );
  }

  /** The loaded registry and the functions defined on it, redefined when the service instance changes. */
  private registry(target: ToolEnvironmentTarget): Defined {
    const environments = this.ctx.get("environments");
    if (environments === undefined) throw new EnvironmentUnavailableError(target.id);
    if (this.defined?.environments !== environments) {
      this.defined = {
        environments,
        files: new EnvironmentFiles(environments),
        exec: environments.define(remoteExec, { result: remoteExecResult }),
      };
    }
    return this.defined;
  }
}
