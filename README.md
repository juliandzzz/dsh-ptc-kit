# dsh-ptc-kit

A fast, Rust-backed **Programmatic Tool Calling (PTC)** toolset for **DeepSeek Harness (DSH)** that replaces DSH's built-in `read`, `glob`, `grep`, `write`, `edit`, and `apply_patch` tools with composable, schema-driven tools (`read`, `glob`, `grep`, `outline`, `patch`, `create_file`, `move_file`, `delete_file`, `check`) — plus structure-aware output budgeting and mode/model-specific prompt guidance.

Designed to be mounted **inside your PTC preset** (alongside `@deepseek-ai/dsh-tool-registry-ptc`), leaving `standard`, `minimal`, and other presets completely untouched.

## Why `dsh-ptc-kit`?

In DeepSeek Harness's PTC (`run_code`) mode, models frequently fall back to stuffing `tools.bash(...)` with multi-command pipelines, `sed`/`awk`, `python -c`, or `cat << 'EOF'` heredocs — and then break on nested TypeScript + shell quoting and escaping bugs. That happens because of **tool-interface friction**, not because models prefer bash: when file discovery, symbol navigation, multi-file editing, and parallel checks lack clean programmatic return values, shelling out becomes the path of least resistance.

- **Eliminate `bash` + heredoc fallback & escaping bugs**: Gives the agent structured TypeScript primitives (`glob`, `grep`, `outline`, `read`, `patch`, `create_file`, `move_file`, `delete_file`, `check`) so it filters, transforms, edits, and verifies directly in `run_code` instead of nesting shell scripts inside `tools.bash(...)`.
- **Spend fewer context tokens on exploration**: Inspect an outline first, read only the exact symbol or line ranges you need, and get bounded compiler/test diagnostics instead of raw log dumps.
- **Prevent drifted edits**: Every line returned by `read`, `grep`, and `outline` carries a short content hash (`line#hash`). `patch` verifies every hash and symbol across all target files atomically before writing a single byte.
- **Run checks in parallel**: `check` is concurrency-safe, so multiple build, test, lint, and typecheck commands run side by side under `Promise.all` and return compact pass/fail summaries with deduplicated `file:line` locations.
- **Smart output budgeting & prompt tuning**: Keeps small fields and multiple `inspect(...)` entries 100% intact via water-filling, trims only oversized fields on clean line boundaries with exact `read({ path, start, end })` spill coordinates, preserves images, and injects mode/model-specific workflow guidance (0 tokens for non-matching models).

## Before & After: Eliminating Shell Friction & Composing Multi-Step Work

Consider a routine task: **find `createSession`, update its signature and callers across 3 files, and verify typecheck + tests.**

### Before (default DSH tools)

Without composable PTC primitives, agents hit one of two failure modes:

1. **Turn explosion & context bloat** — bouncing across 8–10 sequential turns (`grep` dumps 60 raw hits -> 3 full-file `read`s -> 3 single-file `edit` calls with whitespace/drift retries -> serial `bash` typecheck + test dumps -> another `read` to inspect the failing line).
2. **Fragile `bash` + heredoc workarounds in `run_code`** — trying to avoid 10 turns by stuffing `rg`, `sed`, `python3 -c`, or `cat << 'EOF'` scripts into `tools.bash(...)`, which routinely fails on double-escaped quotes, backslashes, and `$` expansion while running checks serially:

```ts
// Common PTC anti-pattern caused by tool-interface friction:
const out = await tools.bash({
  description: "Search, patch files with python heredoc, and run checks",
  command: `rg -n 'createSession\\(' src && python3 - <<'EOF'
# nested JS string + bash quoting + Python regex escaping -> brittle & error-prone
...
EOF
pnpm typecheck && pnpm test`,
});
```

### After (`dsh-ptc-kit` in PTC `run_code` mode)

All discovery, filtering, editing, parallel verification, and failure lookup collapse into **2 composed steps** — and intermediate reads/filtering inside `run_code` cost **0 context tokens**:

**Step 1 — Discover, resolve enclosing symbols, and read only the relevant functions:**

```ts
// 1. Parallel discovery (0 context tokens until inspect)
const [hits, pkg] = await Promise.all([
  tools.grep({ pattern: String.raw`\bcreateSession\s*\(`, path: "src", include: "*.ts" }),
  tools.read({ path: "package.json" }),
]);

// 2. Deduplicate hits in TypeScript and map each hit to its enclosing declaration
const unique = hits.matches.filter(
  (m, i, arr) => arr.findIndex((x) => x.path === m.path && Math.abs(x.lineNumber - m.lineNumber) < 20) === i,
);
const outlines = await Promise.all(
  unique.map((m) => tools.outline({ path: m.path, atLine: m.lineNumber })),
);
const slices = await Promise.all(
  unique.map((m, i) => {
    const sym = outlines[i].enclosing;
    return sym
      ? tools.read({ path: m.path, start: sym.start, end: sym.end })
      : tools.read({ path: m.path, around: m.lineNumber, ctx: 10 });
  }),
);

// 3. Surface only the exact slices (with line#hash refs ready for patch)
inspect({
  scripts: Object.keys(JSON.parse(pkg.text).scripts ?? {}),
  targets: unique.map((m, i) => ({
    loc: `${m.path}:${m.ref}`,
    symbol: outlines[i].enclosing?.qualifiedName,
    code: slices[i].formatted,
  })),
});
```

**Step 2 — Atomic multi-file edit, parallel verification, and same-turn failure diagnosis:**

```ts
// 1. Verify and apply edits across all 3 files atomically (all-or-nothing)
const edited = await tools.patch({
  files: [
    { path: "src/session.ts", edits: [{ symbol: "createSession", lines: ["export function createSession(ctx: Context, opts: Options) {", "  // ...", "}"] }] },
    { path: "src/server.ts",  edits: [{ in: "Server.handle", find: "createSession(opts)", replace: "createSession(this.ctx, opts)" }] },
    { path: "src/cli.ts",     edits: [{ from: "84#91c", lines: ["  const session = createSession(ctx, opts);"] }] },
  ],
});

// 2. Run typecheck and tests concurrently; only bounded diagnostics come back
const [typecheck, tests] = await Promise.all([
  tools.check({ command: "pnpm typecheck" }),
  tools.check({ command: "pnpm test" }),
]);

// 3. If anything failed, pull the implicated source window in the same turn
const firstFail = typecheck.locations?.[0] ?? tests.locations?.[0];
const failureContext = firstFail
  ? (await tools.read({ path: firstFail.path, around: firstFail.line, ctx: 6 })).formatted
  : null;

inspect({
  ok: typecheck.ok && tests.ok,
  edited: edited.affectedPaths,
  typecheck,
  tests,
  failureContext,
});
```

> **In standard tool-calling mode** (without `run_code`), the same tools still cut round trips and token burn: `outline` avoids full-file reads, a single `patch` call updates multiple files atomically by symbol or `line#hash`, and multiple `check` calls run in parallel with compact diagnostics.

## Included Tools

| Tool | What it does |
| --- | --- |
| `read` | Reads UTF-8 files (whole file, line range, or symmetric context window) with `line#hash` anchors ready for patching. |
| `glob` | Fast `.gitignore`-aware file discovery sorted by modification time (`ignored: true` to include hidden/ignored files; `followLinks: true` to traverse symlinks). |
| `grep` | Single-pass regex or literal content search with `line#hash` anchors, case-insensitive matching, path-relative include globs, and optional `ignored` / `followLinks` flags. |
| `ast_grep` | Structural tree-sitter AST search with metavariables (`$VAR`, `$$$ARGS`, `$_`), returning verified `startRef`/`endRef` (`line#hash`), captured bindings, and enclosing symbol names across all tree-sitter grammars. |
| `outline` | Structural code and document outlines across 59 languages and formats with symbol spans and enclosing-declaration lookup (`atLine`). |
| `patch` | Atomic single- or multi-file edits to existing files by symbol name (`symbol`, `beforeSymbol`, `afterSymbol`), verified `line#hash` range, scoped literal find/replace, or tree-sitter AST rewrite (`{ ast, rewrite }`), with bounded hunk diff metadata for DSH UI cards. |
| `create_file` | Create a new UTF-8 file from a string or line array (refuses existing files by default unless `overwrite: true`). |
| `move_file` | Move or rename a regular file via `ctx.fs.moveFile` (refuses symlinks, self-moves, and existing destinations unless `overwrite: true`). |
| `delete_file` | Delete a regular file via `ctx.fs.deleteFile` (refuses directories and symlinks). |
| `check` | Concurrency-safe build, test, lint, and typecheck runner with compact pass/fail output and deduplicated `file:line` diagnostics. |

> Together, `patch`, `create_file`, `move_file`, and `delete_file` cover the full UTF-8 file lifecycle with flat schemas, so built-in `write`, `edit`, and `apply_patch` can all be disabled inside PTC presets.

Supported `check` diagnostic parsers: `cargo`, `tsc`, `python`, `go`, `node`, `lean`, `cc`, `typst`, `latex`, `dotnet`, `jvm`, `cmake`, `terraform`, `ocaml`, `coq`, `isabelle`, `tla`, `smtlib2`, and `generic` (plus custom regex via `pattern`).

### Execution environments

Every tool except `ast_grep` declares `environment: "bound"`, so a call bound to a remote execution environment (`exec.environment`, provided by the experimental `@deepseek-ai/dsh-environment` service) runs on that machine. `ast_grep` declares no environment, so DSH refuses it for such calls (`ENVIRONMENT_UNSUPPORTED`).

- `read`, `outline`, `patch`, `create_file`, `move_file`, and `delete_file` read and write through `@deepseek-ai/dsh-fs-env`. The native engine works on the text this host receives, and mutations carry the call's sandbox policy remapped to the target's directory.
- `glob` and `grep` run the environment's own ripgrep (`env.ripgrep`, installed by its provider) and return the same fields as the native search. Paths are shown relative to the target directory. A search whose output exceeds one environment message fails and asks for a narrower query.
- `check` runs `bash -c` in the environment with the call's sandbox policy. It does not apply DSH shell environment variables. Output arrives only after the command exits, so a timed-out or cancelled run reports no output. Diagnostics are parsed on this host.
- Escalation prompts for denied writes do not name the target environment.

## Quick Start

### Prerequisites

- **DeepSeek Harness (DSH)** `>= 0.2.3-alpha.3`
- **Node.js 22+** and **pnpm**
- **Rust toolchain** (edition 2024), a **C/C++ compiler**, and **Git**

### 1. Clone and build

```bash
git clone https://github.com/juliandzzz/dsh-ptc-kit.git
cd dsh-ptc-kit
pnpm install
node scripts/setup-grammars.mjs   # fetch pinned parser sources once
pnpm run build                   # compile the native addon and the TypeScript plugin
```

The plugin loads the native addon from its build directory. It does not need Helix, a grammar directory, or a `ptc-kit` command on `PATH`.

### 2. Mount inside your PTC preset

Mount `dsh-ptc-kit` **only inside your PTC preset's `config.plugins` list** (not at the top level of `cordis.patch.yml` and not inside non-PTC presets), so `standard`, `minimal`, and other presets keep their default tools untouched.

Inside your PTC preset (`@deepseek-ai/dsh-agent-preset`) in `~/.dsh/profiles/<profile>/cordis.patch.yml`, disable the overlapping `tool-fs` tools, omit/disable `tool-fs-search`, and add `dsh-ptc-kit` alongside `tool-registry-ptc`:

```yaml
- id: preset-ptc-custom
  name: '@deepseek-ai/dsh-agent-preset'
  config:
    id: ptc-custom
    plugins:
      # ... your other preset plugins ...
      - id: tool-fs
        name: '@deepseek-ai/dsh-tool-fs'
        config:
          read: false
          write: false
          edit: false
          applyPatch: false
      # omit or disable tool-fs-search (replaced by dsh-ptc-kit glob/grep)
      - id: dsh-ptc-kit
        name: 'file:///path/to/dsh-ptc-kit/lib/index.js'
      # ... keep tool-registry-ptc enabled for PTC (run_code) mode ...
      - id: tool-registry-ptc
        name: '@deepseek-ai/dsh-tool-registry-ptc'
```

Restart the DSH host after updating the plugin: Node loads the native addon once per process. If you have an older `binaryPath` configuration, remove it; the plugin no longer launches a CLI.

## Configuration

All options are optional and work out of the box with sensible defaults:

| Option | Type | Default | Description |
| --- | --- | --- | --- |
| `read` | `boolean` | `true` | Enable the `read` tool. |
| `glob` | `boolean` | `true` | Enable the `glob` tool. |
| `grep` | `boolean` | `true` | Enable the `grep` tool. |
| `astGrep` | `boolean` | `true` | Enable the `ast_grep` tool. |
| `outline` | `boolean` | `true` | Enable the `outline` tool. |
| `patch` | `boolean` | `true` | Enable the `patch` tool. |
| `createFile` | `boolean` | `true` | Enable the `create_file` tool. |
| `moveFile` | `boolean` | `true` | Enable the `move_file` tool. |
| `deleteFile` | `boolean` | `true` | Enable the `delete_file` tool. |
| `check` | `boolean` | `true` | Enable the `check` tool. |
| `defaultMaxGlobResults` | `number` | `2000` | Default maximum paths returned by `glob` (`0` = unlimited). |
| `defaultMaxGrepMatches` | `number` | `500` | Default maximum matches returned by `grep` (`0` = unlimited). |
| `defaultMaxAstGrepMatches` | `number` | `200` | Default maximum matches returned by `ast_grep` (`0` = unlimited). |
| `promptGuide` | `string \| { ptc?: string; standard?: string }` | *(none)* | Workflow guide markdown injected after tool schemas (no prompt prose is hardcoded in plugin source). |
| `modelGuidance` | `boolean` | `true` | Master toggle for configured `modelRules` (`false` disables all rules without deleting them from config). |
| `modelRules` | `ModelPromptRule[]` | `[]` | Model-specific guidance rules configured in `cordis.patch.yml`. |
| `outputBudget` | `boolean \| OutputBudgetConfig` | `true` | Structure-aware output budgeting for PTC `run_code` (`maxBytes`: 24 KiB) plus tiered persisted `tool/ptc-dispatch` log trimming (`dispatchLogSummaryMaxBytes`: 256 B single-line summary for navigation/context tools; `dispatchLogMaxBytes`: 1024 B cap for general sub-calls; `0` disables). Set `false` to disable. |

## Prompt & Model Guidance

`dsh-ptc-kit` keeps **zero prompt prose hardcoded in source** — both the workflow guide (`promptGuide`) and model-specific rules (`modelRules`) are configured transparently in your `cordis.patch.yml` so you can tune wording without rebuilding the plugin:

1. **Workflow guide (`promptGuide`)**: Pass either a markdown string (used directly in PTC-only presets) or `{ ptc?: string, standard?: string }` (auto-selected by detected mode). Injected right after `TOOLS_SDK` when non-empty.
2. **Model-specific rules (`modelRules`)**: Defaults to `[]`. Each rule supports:
   - `id` — optional label for readability
   - `model` — case-insensitive regex matched against the active model ID
   - `provider` — case-insensitive regex matched against the active provider ID
   - `mode` — `ptc`, `standard`, or `any` (default)
   - `role` — `root`, `subagent`, or `any` (default)
   - `enabled` — set `false` to disable a rule without removing it
   - `text` — markdown guidance injected when all filters match (0 tokens for non-matching models)

### Recommended `promptGuide` & `modelRules` for `cordis.patch.yml`

Copy and adapt the block below under `- id: dsh-ptc-kit` -> `config:` in your PTC preset:

```yaml
- id: dsh-ptc-kit
  name: 'file:///path/to/dsh-ptc-kit/lib/index.js'
  config:
    outputBudget:
      maxBytes: 24576
      dispatchLogMaxBytes: 1024
      dispatchLogSummaryMaxBytes: 256
    promptGuide: |
      ## Tool Calls

      - **Closed-loop execution**: Treat each `run_code` call as a TypeScript program that completes an entire deterministic closed loop. End the turn only at the next genuine semantic decision or final answer — stay inside the same `run_code` call while the next read, `line.ref` lookup, edit, check, or failure-line lookup is already deterministic:
        - **Read phase**: Batch independent parallel-safe calls (`glob`, `grep`, `ast_grep`, `outline`, `read`, `check`) in `Promise.all` / `Promise.allSettled` ahead of exclusive calls (`patch`, `create_file`, `move_file`, `delete_file`, `bash`) so exclusive barriers never split a read batch; attach `.catch(() => null)` on speculative paths.
        - **Transform & write phase**: Run control flow, filtering, parsing, and `line.ref` extraction in TypeScript (zero context tokens). Bind large `create_file` or `patch` payloads to top-level `const` line arrays **before** `await`ing reads/writes (never inline in the tool call or inside blocks): `run_code` retains initialized top-level variables across calls even if a later tool call throws, so retries reuse or tweak the variable instead of regenerating the text. Combine related multi-file edits into one atomic `tools.patch` (sequenced with `create_file`/`move_file`/`delete_file` when needed); for structural queries or multi-file syntax refactors, chain `tools.ast_grep` (filtering `m.captures` / `m.enclosing` in TypeScript) into `tools.patch` (`{ ast, rewrite, all: true }`). Reserve `tools.bash` for external CLI/git/network/process programs — never file listing, reading, or text/AST search (`glob`/`grep`/`ast_grep`/`outline`/`read` are native Rust/ripgrep tools that accept any path including `/tmp` and run in parallel) — keeping each call to one program (await short ones sequentially outside `Promise.all`; overlap slow non-check commands with `run_in_background: true` + `job_output({ wait: true })`; use `tools.check` for parallel build/test/lint/typecheck; delegate only heavy multi-MB/tabular CSV/Parquet/JSONL processing to a dedicated Node/Python/DuckDB script).
        - **Close the loop**: When you know a target file but lack a fresh `line#hash`, call `read` → extract `line.ref` → apply `patch` in the same turn. Close every write turn on either parallel `tools.check` (plus reading the first failure location when red) or prefetching the next edit target's fresh `line#hash` via `read`/`outline` (always re-read before a second edit pass on the same file).
      - **Context boundary**: Computation inside `run_code` costs zero context tokens; `inspect(...)` is the boundary.
        - Outline unfamiliar large files (>150 lines) or resolve `grep` hits via `outline({ path, atLine })` before slicing exact spans with `read({ path, start, end })`.
        - Parse `f.text`, filter `f.lines`, and inspect only `f.formatted` (keeping payloads compact instead of dumping full tool objects). On green `tools.check`, inspect `{ ok: true, durationMs }`; on red, inspect `diagnostics` plus the implicated source window.
      - **Runtime**: Use absolute `file://` URLs for local `await import(...)`, pass explicit executable paths and `env` (including `PATH`) when spawning child processes directly, and read small config/structured files in full before parsing.

      ### Examples

      #### 1. Parallel discovery, enclosing symbol slices, and exclusive CLI calls

      ```typescript
      // 1. Parallel discovery: hashed grep + doc outline + full config read.
      const [hits, readmeMap, pkg] = await Promise.all([
        tools.grep({ pattern: String.raw`\bcreateSession\s*\(`, path: "src", include: "*.ts" }),
        tools.outline({ path: "README.md" }),
        tools.read({ path: "package.json" }),
      ]);

      // 2. Dedupe hits in TS (0 context tokens), resolve enclosing symbols, and slice exact spans.
      const defs = hits.matches.filter(m => /\b(export|function|class|const)\b/.test(m.line));
      const targets = [];
      for (const m of defs.length ? defs : hits.matches) {
        if (targets.some(t => t.path === m.path && Math.abs(t.lineNumber - m.lineNumber) < 20)) continue;
        targets.push(m);
        if (targets.length === 3) break;
      }
      const outlines = await Promise.all(targets.map(m => tools.outline({ path: m.path, atLine: m.lineNumber })));
      const slices = await Promise.all(
        targets.map((m, i) => {
          const sym = outlines[i].enclosing;
          return sym
            ? tools.read({ path: m.path, start: sym.start, end: sym.end })
            : tools.read({ path: m.path, around: m.lineNumber, ctx: 12 });
        }),
      );

      // 3. Run exclusive atomic CLI calls after parallel reads (never glued with `;` or pipes).
      const status = await tools.bash({ description: "Get git status", command: "git status --porcelain=v1" });
      const recent = await tools.bash({ description: "Get recent commits", command: "git log -n 3 --oneline" });

      const linesOf = r => (r.kind === "foreground" && r.exitCode === 0 ? r.stdout.text.split("\n").filter(Boolean) : []);
      const pkgJson = JSON.parse(pkg.text);
      inspect({
        scripts: Object.keys(pkgJson.scripts ?? {}),
        readmeOutline: readmeMap.formatted,
        totalHits: hits.matches.length,
        snippets: targets.map((m, i) => ({ loc: `${m.path}:${m.ref}`, code: slices[i].formatted })),
        git: { changed: linesOf(status).slice(0, 10), recent: linesOf(recent) },
      });
      ```

      #### 2. Single-file `tools.patch` -> `tools.check` -> same-turn failure diagnosis

      ```typescript
      const edited = await tools.patch({
        files: [{
          path: "src/lib.rs",
          edits: [
            { after: "3#91c", lines: ["use std::path::Path;"] },
            { symbol: "Engine::run", lines: ["pub fn run(path: &Path) -> io::Result<()> {", "    Ok(())", "}"] },
            { in: "helper", find: "old_call()", replace: "new_call()" },
          ],
        }],
      });
      if (edited.skipped) {
        inspect(edited);
      } else {
        const check = await tools.check({ command: "cargo test", tool: "cargo" });
        if (check.ok) {
          inspect({ ok: true, durationMs: check.durationMs, affectedPaths: edited.affectedPaths });
        } else {
          const loc = check.locations?.[0];
          const src = loc ? await tools.read({ path: loc.path, around: loc.line, ctx: 4 }) : null;
          inspect({ ...check, source: src ? src.formatted : null });
        }
      }
      ```

      #### 3. Same-turn `read` -> `line.ref` -> `create_file` + multi-file `patch` -> parallel `check`

      ```typescript
      // Bind large payloads to top-level consts before await so they survive runtime tool errors.
      const clientLines = ["export function newClient() {", "  return {};", "}"];
      const [a, c] = await Promise.all([
        tools.read({ path: "src/a.ts", start: 1, end: 40 }),
        tools.read({ path: "src/c.ts", start: 1, end: 60 }),
      ]);
      const xLine = a.lines.find(l => l.text.includes("const x = 0;"));
      const importLine = c.lines.find(l => l.text.startsWith("import "));
      await tools.create_file({ path: "src/client.ts", content: clientLines });
      const patched = await tools.patch({
        files: [
          { path: "src/a.ts", edits: [{ from: xLine!.ref, lines: ["const x = 1;"] }] },
          { path: "src/b.ts", edits: [{ symbol: "legacyHelper", lines: [] }] },
          { path: "src/c.ts", edits: [{ after: importLine!.ref, lines: ["import { newClient } from './client.js';"] }] },
        ],
      });
      const [typecheck, tests] = await Promise.all([
        tools.check({ command: "pnpm typecheck" }),
        tools.check({ command: "pnpm test" }),
      ]);
      inspect({ ok: typecheck.ok && tests.ok, affectedPaths: patched.affectedPaths, typecheck, tests });
      ```

      #### 4. Structural codemod: `ast_grep` -> TS capture filter -> atomic `patch` -> `check`

      ```typescript
      const hits = await tools.ast_grep({ pattern: "createClient($HOST, $PORT)", path: "src", include: "*.ts" });
      const paths = [...new Set(hits.matches.filter(m => m.captures?.PORT !== "0").map(m => m.path))];
      if (paths.length === 0) {
        inspect({ matched: hits.matches.length, updated: 0 });
      } else {
        const patched = await tools.patch({
          files: paths.map(path => ({
            path,
            edits: [{ ast: "createClient($HOST, $PORT)", rewrite: "createClient({ host: $HOST, port: $PORT })", all: true }],
          })),
        });
        const check = await tools.check({ command: "pnpm typecheck" });
        inspect({ ok: check.ok, affectedPaths: patched.affectedPaths, diagnostics: check.diagnostics });
      }
      ```
    modelGuidance: true
    modelRules:
      - id: deepseek-ptc-discipline
        model: '(^|/)deepseek-'
        mode: ptc
        text: |
          - Never use `tools.bash` to list, read, search, or parse files (`ls`, `find`, `cat`, `head`, `tail`, `sed`, `awk`, `wc`, `grep`, `rg`, or `python3 -c` text/JSON/HTML scripts — even inside `/tmp` clones or downloads). Always use the native parallel Rust/ripgrep tools (`tools.glob`, `tools.grep`, `tools.ast_grep`, `tools.outline`, `tools.read`) in `Promise.all` and filter, count, `JSON.parse`, or regex-extract directly in TypeScript; immediately leave `tools.bash` once a `git`/`curl`/CLI command finishes.
          - Never put any `tools.bash` call inside `Promise.all` or pack multi-command shell scripts (`set -e`, `for`, `&&`, pipes) into `tools.bash`; batch parallel-safe reads/searches first, await single external CLI commands sequentially after, and run build/test/lint/format checks via `tools.check` in `Promise.all`.
          - Close the full deterministic loop in one `run_code` turn — both for exploration (`glob`/`grep`/`outline` → filter in TS → `Promise.all(read)`) and for edits (`read` → `line.ref` → `patch` → `check` or next-target prefetch); never emit single-call `run_code` micro-turns or stop after a bare `tools.patch`.
          - Use `symbol` or `from`/`to` `line#hash` spans for multi-line edits in `tools.patch`; never paste multi-line source blocks into `find`.
      - id: gpt-no-redundant-sandbox-escalation
        model: '^gpt-'
        mode: any
        text: '- Omit `sandbox_permissions` and `justification` whenever the active file policy is already `danger-full-access` or approvals are disabled; escalate only after an explicit sandbox denial.'
      - id: gpt-ptc-subagent-restraint
        model: '^gpt-'
        mode: ptc
        role: root
        text: '- For bounded single-repo tasks (<30 files), execute directly in the main session with `Promise.all` and atomic multi-file `tools.patch`; do not spawn subagents, call `create_goal` for single-turn work, or reload already-loaded skills.'
      - id: gemini-ptc-discipline
        model: '^gemini-'
        mode: ptc
        text: |
          - Batch independent `tools.grep` / `tools.ast_grep` / `tools.read` / `tools.outline` calls in one `Promise.all` ahead of exclusive writes; never emit single-query micro-turns or place `tools.patch`/`create_file`/`move_file`/`delete_file` inside the same `Promise.all` as reads.
          - Extract fresh `line.ref` values from a same-turn `tools.read` for multi-file patches; never transcribe older `line#hash` refs from memory across turns.
      - id: claude-ptc-discipline
        model: '^claude-'
        mode: ptc
        text: '- Invoke every tool inside `run_code` via `tools.*`; never call `create_file`, `read`, `patch`, or `bash` directly as top-level tools.'
```

## Output Budgeting (PTC `run_code`)

Enabled by default (`outputBudget: true`), `dsh-ptc-kit` applies structure-aware output budgeting strictly to outer PTC `run_code` calls — leaving nested calls inside `run_code` and all standard-mode tools untouched (standard mode continues to rely on DSH's built-in spill policy):

- **Fair water-filling across `inspect(...)` & top-level fields (default 24 KiB)**: Splits multiple `inspect(...)` logs and top-level `util.inspect` / JSON objects & arrays so small fields stay 100% verbatim while oversized fields fill the remaining budget on clean line boundaries.
- **Large collections & mixed media**: Huge arrays/objects keep complete head and tail items with an omission count, and `image` blocks are preserved untouched.
- **Lossless spill recovery**: Full outputs are saved to DSH's `spillStore` (falling back to a local temp directory if unavailable), and every omission marker includes exact 1-based line numbers ready for `read({ path, start, end })`.
- **Tiered sub-call dispatch logs (default 256 B summary / 1024 B general)**: Summarizes persisted `tool/ptc-dispatch` log copies of high-frequency navigation and context-loading sub-calls (`read`, `grep`, `glob`, `outline`, `skill`, `list_agents`, `memory`, `history`) to a single header line (`dispatchLogSummaryMaxBytes`: 256 B), and caps general sub-calls (`bash`, `check`, `job_output`, `mcp__hub__call`, etc.) at `dispatchLogMaxBytes` (1024 B) without creating spill files — keeping `sessions.sqlite` lean while leaving live `run_code` return values, errors, and mutation/state tool logs (`patch`, `create_file`, `move_file`, `delete_file`, `todo_write`, `ask_user_question`) untouched (`dispatchLogMaxBytes: 0` disables).

## Supported Languages & Grammars

`outline` and symbol-scoped `patch` recognize **59 languages and formats** by extension or filename:

- **Systems & GPU**: Rust, C, C++, Go, Zig, Swift, C#, Java, Kotlin, Scala, WGSL, GLSL
- **Web & Scripting**: TypeScript, TSX, JavaScript, Python, Ruby, PHP, Lua, Dart, Bash/Shell, HTML, XML, CSS, SCSS, Vue, Svelte, Astro
- **Functional & Scientific**: Haskell, OCaml/MLI, Elixir, Julia, R
- **Formal Methods**: Lean 4 (`.lean`), Coq/Rocq (`.v`), Isabelle (`.thy`), TLA+ (`.tla`), SMT-LIB 2 (`.smt2`)
- **Build, Schema, Config & Docs**: Make, Just, CMake, Dockerfile, SQL, Protobuf, GraphQL, HCL/Terraform, Nix, YAML, TOML, JSON, JSON5, INI, KDL, RON, Markdown *(built-in scanner)*, Typst, LaTeX, BibTeX

Markdown, Lean 4, Coq/Rocq, and Isabelle use built-in scanners. Other languages use statically linked tree-sitter grammars. Syntax-delta warnings come from tree-sitter; scanners provide navigation and symbol spans, not syntax validation. These tools do not type-check or verify proofs.

## Development

```bash
pnpm run build       # compile native addon, standalone CLI, and TypeScript
pnpm run test:rust   # run Rust engine tests
pnpm run test        # run plugin, native transport, and prompt tests after building
pnpm run check       # lint, typecheck, and format check
```

For architecture, module ownership, and coding-agent orientation, see [AGENTS.md](AGENTS.md).

## License

MIT

Statically linked grammars keep their upstream licenses; see [third-party notices](crates/ptc-kit-grammars/THIRD_PARTY_NOTICES.md).
