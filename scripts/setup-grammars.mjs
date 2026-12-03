#!/usr/bin/env node
// Fetch the tree-sitter grammar sources pinned in crates/ptc-kit-grammars/grammars.json.
//
// The Cargo build never touches the network: `build.rs` compiles whatever is in
// ${PTC_KIT_GRAMMAR_CACHE:-$CARGO_HOME/ptc-kit-grammars}/<helix-revision>/<source-id>@<rev>
// and fails with an instruction to run this script when a source is missing.
//
// Cache directories are immutable and revision-keyed: a successful fetch is checked
// out in a staging directory and published by rename, so concurrent worktrees pinned
// to other revisions never share or mutate a checkout.
//
// Usage:
//   node scripts/setup-grammars.mjs           fetch missing sources (migrating the
//                                             legacy non-revision-keyed layout)
//   node scripts/setup-grammars.mjs --check   verify the cache without fetching

import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const manifestPath = join(repoRoot, "crates/ptc-kit-grammars/grammars.json");

const args = new Set(process.argv.slice(2));
const checkOnly = args.has("--check");
if ([...args].some((arg) => arg !== "--check")) {
  console.error("usage: node scripts/setup-grammars.mjs [--check]");
  process.exit(2);
}

const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
const cacheRoot = process.env.PTC_KIT_GRAMMAR_CACHE
  ? resolve(process.env.PTC_KIT_GRAMMAR_CACHE)
  : join(process.env.CARGO_HOME || join(homedir(), ".cargo"), "ptc-kit-grammars");
const revisionRoot = join(cacheRoot, manifest.helix_revision);

const grammarsBySource = new Map();
for (const grammar of manifest.grammars) {
  const list = grammarsBySource.get(grammar.source) ?? [];
  list.push(grammar);
  grammarsBySource.set(grammar.source, list);
}

if (checkOnly) {
  const problems = [];
  for (const source of manifest.sources) {
    const dir = sourceDir(source);
    const problem = await sourceProblem(source, dir);
    if (problem) problems.push(`${source.id}: ${problem}`);
  }
  if (problems.length > 0) {
    console.error("[ptc-kit] grammar cache is incomplete or dirty:");
    for (const problem of problems) console.error(`  ${problem}`);
    console.error("[ptc-kit] run: node scripts/setup-grammars.mjs");
    process.exit(1);
  }
  console.log(`[ptc-kit] ${manifest.sources.length} grammar sources verified at ${revisionRoot}`);
  process.exit(0);
}

console.log(`[ptc-kit] cache: ${revisionRoot}`);
let failed = 0;
await runPool(manifest.sources, 6, async (source) => {
  try {
    const status = await ensureSource(source);
    console.log(`[ptc-kit] ${source.id}: ${status}`);
  } catch (error) {
    failed += 1;
    console.error(`[ptc-kit] ${source.id}: ${error.message}`);
  }
});
if (failed > 0) {
  console.error(`[ptc-kit] ${failed} grammar source(s) failed to provision`);
  process.exit(1);
}
console.log(`[ptc-kit] ${manifest.sources.length} grammar sources ready at ${revisionRoot}`);
console.log("[ptc-kit] rebuild with: cargo build -p ptc-kit --locked");

function sourceDir(source) {
  return join(revisionRoot, `${source.id}@${source.rev}`);
}

function legacyDir(source) {
  return join(revisionRoot, source.id);
}

async function ensureSource(source) {
  const finalDir = sourceDir(source);
  if (existsSync(finalDir)) {
    const problem = await sourceProblem(source, finalDir);
    if (problem) {
      throw new Error(
        `${finalDir} is not a valid pinned checkout (${problem}); remove it and rerun`,
      );
    }
    return "up to date";
  }

  const legacy = legacyDir(source);
  if (existsSync(legacy)) {
    const problem = await sourceProblem(source, legacy);
    if (!problem) {
      await rename(legacy, finalDir);
      return "migrated from legacy cache layout";
    }
    console.warn(`[ptc-kit] ignoring invalid legacy cache ${legacy}: ${problem}`);
  }

  const stagingRoot = join(revisionRoot, ".staging");
  await mkdir(stagingRoot, { recursive: true });
  const staging = join(
    stagingRoot,
    `${source.id}-${source.rev.slice(0, 8)}-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2)}`,
  );
  try {
    await mkdir(staging);
    await git(staging, ["init", "--quiet"]);
    await git(staging, ["remote", "add", "origin", source.repo]);
    await git(staging, ["fetch", "--quiet", "--depth", "1", "origin", source.rev]);
    await git(staging, ["checkout", "--quiet", "--detach", "FETCH_HEAD"]);
    const problem = await checkoutProblem(source, staging);
    if (problem) throw new Error(`staged checkout failed validation: ${problem}`);
    await writeFile(
      join(staging, ".ptc-kit-source.json"),
      `${JSON.stringify({ repo: source.repo, rev: source.rev, helix_revision: manifest.helix_revision }, null, 2)}\n`,
    );
    try {
      await rename(staging, finalDir);
    } catch (error) {
      if (!existsSync(finalDir)) throw error;
      const existing = await sourceProblem(source, finalDir);
      if (existing) throw error;
    }
  } finally {
    await rm(staging, { recursive: true, force: true });
  }
  return "fetched";
}

async function sourceProblem(source, dir) {
  const problem = await checkoutProblem(source, dir);
  if (problem) return problem;
  try {
    const marker = JSON.parse(await readFile(join(dir, ".ptc-kit-source.json"), "utf8"));
    if (marker.repo !== source.repo || marker.rev !== source.rev) return "stale provenance marker";
    return null;
  } catch (error) {
    return error.message;
  }
}

async function checkoutProblem(source, dir) {
  if (!existsSync(join(dir, ".git"))) return "no git checkout";
  try {
    const head = (await git(dir, ["rev-parse", "HEAD"])).trim();
    if (head !== source.rev) return `HEAD is ${head}, expected ${source.rev}`;
    const status = (await git(dir, ["status", "--porcelain", "--untracked-files=no"])).trim();
    if (status !== "") return `checkout has local modifications: ${status.split("\n")[0]}`;
    for (const grammar of grammarsBySource.get(source.id) ?? []) {
      const parser = join(dir, grammar.path ?? "", grammar.parser ?? "src/parser.c");
      if (!existsSync(parser)) return `missing ${parser}`;
    }
    return null;
  } catch (error) {
    return error.message;
  }
}

function git(cwd, args) {
  return new Promise((resolvePromise, reject) => {
    const child = spawn("git", args, { cwd, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("error", reject);
    child.on("close", (code) => {
      if (code === 0) resolvePromise(stdout);
      else reject(new Error(`git ${args.join(" ")} failed (${code}): ${stderr.trim()}`));
    });
  });
}

async function runPool(items, limit, worker) {
  const queue = [...items];
  const workers = Array.from({ length: Math.min(limit, queue.length) }, async () => {
    while (queue.length > 0) {
      const item = queue.shift();
      await worker(item);
    }
  });
  await Promise.all(workers);
}
