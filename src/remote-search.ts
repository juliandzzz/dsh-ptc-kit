/**
 * `glob` and `grep` for a call that targets a non-local environment: ripgrep runs there through
 * {@link CallEnvironment.exec}, and this host shapes its output like the native engine's response. Display paths are
 * relative to the call's directory, as the native engine shows them relative to the Session's working directory.
 * @module dsh-ptc-kit/remote-search
 */

import { posix } from "node:path";
import type { ToolEnvironmentTarget, ToolExecution } from "@deepseek-ai/dsh-tools";
import type { CallEnvironment, RemoteExecResult } from "./environment.js";
import { lineHash } from "./kit.js";

/** Directories excluded even when ignored files are included, matching the native walker. */
const VCS_DIRS = [".git", ".svn", ".hg", ".bzr", ".jj", ".sl"] as const;

function walkArgs(ignored: boolean, followLinks: boolean): string[] {
  const args = ignored
    ? ["--hidden", "--no-ignore", ...VCS_DIRS.map((dir) => `--glob=!${dir}`)]
    : [];
  if (followLinks) args.push("--follow");
  return args;
}

/** The display form of a path ripgrep printed relative to `root`. */
function displayPath(root: string | undefined, printed: string, cwd: string | undefined): string {
  const stripped = printed.startsWith("./") ? printed.slice(2) : printed;
  const joined = root === undefined ? stripped : posix.normalize(posix.join(root, stripped));
  if (cwd !== undefined && posix.isAbsolute(joined)) {
    const base = cwd.endsWith("/") ? cwd : `${cwd}/`;
    if (joined.startsWith(base)) return joined.slice(base.length);
  }
  return joined;
}

/** Fail on an error exit or on output the environment cut short. Exit 1 means no match. */
function checked(tool: string, result: RemoteExecResult): string {
  if (result.stdoutTruncated) {
    throw new Error(
      `${tool}: the search output exceeded what the environment returns in one message; narrow path, pattern, or include`,
    );
  }
  if (result.exitCode !== 0 && result.exitCode !== 1) {
    const detail =
      result.stderr.trim() || `ripgrep exited with ${result.exitCode ?? result.signal}`;
    throw new Error(`${tool}: ${detail}`);
  }
  return result.stdout;
}

export interface RemoteGlobRequest {
  pattern: string;
  path?: string;
  ignored: boolean;
  followLinks: boolean;
  maxResults: number;
}

/**
 * List files under `path` matching `pattern`, newest first.
 * @param env - per-call environment.
 * @param exec - the call.
 * @param target - the call's environment.
 * @param req - validated glob arguments.
 * @returns the native glob response fields.
 */
export async function remoteGlob(
  env: CallEnvironment,
  exec: ToolExecution,
  target: ToolEnvironmentTarget,
  req: RemoteGlobRequest,
): Promise<{ root: string; paths: string[]; total: number; truncated: boolean }> {
  let pattern = req.pattern.trim();
  while (pattern.startsWith("./")) pattern = pattern.slice(2);
  if (pattern.length === 0) throw new Error("glob: glob pattern must be non-empty");
  // Run in the search root, so ripgrep matches a pattern containing "/" relative to it, as the native matcher does.
  const result = await env.exec(exec, target, {
    argv: [
      "--files",
      "--sortr=modified",
      ...walkArgs(req.ignored, req.followLinks),
      `--glob=${pattern}`,
    ],
    ripgrep: true,
    workdir: req.path,
  });
  const matched = checked("glob", result)
    .split("\n")
    .filter((line) => line.length > 0)
    .map((line) => displayPath(req.path, line, target.cwd));
  const truncated = req.maxResults > 0 && matched.length > req.maxResults;
  return {
    root: req.path === undefined ? "." : displayPath(undefined, req.path, target.cwd),
    paths: truncated ? matched.slice(0, req.maxResults) : matched,
    total: matched.length,
    truncated,
  };
}

export interface RemoteGrepRequest {
  pattern: string;
  path?: string;
  include?: string;
  literal: boolean;
  ignoreCase: boolean;
  ignored: boolean;
  followLinks: boolean;
  maxMatches: number;
}

export interface RemoteGrepMatch {
  path: string;
  lineNumber: number;
  line: string;
  ref: string;
}

interface RipgrepJsonMatch {
  type: "match";
  data: { path: { text?: string }; lines: { text?: string }; line_number: number | null };
}

/**
 * Search UTF-8 files under `path` for `pattern`, sorted by path.
 * @param env - per-call environment.
 * @param exec - the call.
 * @param target - the call's environment.
 * @param req - validated grep arguments.
 * @returns matches with `line#hash` refs, and whether `maxMatches` cut them.
 */
export async function remoteGrep(
  env: CallEnvironment,
  exec: ToolExecution,
  target: ToolEnvironmentTarget,
  req: RemoteGrepRequest,
): Promise<{ matches: RemoteGrepMatch[]; truncated: boolean }> {
  const include = req.include;
  // A basename pattern means the same to ripgrep; a pattern with "/" is matched here, relative to the search root.
  const relativeInclude = include !== undefined && include.includes("/") ? include : undefined;
  const argv = [
    "--json",
    "--sort=path",
    ...walkArgs(req.ignored, req.followLinks),
    ...(req.literal ? ["--fixed-strings"] : []),
    ...(req.ignoreCase ? ["--ignore-case"] : []),
    ...(include !== undefined && relativeInclude === undefined ? [`--glob=${include}`] : []),
    "--regexp",
    req.pattern,
    ...(req.path === undefined ? [] : ["--", req.path]),
  ];
  const result = await env.exec(exec, target, { argv, ripgrep: true });
  const matches: RemoteGrepMatch[] = [];
  let truncated = false;
  for (const line of checked("grep", result).split("\n")) {
    if (!line.startsWith('{"type":"match"')) continue;
    const event = JSON.parse(line) as RipgrepJsonMatch;
    const printed = event.data.path.text;
    const raw = event.data.lines.text;
    const lineNumber = event.data.line_number;
    // Matches in non-UTF-8 files arrive base64-encoded without `text`; the native search skips such files.
    if (printed === undefined || raw === undefined || lineNumber === null) continue;
    if (relativeInclude !== undefined) {
      const fromRoot = req.path === undefined ? printed : posix.relative(req.path, printed);
      if (!posix.matchesGlob(fromRoot, relativeInclude)) continue;
    }
    if (req.maxMatches > 0 && matches.length >= req.maxMatches) {
      truncated = true;
      break;
    }
    const text = raw.replace(/\r?\n$/, "");
    const hash = lineHash(text);
    matches.push({
      path: displayPath(undefined, printed, target.cwd),
      lineNumber,
      line: text,
      ref: `${lineNumber}#${hash}`,
    });
  }
  return { matches, truncated };
}
