# AGENTS.md

`dsh-ptc-kit` is a Cordis plugin for hashed file navigation, symbol patches, bounded diagnostics, and PTC output/prompt policy. See [README.md](README.md) for user setup and configuration.

## Build and verification

- `node scripts/setup-grammars.mjs` provisions the pinned sources; `pnpm run build` builds the addon, CLI, and TypeScript.
- `pnpm run test:rust` runs Rust fixtures; `pnpm run test` exercises the built addon and plugin; `pnpm run check` checks TypeScript.
- Build native changes in a separate worktree when the active DSH host mounts this checkout. `scripts/build.mjs` atomically publishes the addon; the running host must restart to load a different image.

## Ownership

| Area | Entrypoint |
| --- | --- |
| Cordis tool registration and tool policies | `src/index.ts`, `src/{read,glob,grep,outline,patch,check}.ts` |
| Native bridge and cooperative cancellation | `src/kit.ts`, `crates/ptc-kit-napi/src/lib.rs`, `crates/ptc-kit/src/cancel.rs` |
| Static grammars and extraction | `crates/ptc-kit-grammars/grammars.json`, `crates/ptc-kit/src/lang/mod.rs` |
| CLI for independent use and benchmarks | `crates/ptc-kit/src/main.rs` |
| Output budgeting and model guidance | `src/output-budget.ts`, `src/prompt.ts` |

## Contracts

- `src/kit.ts` and `crates/ptc-kit/src/hash.rs` use the same UTF-16 FNV-1a line hash. Single-file tools use `ctx.fs` for virtual paths; native search requires host-visible paths and an explicit working directory. Never change the process cwd.
- `patch` reads and writes through `ctx.fs`; Rust preflight only sees the supplied source. Keep optimistic version checks, sandbox approvals, and `fs/observed` in TypeScript. `check` executes through `ctx.shell`, not the native addon.
- The addon computes off the Node event loop. Changes to filesystem loops and tree-sitter parsing must preserve cooperative aborts; running OS I/O is not forcibly interrupted.
- `src/output-budget.ts` budgets only outer `run_code` results and trims persisted read-only logs separately from live sub-call results. Prompt guidance is config-driven; examples live in `README.md`.
