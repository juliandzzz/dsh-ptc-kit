import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { Context } from "@deepseek-ai/cordis";
import type { Fiber } from "@deepseek-ai/cordis";
import { brandString } from "@deepseek-ai/dsh-brand";
import EnvironmentRegistry from "@deepseek-ai/dsh-environment";
import { serveConnection } from "@deepseek-ai/dsh-environment/src/daemon.ts";
import type { ToolDefinition, ToolEnvironmentId, ToolRunContext } from "@deepseek-ai/dsh-tools";
import { apply, lineHash } from "../src/index.js";

const buildHost = brandString<ToolEnvironmentId>("build-host");

function findRipgrep(): string | undefined {
  try {
    return execFileSync("which", ["rg"], { encoding: "utf8" }).trim() || undefined;
  } catch (missing) {
    // `which` exits non-zero when rg is not on PATH; the search tests then skip.
    void missing;
    return undefined;
  }
}
const ripgrep = findRipgrep();

const refuse = (): never => {
  throw new Error("local filesystem used for an environment call");
};

describe("calls bound to an execution environment", () => {
  const root = new Context();
  let remote: string;
  let fiber: Fiber;
  const tools = new Map<string, ToolDefinition>();

  beforeAll(async () => {
    fiber = await root.plugin(EnvironmentRegistry, {
      maxFrameBytes: 64 * 1024,
      maxMessageBytes: 1024 * 1024,
      maxPending: 8,
      cancelGraceMs: 2000,
      killGraceMs: 500,
      connectTimeoutMs: 10_000,
    });
    const environments = root.get("environments")!;
    environments.register(
      { handle: environments.handle(buildHost), displayName: "Build host" },
      {
        async open() {
          const toDaemon = new PassThrough();
          const toHost = new PassThrough();
          const ended = serveConnection({
            input: toDaemon,
            output: toHost,
            mechanisms: ["transport"],
            authTimeoutMs: 5000,
            ...(ripgrep === undefined ? {} : { ripgrep }),
          });
          return {
            input: toHost,
            output: toDaemon,
            security: { kind: "authenticated-transport" },
            ended,
            close: () => {
              toDaemon.end();
            },
          };
        },
      },
    );
    const localFs = new Proxy(
      { sandboxMode: undefined },
      { get: (t, k) => (k in t ? t[k as never] : refuse) },
    );
    const mockCtx = {
      fs: localFs,
      shell: { sandboxMode: undefined, resolve: refuse, execute: refuse },
      workingDirectory: { ensure: refuse },
      tools: {
        register(def: ToolDefinition) {
          tools.set(def.name, def);
          return () => tools.delete(def.name);
        },
      },
      get(name: string) {
        return name === "environments" ? environments : undefined;
      },
      emit() {},
      async waterfall(_event: string, _target: unknown, _exec: unknown, fallback: () => unknown) {
        return fallback();
      },
    };
    apply(mockCtx as never, {});
  });

  afterAll(async () => {
    await fiber.dispose();
    rmSync(remote, { recursive: true, force: true });
  });

  beforeEach(() => {
    if (remote !== undefined) rmSync(remote, { recursive: true, force: true });
    remote = mkdtempSync(join(tmpdir(), "dsh-ptc-kit-env-"));
  });

  async function call<T>(name: string, args: unknown): Promise<T> {
    const tool = tools.get(name)!;
    expect(tool.environment).toBe("bound");
    const exec = {
      agent: {},
      callId: "env-call",
      signal: new AbortController().signal,
      environment: { id: buildHost, cwd: remote },
    } as unknown as ToolRunContext;
    return (await tool.execute(args, exec)) as T;
  }

  it("reads, outlines, and patches files in the environment", async () => {
    writeFileSync(join(remote, "a.rs"), "pub fn alpha() {}\npub fn beta() {}\n");
    const read = await call<{ text: string }>("read", { path: "a.rs" });
    expect(read.text).toContain("pub fn alpha() {}");
    await expect(call("outline", { path: "a.rs" })).resolves.toMatchObject({
      supported: true,
      items: [{ name: "alpha" }, { name: "beta" }],
    });
    const line = "pub fn beta() {}";
    await call("patch", {
      files: [
        { path: "a.rs", edits: [{ from: `2#${lineHash(line)}`, lines: ["pub fn gamma() {}"] }] },
      ],
    });
    expect(readFileSync(join(remote, "a.rs"), "utf8")).toBe(
      "pub fn alpha() {}\npub fn gamma() {}\n",
    );
  });

  it("creates, moves, and deletes files in the environment", async () => {
    await call("create_file", { path: "sub/new.txt", content: "hello\n" });
    expect(readFileSync(join(remote, "sub/new.txt"), "utf8")).toBe("hello\n");
    await call("move_file", { from: "sub/new.txt", to: "moved.txt" });
    expect(existsSync(join(remote, "sub/new.txt"))).toBe(false);
    await call("delete_file", { path: "moved.txt" });
    expect(existsSync(join(remote, "moved.txt"))).toBe(false);
  });

  it.skipIf(ripgrep === undefined)("searches the environment with ripgrep", async () => {
    mkdirSync(join(remote, "src/deep"), { recursive: true });
    writeFileSync(join(remote, "src/a.ts"), "const needle = 1;\n");
    writeFileSync(join(remote, "src/deep/b.ts"), "// needle\r\nother\n");
    writeFileSync(join(remote, "top.md"), "needle\n");
    const grep = await call<{
      matches: Array<{ path: string; line: string; ref: string }>;
      truncated: boolean;
    }>("grep", { pattern: "needle", include: "*.ts" });
    expect(grep.matches.map((m) => [m.path, m.line])).toEqual([
      ["src/a.ts", "const needle = 1;"],
      ["src/deep/b.ts", "// needle"],
    ]);
    expect(grep.matches[1]!.ref).toBe(`1#${lineHash("// needle")}`);
    const rooted = await call<{ matches: Array<{ path: string }> }>("grep", {
      pattern: "needle",
      path: "src",
      include: "deep/*.ts",
    });
    expect(rooted.matches.map((m) => m.path)).toEqual(["src/deep/b.ts"]);
    const capped = await call<{ matches: unknown[]; truncated: boolean }>("grep", {
      pattern: "needle",
      maxMatches: 1,
    });
    expect(capped).toMatchObject({ truncated: true });
    expect(capped.matches).toHaveLength(1);

    const glob = await call<{ root: string; paths: string[]; total: number }>("glob", {
      pattern: "deep/*.ts",
      path: "src",
    });
    expect(glob).toMatchObject({ root: "src", paths: ["src/deep/b.ts"], total: 1 });
    const all = await call<{ paths: string[] }>("glob", { pattern: "*.ts" });
    expect([...all.paths].sort()).toEqual(["src/a.ts", "src/deep/b.ts"]);
  });

  it("runs check commands in the environment", async () => {
    await expect(call("check", { command: "test -d ." })).resolves.toMatchObject({ ok: true });
    const failed = await call<{ ok: boolean; exitCode: number; diagnostics: string }>("check", {
      command: "pwd; exit 3",
    });
    expect(failed).toMatchObject({ ok: false, exitCode: 3 });
    expect(failed.diagnostics).toContain(remote.split("/").pop());
    await expect(call("check", { command: "sleep 5", timeoutMs: 200 })).resolves.toMatchObject({
      ok: false,
      timedOut: true,
    });
  });
});
