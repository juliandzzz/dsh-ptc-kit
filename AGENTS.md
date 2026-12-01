# AGENTS.md

Thin architecture and ownership map for `dsh-ptc-kit` — a mixed Rust + TypeScript DeepSeek Harness (DSH) plugin providing 6 PTC-oriented coding tools (`read`, `glob`, `grep`, `outline`, `patch`, `check`), structure-aware `run_code` output budgeting, and mode/model prompt guidance.

## Commands

```bash
pnpm run build       # Rust release binary (crates/ptc-kit) + TypeScript bundle (lib/)
pnpm run build:rust  # Rust release binary only
pnpm run build:ts    # TypeScript compilation only (tsrs)
pnpm run test:rust   # Cargo integration & unit tests (crates/ptc-kit/tests/*.rs)
pnpm run test        # Vitest plugin, prompt, and output-budget tests (test/*.test.ts)
pnpm run check       # oxlint + tsrs typecheck + oxfmt --check
deslop-please        # Architectural lint across Rust + TypeScript (must exit 0)
./scripts/setup-grammars.sh  # Locate or install Helix tree-sitter grammars
```

## Entrypoints & Architecture

Two layers communicate over JSON-over-stdio subprocess IPC (`src/kit.ts:runKitJson` -> `crates/ptc-kit/src/main.rs`):

- **Rust stateless engine** (`crates/ptc-kit/`):
  - `crates/ptc-kit/src/lib.rs` — crate root, `outline_file`, `outline_source`.
  - `crates/ptc-kit/src/main.rs` — `clap` CLI composition root (`read`, `glob`, `grep`, `outline`, `stage-patch`, `diag`).
  - `crates/ptc-kit/src/lang/mod.rs` + `crates/ptc-kit/src/lang/*.rs` — 55 languages (`Language::ALL`): 2 built-in scanners (`markdown.rs`, `lean.rs`) and 53 Helix tree-sitter grammars loaded dynamically by `crates/ptc-kit/src/runtime.rs` (`GrammarId::ALL`).
- **TypeScript Cordis plugin** (`src/`):
  - `src/index.ts` — Cordis plugin composition root (`Config`, `inject = ["tools", "fs", "shell", "workingDirectory"]`, `apply`).
  - `src/kit.ts` — binary auto-discovery (`resolveKitBinary`), `sessionCwd`, `runKitJson`, and TS mirror of `lineHash` / `splitLines`.
  - `src/sandbox.ts` — `PatchSandboxController` owning conditional escalation parameter schema (`schemaFields`) and approval-gated policy resolution (`resolvePolicy`).
  - `src/{read,glob,grep,outline,patch,check}.ts` — `defineTool` wrappers integrating `ctx.fs`, `ctx.shell`, `fs/observed`, and `ptc-kit`.
  - `src/output-budget.ts` — `tool/after-execute` water-fill budgeting + spill recovery for outer `run_code`, plus `tool/ptc-dispatch` 1 KiB trim for read-only sub-calls.
  - `src/prompt.ts` — config-driven `systemPrompt` injection (`promptGuide` + regex-scoped `modelRules`); zero hardcoded prompt prose in source (recommended YAML lives in `README.md`).
- **Tests**: `crates/ptc-kit/tests/*.rs` (18 Rust integration suites) and `test/tools.test.ts`, `test/output-budget.test.ts`.

## FR–DP Matrix

Both layers are **lower-triangular (DAG)** — no cyclic dependencies across modules (`deslop-please` enforces zero module cycles, tangles, or field leaks). Composition roots (`crates/ptc-kit/src/main.rs`, `src/index.ts`) wire lower DPs and are omitted as columns.

### Rust Engine (`crates/ptc-kit/src/`)

| FR (Requirement) | DP1 `hash.rs` | DP2 `runtime.rs` | DP3 `fs_ops.rs` | DP4 `model.rs` / `format.rs` | DP5 `lang/*` + `lib.rs` | DP6 `search.rs` | DP7 `diag.rs` | DP8 `patch.rs` |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| FR1: Deterministic `line#hash` anchors & line splitting | **X** | | | | | | | |
| FR2: Dynamic Helix tree-sitter grammar loading & caching (53 grammars) | | **X** | | | | | | |
| FR3: Checked UTF-8 file reading & 1-based range slicing | X | | **X** | | | | | |
| FR4: Outline IR flattening (`depth`/`public`), `line#hash` refs & text formatting | X | | | **X** | | | | |
| FR5: 55-language declaration extraction (`outline_file` / `outline_source`) | X | X | | X | **X** | | | |
| FR6: `.gitignore`-aware `glob` & single-pass hashed `grep` (`ignored`, `followLinks`) | X | | X | | | **X** | | |
| FR7: Bounded failure diagnostics & deduped `file:line` extraction (14 tools + `generic`) | | | | | X | | **X** | |
| FR8: Atomic multi-file patch preflight, symbol/hash resolution, drift hints & syntax delta | X | | X | X | X | | | **X** |

> Note on `(FR7, DP5)`: `diag.rs` uses only `lang::Language::from_path` (`diag.rs:1012`) to identify source paths; it never loads tree-sitter grammars.

### TypeScript Cordis Plugin (`src/`)

| FR (Requirement) | DP9 `kit.ts` | DP10 `sandbox.ts` | DP11 `read.ts` / `outline.ts` | DP12 `glob.ts` / `grep.ts` | DP13 `patch.ts` | DP14 `check.ts` | DP15 `output-budget.ts` | DP16 `prompt.ts` | Rust Bridge |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| FR9: Binary discovery, `sessionCwd`, JSON stdio IPC & TS hash mirror | **X** | | | | | | | | CLI entrypoint |
| FR10: Conditional sandbox escalation schema & approval-gated policy | | **X** | | | | | | | — |
| FR11: `read` (`EACCES`/virtual `ctx.fs` fallback) & `outline` (`atLine`) + `fs/observed` | X | | **X** | | | | | | DP3, DP5 |
| FR12: `glob` & `grep` tools forwarding `ignored`, `followLinks`, default caps | X | | | **X** | | | | | DP6 |
| FR13: Atomic `patch` tool (`ctx.fs` I/O, `FsWriteIntent`, sandbox policy, `fs/observed`) | X | X | | | **X** | | | | DP8 |
| FR14: Concurrency-safe `check` tool (`ctx.shell` + Rust `diag` / custom regex) | X | | | | | **X** | | | DP7 |
| FR15: Outer `run_code` water-fill output budgeting, spills & read-only dispatch log trim | | | | | | | **X** | | — |
| FR16: Mode-aware workflow prompt guide & regex-scoped model rules | | | | | | | | **X** | — |

## Invariants & Non-Derivable Constraints

- **Hash parity (`src/kit.ts` <-> `crates/ptc-kit/src/hash.rs`)**: `lineHash` and `splitLines` compute UTF-16 code-unit FNV-1a folded to 3 lowercase hex chars. Both implementations must remain identical because `src/read.ts` falls back to TS hashing on `EACCES` or virtual `ctx.fs` paths while `patch` verifies hashes in Rust.
- **All file writes stay in TypeScript (`ctx.fs`)**: `ptc-kit stage-patch` is strictly a pure preflight/staging pass returning `afterContent`; it must never write to disk. `src/patch.ts` owns `ctx.fs.writeText`, `FsWriteIntent` optimistic version checks, `PatchSandboxController` approval escalation, and `fs/observed` events.
- **Sandbox representation hiding**: Keep `PatchSandboxController` fields private (`src/sandbox.ts`); expose semantic operations (`schemaFields()`, `resolvePolicy()`) rather than leaking `escalationModes` or `policy`.
- **Output-budget boundary (`src/output-budget.ts`)**: `tool/after-execute` budgets only outer `run_code` calls (never nested sub-calls or standard-mode tools); `tool/ptc-dispatch` trims only persisted logs for `read`, `grep`, `glob`, and `outline` without altering live values returned to `run_code`.
- **Binary & grammar lookup**: `resolveKitBinary` (`src/kit.ts`) checks `config.binaryPath` -> `crates/ptc-kit/target/release/ptc-kit` -> `target/debug/ptc-kit` -> `~/.local/bin/ptc-kit` -> `PATH`. `GrammarLoader::discover_grammars_dir` (`crates/ptc-kit/src/runtime.rs`) checks `$PTC_KIT_GRAMMARS` -> `$HELIX_RUNTIME/grammars` -> standard Helix paths -> `~/.config|~/.local/share/helix/runtime/grammars`.
- **Coupling rule**: Preserve lower-triangular layering across both matrices. Any new cross-tool import or upper-triangular back-edge is a coupling defect to resolve before landing.
