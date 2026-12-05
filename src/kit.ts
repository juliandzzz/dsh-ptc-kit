import { createRequire } from "node:module";
import { homedir } from "node:os";
import { isAbsolute, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { Context } from "@deepseek-ai/cordis";
import type { ToolExecution } from "@deepseek-ai/dsh-tools";
import type {} from "@deepseek-ai/dsh-working-directory";

const require = createRequire(import.meta.url);
const addonPath = fileURLToPath(new URL("../lib/ptc-kit.node", import.meta.url));

type Operation = "read" | "glob" | "grep" | "astGrep" | "outline" | "stagePatch" | "diag";

interface NativeCancellation {
  abort(): void;
}

interface NativeAddon {
  Cancellation: new () => NativeCancellation;
  execute(
    input: { operation: Operation; request: object },
    cwd: string,
    cancellation: NativeCancellation,
  ): Promise<unknown>;
}

export function expandTilde(input: string): string {
  if (input === "~") return homedir();
  if (input.startsWith("~/")) return resolve(homedir(), input.slice(2));
  return input;
}

export async function sessionCwd(ctx: Context, exec: ToolExecution): Promise<string> {
  if (exec.agent !== undefined) {
    const wd = ctx.get("workingDirectory");
    if (wd !== undefined) {
      const cwd = await wd.ensure(exec.agent, exec.signal);
      if (cwd !== undefined && cwd.length > 0) return cwd;
    }
  }
  return process.cwd();
}

export function hostPath(ctx: Context, path: string): string | undefined {
  return isAbsolute(path) && ctx.fs.processPathFromHostPath(path) === path ? path : undefined;
}

export function assertHostSearch(ctx: Context, cwd: string, path: string | undefined): void {
  if (
    !isAbsolute(cwd) ||
    hostPath(ctx, resolve(cwd)) === undefined ||
    hostPath(ctx, resolve(cwd, path ?? ".")) === undefined
  ) {
    throw new Error("native search requires a host-backed filesystem");
  }
}

interface RunKitOptions {
  cwd: string;
  signal?: AbortSignal;
  caller: string;
}

export async function runKit<T>(
  operation: Operation,
  request: object,
  { cwd, signal, caller }: RunKitOptions,
): Promise<T> {
  const abortError = () => new Error(`${caller}: aborted`);
  if (signal?.aborted) throw abortError();

  const addon = require(addonPath) as NativeAddon;
  const cancellation = new addon.Cancellation();
  const aborted = Promise.withResolvers<never>();
  const onAbort = () => {
    cancellation.abort();
    aborted.reject(abortError());
  };
  signal?.addEventListener("abort", onAbort, { once: true });

  try {
    const work = addon.execute({ operation, request }, cwd, cancellation);
    return (await Promise.race([work, aborted.promise])) as T;
  } catch (error) {
    if (signal?.aborted) throw abortError();
    const detail = error instanceof Error ? error.message : String(error);
    throw new Error(`${caller}: ${detail}`, { cause: error });
  } finally {
    signal?.removeEventListener("abort", onAbort);
  }
}

/** 3-hex UTF-16 FNV-1a line hash matching ptc-kit::hash::line_hash. */
export function lineHash(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  const u = h >>> 0;
  return ((u ^ (u >>> 12) ^ (u >>> 24)) & 0xfff).toString(16).padStart(3, "0");
}

/** Line splitter matching ptc-kit::hash::split_lines. */
export function splitLines(text: string): string[] {
  if (text.length === 0) return [];
  const normalized = text.replace(/\r\n/g, "\n");
  const trimmed = normalized.endsWith("\n") ? normalized.slice(0, -1) : normalized;
  if (trimmed.length === 0) return [];
  return trimmed.split("\n");
}
