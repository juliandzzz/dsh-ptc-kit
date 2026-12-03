import { execFile } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { isAbsolute, join, resolve } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FsTargetKey, FsVersion } from "@deepseek-ai/dsh-fs";
import type { FsInfo, FsObservation, FsTarget, FsWriteIntent } from "@deepseek-ai/dsh-fs";
import type { ShellExecRequest, ShellExecSpec, ShellRunResult } from "@deepseek-ai/dsh-shell";
import type { ToolDefinition, ToolRunContext } from "@deepseek-ai/dsh-tools";
import { Config, apply, applyPromptGuidance, lineHash } from "../src/index.js";
import type { AssembleContext, PromptPresentation } from "@deepseek-ai/dsh-system-prompt";

interface Harness {
  dir: string;
  tools: Map<string, ToolDefinition>;
  observed: Array<{ path: string; observation: FsObservation }>;
  call: <T = unknown>(name: string, args: unknown) => Promise<T>;
}

function createHarness(hostBacked = true): Harness {
  const dir = mkdtempSync(join(tmpdir(), "dsh-ptc-kit-test-"));
  const tools = new Map<string, ToolDefinition>();
  const observed: Array<{ path: string; observation: FsObservation }> = [];
  const versions = new Map<string, number>();
  const nextVer = (abs: string): FsVersion => {
    const v = (versions.get(abs) ?? 0) + 1;
    versions.set(abs, v);
    return FsVersion(`v${v}`);
  };

  const fsService = {
    sandboxMode: undefined,
    async resolve(p: string, opts?: { cwd?: string }): Promise<FsTarget> {
      const base = opts?.cwd ?? dir;
      const abs = isAbsolute(p) ? p : resolve(base, p);
      return { targetKey: FsTargetKey(abs), displayPath: p };
    },
    processPath(target: FsTarget): string {
      return String(target.targetKey);
    },
    processPathFromHostPath(path: string): string | undefined {
      return hostBacked && isAbsolute(path) ? resolve(path) : undefined;
    },
    async stat(target: FsTarget): Promise<FsInfo | undefined> {
      const abs = String(target.targetKey);
      try {
        const st = statSync(abs);
        const ver = FsVersion(`v${versions.get(abs) ?? 1}`);
        return {
          version: ver,
          type: st.isFile() ? "file" : st.isDirectory() ? "directory" : "other",
          size: st.size,
        };
      } catch {
        return undefined;
      }
    },
    async readText(target: FsTarget): Promise<string> {
      return readFileSync(String(target.targetKey), "utf8");
    },
    async writeText(target: FsTarget, content: string, _expected?: FsWriteIntent) {
      const abs = String(target.targetKey);
      let before: string | null = null;
      try {
        before = readFileSync(abs, "utf8");
      } catch {}
      writeFileSync(abs, content, "utf8");
      return { version: nextVer(abs), before, after: content };
    },
  };

  const shellService = {
    sandboxMode: undefined,
    resolve(req: ShellExecRequest): ShellExecSpec {
      return {
        command: req.command,
        workdir: req.workdir ?? dir,
        timeoutMs: req.timeoutMs ?? 30_000,
        onExpiry: req.onExpiry ?? "kill",
        stdoutMaxBytes: req.stdoutMaxBytes ?? 1024 * 1024,
        signal: req.signal,
        sandboxPolicy: req.sandboxPolicy,
      };
    },
    async execute(spec: ShellExecSpec) {
      const result = (): Promise<ShellRunResult> =>
        new Promise((resolveRun) => {
          execFile(
            "bash",
            ["-c", spec.command],
            { cwd: spec.workdir, timeout: spec.timeoutMs },
            (err, stdout, stderr) => {
              const exitCode = err ? (typeof err.code === "number" ? err.code : 1) : 0;
              resolveRun({
                exitCode,
                signal: null,
                timedOut: Boolean(err && err.killed),
                aborted: false,
                timeoutMs: spec.timeoutMs,
                stdout: { text: stdout, truncated: false },
                stderr: { text: stderr, truncated: false },
              });
            },
          );
        });
      return { result };
    },
  };

  const workingDirectory = {
    async ensure(): Promise<string> {
      return dir;
    },
  };

  const mockCtx = {
    fs: fsService,
    shell: shellService,
    workingDirectory,
    tools: {
      register(def: ToolDefinition) {
        tools.set(def.name, def);
        return () => {
          tools.delete(def.name);
        };
      },
    },
    get(name: string) {
      if (name === "workingDirectory") return workingDirectory;
      return undefined;
    },
    emit(event: string, target: FsTarget, observation: FsObservation) {
      if (event === "fs/observed") {
        observed.push({ path: target.displayPath, observation });
      }
    },
    async waterfall(_event: string, _target: FsTarget, _exec: unknown, fallback: () => undefined) {
      return fallback();
    },
  };

  apply(mockCtx as never, {});

  const call = async <T = unknown>(name: string, args: unknown): Promise<T> => {
    const tool = tools.get(name);
    if (!tool) throw new Error(`missing tool ${name}`);
    const exec = {
      agent: {},
      callId: "test-call",
      signal: new AbortController().signal,
    } as unknown as ToolRunContext;
    return (await tool.execute(args, exec)) as T;
  };

  return { dir, tools, observed, call };
}

describe("dsh-ptc-kit plugin", () => {
  let h: Harness;

  beforeEach(() => {
    h = createHarness();
  });

  afterEach(() => {
    rmSync(h.dir, { recursive: true, force: true });
  });

  it("uses the filesystem service for virtual single-file reads and outlines", async () => {
    const virtual = createHarness(false);
    try {
      writeFileSync(join(virtual.dir, "sample.rs"), "pub fn sample() {}\n");
      await expect(virtual.call("read", { path: "sample.rs" })).resolves.toMatchObject({
        text: "pub fn sample() {}",
      });
      await expect(virtual.call("outline", { path: "sample.rs" })).resolves.toMatchObject({
        supported: true,
        items: [{ name: "sample" }],
      });
      await expect(virtual.call("grep", { pattern: "sample" })).rejects.toThrow(
        "native search requires a host-backed filesystem",
      );
    } finally {
      rmSync(virtual.dir, { recursive: true, force: true });
    }
  });

  it("registers all 6 tools with expected concurrency safety flags", () => {
    expect([...h.tools.keys()].sort()).toEqual([
      "check",
      "glob",
      "grep",
      "outline",
      "patch",
      "read",
    ]);
    const sampleArgs: Record<string, unknown> = {
      read: { path: "a.ts" },
      glob: { pattern: "*.ts" },
      grep: { pattern: "foo" },
      outline: { path: "a.ts" },
      check: { command: "true" },
    };
    for (const [name, sample] of Object.entries(sampleArgs)) {
      expect(h.tools.get(name)?.isConcurrencySafe?.(sample)).toBe(true);
    }
    expect(
      h.tools
        .get("patch")
        ?.isConcurrencySafe?.({ files: [{ path: "a.ts", edits: [{ find: "a", replace: "b" }] }] }),
    ).toBe(false);
  });

  it("read returns hashed lines, pure empty slice past EOF, and records fs/observed", async () => {
    writeFileSync(join(h.dir, "demo.ts"), "const a = 1\nconst b = 2\nconst c = 3\n", "utf8");

    const full = await h.call<{
      totalLines: number;
      lines: Array<{ number: number; text: string; ref: string }>;
      formatted: string;
    }>("read", {
      path: "demo.ts",
    });
    expect(full.totalLines).toBe(3);
    expect(full.lines[1]?.ref).toBe(`2#${lineHash("const b = 2")}`);
    expect(h.observed.some((o) => o.path === "demo.ts" && o.observation.kind === "present")).toBe(
      true,
    );

    // Pure slice semantics: start > totalLines returns empty lines[] with real totalLines
    const pastEof = await h.call<{ totalLines: number; lines: unknown[]; formatted: string }>(
      "read",
      {
        path: "demo.ts",
        start: 50,
        end: 100,
      },
    );
    expect(pastEof.totalLines).toBe(3);
    expect(pastEof.lines).toEqual([]);
    expect(pastEof.formatted).toBe("");

    const around = await h.call<{ lines: Array<{ number: number }> }>("read", {
      path: "demo.ts",
      around: 2,
      ctx: 0,
    });
    expect(around.lines.map((l) => l.number)).toEqual([2]);
  });

  it("glob matches relative to path and respects .gitignore by default", async () => {
    mkdirSync(join(h.dir, ".git"), { recursive: true });
    writeFileSync(join(h.dir, ".git/HEAD"), "ref: refs/heads/main\n");
    writeFileSync(join(h.dir, ".gitignore"), "target/\n");
    mkdirSync(join(h.dir, "notes/01/core"), { recursive: true });
    mkdirSync(join(h.dir, "notes/01/ext"), { recursive: true });
    mkdirSync(join(h.dir, "target"), { recursive: true });
    writeFileSync(join(h.dir, "notes/01/core/ch1.typ"), "= Ch1\n");
    writeFileSync(join(h.dir, "notes/01/ext/ch2.typ"), "= Ch2\n");
    writeFileSync(join(h.dir, "target/out.typ"), "ignored\n");

    const rel = await h.call<{ paths: string[]; total: number; truncated: boolean }>("glob", {
      path: "notes/01",
      pattern: "core/*.typ",
    });
    expect(rel.total).toBe(1);
    expect(rel.paths[0]).toBe("notes/01/core/ch1.typ");

    const allDefault = await h.call<{ paths: string[]; total: number }>("glob", {
      pattern: "*.typ",
    });
    expect(allDefault.total).toBe(2);

    const withIgnored = await h.call<{ paths: string[]; total: number }>("glob", {
      pattern: "*.typ",
      ignored: true,
    });
    expect(withIgnored.total).toBe(3);
    expect(withIgnored.paths.some((p) => p.includes(".git"))).toBe(false);
  });

  it("grep hashes in one pass, supports literal mode, ignoreCase, and path-relative include", async () => {
    mkdirSync(join(h.dir, "src/sub"), { recursive: true });
    writeFileSync(join(h.dir, "src/sub/a.ts"), "const x = @[book_ref(1)]\n");
    writeFileSync(join(h.dir, "src/b.ts"), "const y = @[book_ref(2)]\n");

    const res = await h.call<{
      matches: Array<{ path: string; lineNumber: number; ref: string }>;
      truncated: boolean;
    }>("grep", {
      pattern: "@[book_ref(",
      path: "src",
      include: "sub/*.ts",
      literal: true,
    });
    expect(res.truncated).toBe(false);
    expect(res.matches).toHaveLength(1);
    expect(res.matches[0]?.path).toBe("src/sub/a.ts");
    expect(res.matches[0]?.ref).toBe(`1#${lineHash("const x = @[book_ref(1)]")}`);
  });

  it("outline extracts declarations and resolves enclosing symbol via atLine", async () => {
    writeFileSync(
      join(h.dir, "mod.ts"),
      [
        "export function alpha() {",
        "  const x = 1",
        "  return x",
        "}",
        "",
        "export function beta() {",
        "  return 2",
        "}",
        "",
      ].join("\n"),
    );

    const out = await h.call<{
      supported: boolean;
      enclosing?: { name: string } | null;
      items: Array<{ name: string }>;
    }>("outline", {
      path: "mod.ts",
      atLine: 2,
    });
    expect(out.supported).toBe(true);
    expect(out.items.map((i) => i.name)).toEqual(["alpha", "beta"]);
    expect(out.enclosing?.name).toBe("alpha");
  });

  it("patch applies symbol/hash edits atomically via ctx.fs and rolls back all files on preflight failure", async () => {
    writeFileSync(join(h.dir, "a.ts"), "export function foo() {\r\n  return 1\r\n}\r\n");
    writeFileSync(join(h.dir, "b.ts"), "export const n = 10\n");

    // Atomic failure: bad ref in b.ts leaves a.ts untouched
    await expect(
      h.call("patch", {
        files: [
          {
            path: "a.ts",
            edits: [{ symbol: "foo", lines: ["export function foo() {", "  return 2", "}"] }],
          },
          { path: "b.ts", edits: [{ from: "1#000", lines: ["export const n = 20"] }] },
        ],
      }),
    ).rejects.toThrow(/Hash mismatch|hash/i);
    expect(readFileSync(join(h.dir, "a.ts"), "utf8")).toContain("return 1");

    // Valid atomic multi-file patch preserves CRLF in a.ts and LF in b.ts
    const res = await h.call<{ ok: boolean; skipped: boolean; affectedPaths: string[] }>("patch", {
      files: [
        {
          path: "a.ts",
          edits: [{ symbol: "foo", lines: ["export function foo() {", "  return 42", "}"] }],
        },
        { path: "b.ts", edits: [{ find: "10", replace: "20" }] },
      ],
    });
    expect(res.ok).toBe(true);
    expect(res.skipped).toBe(false);
    expect(res.affectedPaths).toHaveLength(2);
    expect(readFileSync(join(h.dir, "a.ts"), "utf8")).toBe(
      "export function foo() {\r\n  return 42\r\n}\r\n",
    );
    expect(readFileSync(join(h.dir, "b.ts"), "utf8")).toBe("export const n = 20\n");
  });

  it("check runs commands concurrently and extracts diagnostics on failure", async () => {
    const [pass1, pass2, fail] = await Promise.all([
      h.call<{ ok: boolean; exitCode: number }>("check", { command: "true" }),
      h.call<{ ok: boolean; exitCode: number }>("check", { command: "echo ok" }),
      h.call<{
        ok: boolean;
        exitCode: number;
        diagnostics: string;
        locations: Array<{ path: string; line: number }>;
      }>("check", {
        command: 'echo "src/app.ts(12,3): error TS2322: bad type" >&2; exit 2',
        tool: "tsc",
      }),
    ]);
    expect(pass1.ok).toBe(true);
    expect(pass2.ok).toBe(true);
    expect(fail.ok).toBe(false);
    expect(fail.exitCode).toBe(2);
    expect(fail.diagnostics).toContain("TS2322");
    expect(fail.locations[0]).toEqual({ path: "src/app.ts", line: 12, col: 3 });
    for (const [k, v] of Object.entries(fail)) {
      expect(v, `check field ${k} must be lossless JSON (no undefined)`).not.toBeUndefined();
    }
  });

  it("routes explicit Coq diagnostics and byte limits through the addon", async () => {
    const result = await h.call<{ diagnostics: string; locations: unknown[] }>("check", {
      command:
        "printf '%s\\n' 'File \"proof.v\", line 12, characters 3-7:' 'Error: expected a proof term' >&2; exit 1",
      tool: "coq",
      maxChars: 42,
    });
    expect(result.locations).toMatchObject([{ path: "proof.v", line: 12 }]);
    expect(result.diagnostics.length).toBeLessThanOrEqual(42);
  });
});

describe("prompt guidance and model rules", () => {
  function makePromptHarness(config = Config({})) {
    type Listener = (
      assembly: PromptPresentation,
      ctx: AssembleContext,
      next: () => Promise<PromptPresentation>,
    ) => Promise<PromptPresentation>;
    const listeners: Listener[] = [];
    const mockCtx = {
      systemPrompt: {
        getSectionOrder: () => 5000,
      },
      on(event: string, fn: Listener) {
        if (event === "system-prompt/assemble") listeners.push(fn);
      },
    };
    applyPromptGuidance(mockCtx as never, config);
    return async (assembly: PromptPresentation, assembleCtx: Record<string, unknown>) => {
      let result = assembly;
      for (const fn of listeners) {
        result = await fn(result, assembleCtx as AssembleContext, async () => result);
      }
      return result;
    };
  }

  it("Config defaults to zero prompt prose and accepts string or mode-keyed promptGuide", () => {
    const defaults = Config({});
    expect(defaults.promptGuide).toBeUndefined();
    expect(defaults.modelGuidance).toBe(true);
    expect(defaults.modelRules).toEqual([]);
    const custom = Config({
      promptGuide: "## Custom Guide",
      modelRules: [{ model: "^deepseek-", text: "- Batch calls" }],
    });
    expect(custom.promptGuide).toBe("## Custom Guide");
    expect(custom.modelRules).toHaveLength(1);
    const keyed = Config({
      promptGuide: { ptc: "## PTC Guide", standard: "## Standard Guide" },
    });
    expect(keyed.promptGuide).toEqual({ ptc: "## PTC Guide", standard: "## Standard Guide" });
  });

  it("injects configured promptGuide and matching model rules in ptc mode", async () => {
    const run = makePromptHarness(
      Config({
        promptGuide: "## Tool Calls\n- Compose run_code.",
        modelRules: [
          {
            id: "gpt-ptc",
            model: "^gpt-",
            mode: "ptc",
            text: "- Use literal: true for plain text.",
          },
          {
            id: "gpt-root",
            model: "^gpt-",
            mode: "ptc",
            role: "root",
            text: "- Avoid spawning subagents for small tasks.",
          },
          {
            id: "disabled-rule",
            model: "^gpt-",
            mode: "ptc",
            enabled: false,
            text: "- Should not appear.",
          },
        ],
      }),
    );
    const out = await run(
      {
        sections: [{ name: "tools:ptc-only", order: 800, text: "ptc enabled" }],
        contexts: [],
        variables: {},
      },
      {
        modelSelection: { provider: "openai", model: "gpt-5" },
        session: { header: { delegationDepth: 0 } },
      },
    );
    const guide = out.sections.find((s) => s.name === "ptc-kit:workflow-guide");
    const model = out.sections.find((s) => s.name === "ptc-kit:model-guidance");
    expect(guide?.order).toBe(5100);
    expect(guide?.text).toBe("## Tool Calls\n- Compose run_code.");
    expect(guide?.interpolate).toBe(false);
    expect(model?.order).toBe(5200);
    expect(model?.text).toContain("## Model-Specific Guidance");
    expect(model?.text).toContain("literal: true");
    expect(model?.text).toContain("subagents");
    expect(model?.text).not.toContain("Should not appear");
  });

  it("selects mode-keyed promptGuide and skips root-only rules for subagents", async () => {
    const run = makePromptHarness(
      Config({
        promptGuide: { ptc: "## PTC Guide", standard: "## Standard Guide" },
        modelRules: [
          { id: "gpt-ptc", model: "^gpt-", mode: "ptc", text: "- Keep batches tight." },
          { id: "gpt-root", model: "^gpt-", mode: "ptc", role: "root", text: "- Root-only rule." },
          {
            id: "ds-std",
            model: "^deepseek-",
            mode: "standard",
            text: "- Standard deepseek rule.",
          },
          { id: "ds-ptc", model: "^deepseek-", mode: "ptc", text: "- PTC deepseek rule." },
        ],
      }),
    );
    const subPtc = await run(
      {
        sections: [{ name: "tools:ptc-only", order: 800, text: "ptc enabled" }],
        contexts: [],
        variables: {},
      },
      {
        modelSelection: { provider: "openai", model: "gpt-5" },
        session: { header: { delegationDepth: 1, origin: "subagent" } },
      },
    );
    expect(subPtc.sections.find((s) => s.name === "ptc-kit:workflow-guide")?.text).toBe(
      "## PTC Guide",
    );
    const subModel = subPtc.sections.find((s) => s.name === "ptc-kit:model-guidance");
    expect(subModel?.text).toContain("Keep batches tight");
    expect(subModel?.text).not.toContain("Root-only rule");

    const stdOut = await run(
      { sections: [], contexts: [], variables: {} },
      { modelSelection: { provider: "deepseek", model: "deepseek-chat" } },
    );
    expect(stdOut.sections.find((s) => s.name === "ptc-kit:workflow-guide")?.text).toBe(
      "## Standard Guide",
    );
    const model = stdOut.sections.find((s) => s.name === "ptc-kit:model-guidance");
    expect(model?.text).toContain("Standard deepseek rule");
    expect(model?.text).not.toContain("PTC deepseek rule");
  });

  it("emits zero prompt sections by default and respects modelGuidance: false", async () => {
    const run = makePromptHarness();
    const out = await run(
      { sections: [], contexts: [], variables: {} },
      { modelSelection: { provider: "openai", model: "gpt-5" } },
    );
    expect(out.sections).toEqual([]);

    const disabled = makePromptHarness(
      Config({
        modelGuidance: false,
        modelRules: [{ model: "^gpt-", text: "- Suppressed" }],
      }),
    );
    const none = await disabled(
      { sections: [], contexts: [], variables: {} },
      { modelSelection: { provider: "openai", model: "gpt-5" } },
    );
    expect(none.sections).toEqual([]);
  });
});
