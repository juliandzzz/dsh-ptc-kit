# dsh-ptc-kit

A fast, Rust-backed **Programmatic Tool Calling (PTC)** toolset for **DeepSeek Harness (DSH)** that replaces DSH's built-in `read`, `glob`, `grep`, `write`, `edit`, and `apply_patch` tools with composable, schema-driven tools (`read`, `glob`, `grep`, `outline`, `patch`, `create_file`, `move_file`, `delete_file`, `check`) — plus structure-aware output budgeting and mode/model-specific prompt guidance.

Designed to be mounted **inside your PTC preset** (alongside `@deepseek-ai/dsh-tool-registry-ptc`), leaving `standard`, `minimal`, and other presets completely untouched.

## Why `dsh-ptc-kit`?

In DeepSeek Harness's PTC (`run_code`) mode, models frequently fall back to stuffing `tools.bash(...)` with multi-command pipelines, `sed`/`awk`, `python -c`, or `cat << 'EOF'` heredocs — and then break on nested TypeScript + shell quoting and escaping bugs. That happens because of **tool-interface friction**, not because models prefer bash: when file discovery, symbol navigation, multi-file editing, and parallel checks lack clean programmatic return values, shelling out becomes the path of least resistance.

- **Eliminate `bash` + heredoc fallback & escaping bugs**: Gives the agent structured TypeScript primitives (`glob`, `grep`, `outline`, `read`, `patch`, `check`) so it filters, transforms, edits, and verifies directly in `run_code` instead of nesting shell scripts inside `tools.bash(...)`.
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
| `outline` | Structural code and document outlines across 59 languages and formats with symbol spans and enclosing-declaration lookup (`atLine`). |
| `patch` | Atomic single- or multi-file edits to existing files by symbol name (`symbol`, `beforeSymbol`, `afterSymbol`), verified `line#hash` range, or scoped find/replace, with bounded hunk diff metadata for DSH UI cards. |
| `create_file` | Create a new UTF-8 file from a string or line array (refuses existing files by default unless `overwrite: true`). |
| `move_file` | Move or rename a regular file via `ctx.fs.moveFile` (refuses symlinks, self-moves, and existing destinations unless `overwrite: true`). |
| `delete_file` | Delete a regular file via `ctx.fs.deleteFile` (refuses directories and symlinks). |
| `check` | Concurrency-safe build, test, lint, and typecheck runner with compact pass/fail output and deduplicated `file:line` diagnostics. |

> Together, `patch`, `create_file`, `move_file`, and `delete_file` cover the full UTF-8 file lifecycle with flat schemas, so built-in `write`, `edit`, and `apply_patch` can all be disabled inside PTC presets.

Supported `check` diagnostic parsers: `cargo`, `tsc`, `python`, `go`, `node`, `lean`, `cc`, `typst`, `latex`, `dotnet`, `jvm`, `cmake`, `terraform`, `ocaml`, `coq`, `isabelle`, `tla`, `smtlib2`, and `generic` (plus custom regex via `pattern`).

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
| `outline` | `boolean` | `true` | Enable the `outline` tool. |
| `patch` | `boolean` | `true` | Enable the `patch` tool. |
| `createFile` | `boolean` | `true` | Enable the `create_file` tool. |
| `moveFile` | `boolean` | `true` | Enable the `move_file` tool. |
| `deleteFile` | `boolean` | `true` | Enable the `delete_file` tool. |
| `check` | `boolean` | `true` | Enable the `check` tool. |
| `defaultMaxGlobResults` | `number` | `2000` | Default maximum paths returned by `glob` (`0` = unlimited). |
| `defaultMaxGrepMatches` | `number` | `500` | Default maximum matches returned by `grep` (`0` = unlimited). |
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

      - **Workflow**: Use `run_code` as a TypeScript orchestration program — not a thin wrapper around shell pipelines or throwaway CLI-glue scripts. Pack every deterministic step up to the next semantic decision into one invocation:
        - Batch independent parallel-safe calls (`tools.glob`, `tools.grep`, `tools.outline`, `tools.read`, `tools.check`) into their own `Promise.all` / `Promise.allSettled` phase ahead of exclusive calls (`tools.patch`, `tools.create_file`, `tools.move_file`, `tools.delete_file`, `tools.bash`), so exclusive barriers never split a concurrent read batch.
        - Keep each `tools.bash` call to one external program (e.g., `git`, `ssh`, `node`, `python3`, `duckdb`), never a multi-command shell blob (`;`, `&&`, shell loops, `awk`/`sed`/`cut`/`head`/`tail`, `cat`/`find`/`grep`). Every `tools.bash` call is exclusive and runs serially: `await` short commands in sequence inside one program to save round trips. Prefer `tools.check` for build/test/typecheck/lint verification (multiple independent `tools.check` calls overlap concurrently under `Promise.all`); to overlap arbitrary slow non-check commands, start `tools.bash({ run_in_background: true })` and collect with `Promise.all(ids.map(id => tools.job_output({ job_id: id, wait: true })))`.
        - Do control flow, parsing, filtering, and aggregation of tool outputs and normal workspace files directly in TypeScript inside `run_code`. For very large files or heavy data analysis (large CSV/Parquet/JSONL/logs), run a dedicated Node, Python, or DuckDB script via `tools.bash` and inspect only its compact summary.
      - **Context boundary**: Reading and filtering inside `run_code` costs zero context tokens; crossing `inspect(...)` does.
        - Discover with `tools.glob` / `tools.grep` (pass backslash regexes via ``String.raw`...` ``). On unfamiliar large files (>150 lines) or docs, call `tools.outline` first, use `atLine` to resolve a grep hit to its innermost declaration, then slice exact spans with `tools.read({ path, start, end })`.
        - Use `f.text` for `JSON.parse`/config parsing, `f.lines` for TS filtering, and inspect `f.formatted` (never full `read`/`outline`/`grep` objects) when surfacing code.
        - On passing `tools.check`, inspect a minimal status (`{ ok: true, durationMs }`); on failure, inspect `check.diagnostics` and read implicated windows via `check.locations` in the same turn.
      - **Edits & file lifecycle**: Modify existing files through `tools.patch` (atomic preflight across all files before writing; never rewrite surrounding lines just to insert):
        - Prefer `symbol` / `beforeSymbol` / `afterSymbol` for whole-function/section rewrites or deletions (`lines: []`), and `from` / `to` / `before` / `after` with fresh `line#hash` refs for exact line edits. Reserve `find`/`replace` for short single-line unique anchors or `{ in, find, replace }` — never paste multi-line source blocks into `find`.
        - When you know the target file but lack a fresh `line#hash`, call `tools.read`, extract `line.ref` from `f.lines`, and call `tools.patch` in the same `run_code` turn. Use `tools.create_file` for new files (refuses existing files unless `overwrite: true`), `tools.move_file` for renaming/moving, and `tools.delete_file` for deleting.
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

      #### 3. Same-turn `read` -> `line.ref` -> multi-file `tools.patch` -> parallel `tools.check`

      ```typescript
      const [a, c] = await Promise.all([
        tools.read({ path: "src/a.ts", start: 1, end: 40 }),
        tools.read({ path: "src/c.ts", start: 1, end: 60 }),
      ]);
      const xLine = a.lines.find(l => l.text.includes("const x = 0;"));
      const importLine = c.lines.find(l => l.text.startsWith("import "));
      const patched = await tools.patch({
        files: [
          { path: "src/a.ts", edits: [{ from: xLine!.ref, lines: ["const x = 1;"] }] },
          { path: "src/b.ts", edits: [{ symbol: "legacyHelper", lines: [] }] },
          { path: "src/c.ts", edits: [{ after: importLine!.ref, lines: ["import { newClient } from "./client.js";"] }] },
        ],
      });
      const [typecheck, tests] = await Promise.all([
        tools.check({ command: "pnpm typecheck" }),
        tools.check({ command: "pnpm test" }),
      ]);
      inspect({ ok: typecheck.ok && tests.ok, affectedPaths: patched.affectedPaths, typecheck, tests });
      ```
    modelGuidance: true
    modelRules:
      - id: deepseek-ptc-discipline
        model: '^deepseek-'
        mode: ptc
        text: |
          - Default to `from`/`to`/`before`/`after` (`line#hash` refs) or `symbol`/`beforeSymbol`/`afterSymbol` in `tools.patch`. Never paste multi-line source blocks into `find`; reserve `find`/`replace` for short single-line unique anchors or `{ in, find, replace }`.
          - Do not emit single-call `run_code` turns for routine `read`/`grep`/`patch`/`bash` steps: batch independent reads/searches in `Promise.all` and combine related multi-file edits into one atomic `tools.patch`.
          - Close the read-edit-prefetch loop inside one `run_code` turn: when you know the target file but lack a fresh `line#hash`, call `tools.read`, extract `line.ref` from `f.lines`, and call `tools.patch` in the same turn; after `tools.patch`, end the same turn by either prefetching the next edit target's fresh `line#hash` (`tools.read`/`tools.outline`) or running `tools.check` — never emit a bare `patch` followed by a separate `read` turn.
          - Run build, test, format-check, and lint commands (`cargo test`/`check`/`clippy`/`fmt --check`, `pytest`, `pnpm`/`npm` scripts, `tsc`, `deslop-please`) via `tools.check` (env prefixes such as `CARGO_TARGET_DIR=... cargo test` work directly) so checks overlap in `Promise.all`; never put multiple `tools.bash` calls in `Promise.all` (they run serially) and never shell out to `ls`/`head`/`tail`/`find`/`&&` pipes.
      - id: gpt-no-redundant-sandbox-escalation
        model: '^gpt-'
        mode: any
        text: '- Never pass `sandbox_permissions` or `justification` when the current file policy is already `danger-full-access` or approvals are disabled. Only request `sandbox_permissions` (with a non-empty one-sentence `justification`) after an explicit sandbox denial in a stricter mode.'
      - id: gpt-ptc-tool-discipline
        model: '^gpt-'
        mode: ptc
        text: |
          - In `tools.grep`, pass `literal: true` for plain-text searches, or escape regex metacharacters (`\(`, `\)`, `\[`) via ``String.raw`...` ``; attach `.catch(() => null)` on speculative paths inside `Promise.all` so one `ENOENT` does not abort the batch.
          - In `tools.patch`, never submit overlapping edits to the same file (merge adjacent edits into one range or a single `symbol` rewrite), and use the exact `qualifiedName` from `tools.outline` (e.g. `Class.method` in TS/Python, `Type::fn` in Rust).
          - Prefer `tools.check` over `tools.bash` for build/test/lint commands (including env-prefixed `cargo`/`pytest` invocations) so independent checks overlap under `Promise.all`.
      - id: gpt-ptc-subagent-restraint
        model: '^gpt-'
        mode: ptc
        role: root
        text: '- In PTC mode, each spawned subagent pays a fresh PTC SDK system-prompt cold start and re-reads files in isolation. For bounded single-repo tasks (<30 files), execute directly in the main session with `Promise.all` and atomic multi-file `tools.patch` — do not spawn subagents, call `create_goal` for single-turn work, or reload skills already loaded.'
      - id: gemini-ptc-discipline
        model: '^gemini-'
        mode: ptc
        text: |
          - Batch independent `tools.grep` / `tools.read` / `tools.outline` queries into one `Promise.all` call instead of one-query-per-turn micro-steps, and never mix `tools.patch` into the same `Promise.all` as `tools.read`.
          - For large multi-file patches, compute fresh `line.ref` values from a same-turn `tools.read` instead of transcribing older hashes from memory across turns.
          - Keep each `inspect(...)` payload concise (outline/slice or batch cleanly under truncation limits) so a single oversized dump does not trigger output shortening and force extra re-inspection turns.
      - id: claude-ptc-discipline
        model: '^claude-'
        mode: ptc
        text: '- Never invoke `create_file`, `read`, `patch`, or `bash` directly as top-level tools — call everything inside `run_code` via `tools.*`, and prefer `tools.check` over raw `tools.bash` for build/test checks.'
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
