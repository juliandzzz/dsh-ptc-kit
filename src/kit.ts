import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { Context } from "@deepseek-ai/cordis";
import type { ToolExecution } from "@deepseek-ai/dsh-tools";
import type {} from "@deepseek-ai/dsh-working-directory";

const PACKAGE_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const MAX_STDOUT_BYTES = 32 * 1024 * 1024;
const MAX_STDERR_BYTES = 256 * 1024;

export function resolveKitBinary(configured?: string): string {
  if (configured !== undefined && configured.trim().length > 0) {
    return expandTilde(configured.trim());
  }
  const candidates = [
    resolve(PACKAGE_ROOT, "crates/ptc-kit/target/release/ptc-kit"),
    resolve(PACKAGE_ROOT, "crates/ptc-kit/target/debug/ptc-kit"),
    resolve(homedir(), ".local/bin/ptc-kit"),
  ];
  for (const candidate of candidates) {
    if (existsSync(candidate)) return candidate;
  }
  return "ptc-kit";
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

export function resolveToolPath(rawPath: string, cwd: string): string {
  const expanded = expandTilde(rawPath);
  return isAbsolute(expanded) ? expanded : resolve(cwd, expanded);
}

export interface RunKitOptions {
  cwd: string;
  stdin?: string;
  signal?: AbortSignal;
  caller: string;
}

export function runKitJson<T>(
  binary: string,
  args: readonly string[],
  opts: RunKitOptions,
): Promise<T> {
  return new Promise<T>((resolvePromise, rejectPromise) => {
    if (opts.signal?.aborted) {
      rejectPromise(new Error(`${opts.caller}: aborted`));
      return;
    }
    const child = spawn(binary, args, {
      cwd: opts.cwd,
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });

    const stdoutChunks: Buffer[] = [];
    const stderrChunks: Buffer[] = [];
    let stdoutBytes = 0;
    let stderrBytes = 0;
    let stdoutOverflow = false;
    let settled = false;

    const finish = (err: Error | null, value?: T): void => {
      if (settled) return;
      settled = true;
      opts.signal?.removeEventListener("abort", onAbort);
      if (err !== null) rejectPromise(err);
      else resolvePromise(value as T);
    };

    const onAbort = (): void => {
      child.kill("SIGTERM");
      finish(new Error(`${opts.caller}: aborted`));
    };
    opts.signal?.addEventListener("abort", onAbort, { once: true });

    child.stdout.on("data", (chunk: Buffer) => {
      stdoutBytes += chunk.length;
      if (stdoutBytes > MAX_STDOUT_BYTES) {
        stdoutOverflow = true;
        child.kill("SIGTERM");
        return;
      }
      stdoutChunks.push(chunk);
    });

    child.stderr.on("data", (chunk: Buffer) => {
      if (stderrBytes < MAX_STDERR_BYTES) {
        stderrChunks.push(chunk);
        stderrBytes += chunk.length;
      }
    });

    child.on("error", (err) => {
      finish(new Error(`${opts.caller}: failed to run ptc-kit (${binary}): ${err.message}`));
    });

    child.on("close", (code, signal) => {
      if (stdoutOverflow) {
        finish(new Error(`${opts.caller}: ptc-kit output exceeded ${MAX_STDOUT_BYTES} bytes`));
        return;
      }
      const stdoutText = Buffer.concat(stdoutChunks).toString("utf8");
      const stderrText = Buffer.concat(stderrChunks).toString("utf8").trim();
      if (code !== 0) {
        const detail =
          stderrText || stdoutText.trim() || (signal ? `killed by ${signal}` : `exit ${code}`);
        finish(new Error(`${opts.caller}: ${detail}`));
        return;
      }
      try {
        const parsed = JSON.parse(stdoutText) as T;
        finish(null, parsed);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        finish(new Error(`${opts.caller}: invalid JSON from ptc-kit: ${msg}`));
      }
    });

    if (opts.stdin !== undefined) {
      child.stdin.end(opts.stdin, "utf8");
    } else {
      child.stdin.end();
    }
  });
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
