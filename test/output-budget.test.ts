import { readFileSync } from "node:fs";
import { inspect as nodeInspect } from "node:util";
import { describe, expect, it } from "vitest";
import type { Context } from "@deepseek-ai/cordis";
import type { ContentBlock } from "@deepseek-ai/dsh-llm";
import type { PostToolDecision, ToolExecution, ToolExecutionResult } from "@deepseek-ai/dsh-tools";
import {
  Config,
  DEFAULT_DISPATCH_LOG_MAX_BYTES,
  DEFAULT_DISPATCH_LOG_SUMMARY_MAX_BYTES,
  DEFAULT_PTC_MAX_BYTES,
  applyOutputBudget,
  resolveOutputBudgetConfig,
} from "../src/index.js";
import {
  allocateBudgets,
  compressStructured,
  sliceLinesToBudget,
  splitStructuredTopLevel,
} from "../src/output-budget.js";

type PostExecuteHook = (
  exec: ToolExecution,
  result: Readonly<ToolExecutionResult>,
  next: () => Promise<PostToolDecision>,
) => Promise<PostToolDecision>;

type DispatchLogHook = (
  dispatch: { name: string; isError: boolean; content: ContentBlock[] },
  next: () => Promise<ContentBlock[]>,
) => Promise<ContentBlock[]>;

function makeBudgetHarness(options?: {
  config?: Parameters<typeof resolveOutputBudgetConfig>[0];
  spillStore?: {
    saveText: (req: {
      owner: { sessionId: string };
      source: { kind: "tool"; toolName: string; callId: string; label: string };
      suggestedName: string;
      content: string;
    }) => Promise<{ locator: string; bytes: number }>;
  };
}) {
  let postHook: PostExecuteHook | undefined;
  let dispatchHook: DispatchLogHook | undefined;
  const ctx = {
    on(event: string, listener: unknown) {
      if (event === "tools/post-execute") postHook = listener as PostExecuteHook;
      if (event === "tools/ptc-dispatch-log") dispatchHook = listener as DispatchLogHook;
    },
    get(name: string) {
      if (name === "spillStore") return options?.spillStore;
      return undefined;
    },
  } as unknown as Context;

  applyOutputBudget(ctx, resolveOutputBudgetConfig(options?.config));

  async function run(
    exec: Partial<ToolExecution> & { name: string },
    result: Partial<ToolExecutionResult> & { content: ContentBlock[] },
    decision: PostToolDecision = { kind: "accept" },
  ): Promise<PostToolDecision> {
    if (!postHook) return decision;
    const fullExec = {
      callId: "call-1",
      arguments: {},
      signal: new AbortController().signal,
      agent: { session: { header: { id: "sess-1" } } },
      ...exec,
    } as unknown as ToolExecution;
    const fullResult = {
      isError: false,
      value: undefined,
      ...result,
    } as unknown as ToolExecutionResult;
    return postHook(fullExec, fullResult, async () => decision);
  }

  async function runDispatchLog(
    name: string,
    content: ContentBlock[],
    isError = false,
  ): Promise<ContentBlock[]> {
    if (!dispatchHook) return content;
    return dispatchHook({ name, isError, content }, async () => content);
  }

  return { run, runDispatchLog };
}

describe("output-budget primitives", () => {
  it("allocates budgets fairly via water-filling", () => {
    expect(allocateBudgets([200, 500, 300, 80_000], 24_576)).toEqual([200, 500, 300, 23_576]);
    expect(allocateBudgets([100, 40_000, 60_000], 20_100)).toEqual([100, 10_000, 10_000]);
    expect(allocateBudgets([100, 200, 300], 10_000)).toEqual([100, 200, 300]);
  });

  it("preserves small fields verbatim in util.inspect objects and uses remaining budget on huge fields", () => {
    const bigLines = Array.from({ length: 400 }, (_, i) => `line-${i + 1}: ${"x".repeat(80)}`).join(
      "\n",
    );
    const rendered = nodeInspect(
      {
        extractCount: 46,
        git: { branch: "main", dirty: false },
        hugeDump: bigLines,
        done: true,
      },
      { depth: 4, maxArrayLength: null, maxStringLength: null, breakLength: 80 },
    );
    const budget = 4096;
    const out = compressStructured(rendered, budget, 1, "/tmp/spill.txt");

    expect(Buffer.byteLength(out, "utf8")).toBeLessThanOrEqual(budget);
    expect(Buffer.byteLength(out, "utf8")).toBeGreaterThan(2500);
    expect(out).toContain("extractCount: 46");
    expect(out).toContain("branch: 'main'");
    expect(out).toContain("done: true");
    expect(out).toContain("[ptc-kit: omitted lines");
    expect(out).toContain('read({ path: "/tmp/spill.txt"');
  });

  it("preserves nested small sibling fields inside a large object property", () => {
    const rendered = nodeInspect(
      {
        status: "ok",
        details: {
          first: "keep-me",
          payload: Array.from({ length: 250 }, (_, i) => `row-${i}: ${"y".repeat(60)}`).join("\n"),
          last: "keep-me-too",
        },
      },
      { depth: 5, maxArrayLength: null, maxStringLength: null },
    );
    const budget = 3072;
    const out = compressStructured(rendered, budget, 1, "/tmp/nested.txt");

    expect(Buffer.byteLength(out, "utf8")).toBeLessThanOrEqual(budget);
    expect(out).toContain("status: 'ok'");
    expect(out).toContain("first: 'keep-me'");
    expect(out).toContain("last: 'keep-me-too'");
    expect(out).toContain("[ptc-kit: omitted lines");
  });

  it("compresses huge arrays by keeping complete head and tail entries with exact omission counts", () => {
    const items = Array.from(
      { length: 500 },
      (_, i) => `item-${String(i).padStart(4, "0")}-${"a".repeat(40)}`,
    );
    const rendered = nodeInspect(items, { maxArrayLength: null, maxStringLength: null });
    const budget = 4096;
    const out = compressStructured(rendered, budget, 1, "/tmp/array.txt");

    expect(Buffer.byteLength(out, "utf8")).toBeLessThanOrEqual(budget);
    expect(Buffer.byteLength(out, "utf8")).toBeGreaterThan(2500);
    expect(out).toContain("item-0000");
    expect(out).toContain("item-0499");
    expect(out).toMatch(/\d+ entries omitted/);
  });

  it("handles both compact and pretty JSON payloads cleanly", () => {
    const obj = { ok: true, count: 3, huge: "alpha-".repeat(2000), tail: "end" };
    const compact = JSON.stringify(obj);
    const outCompact = compressStructured(compact, 2048, 1, "/tmp/compact.json");
    expect(Buffer.byteLength(outCompact, "utf8")).toBeLessThanOrEqual(2048);
    expect(outCompact).toContain('"ok":true');
    expect(outCompact).toContain('"tail":"end"');

    const pretty = JSON.stringify(obj, null, 2);
    const outPretty = compressStructured(pretty, 2048, 1, "/tmp/pretty.json");
    expect(Buffer.byteLength(outPretty, "utf8")).toBeLessThanOrEqual(2048);
    expect(outPretty).toContain('"ok": true');
    expect(outPretty).toContain('"tail": "end"');
  });

  it("slices single-line multi-byte UTF-8 text without corrupting characters", () => {
    const hugeUtf8 = "你好世界🚀".repeat(1000);
    const out = sliceLinesToBudget(hugeUtf8, 1024, 1, "/tmp/utf8.txt");
    expect(Buffer.byteLength(out, "utf8")).toBeLessThanOrEqual(1024);
    expect(out).not.toContain("\uFFFD");
    expect(out).toContain("[ptc-kit:");
  });

  it("ignores commas inside strings when splitting top-level entries", () => {
    const sample = "{\n  a: 'hello, world, {not: nested}',\n  b: 42\n}";
    const split = splitStructuredTopLevel(sample, 1);
    expect(split?.entries).toHaveLength(2);
    expect(split?.entries[0]?.startLine).toBe(2);
    expect(split?.entries[1]?.startLine).toBe(3);
  });
});

describe("output-budget tools/post-execute hook", () => {
  it("water-fills across multiple inspect() logs and emits accurate spill line numbers", async () => {
    const h = makeBudgetHarness({ config: { maxBytes: 4096 } });
    const log1 = "summary: all 3 checks passed\n";
    const log2 = `${Array.from({ length: 300 }, (_, i) => `log2-line-${i + 1}: ${"z".repeat(50)}`).join("\n")}\n`;
    const log3 = "footer: done\n";
    const joined = log1 + log2 + log3;

    const decision = await h.run(
      { name: "run_code" },
      { value: { logs: [log1, log2, log3] }, content: [{ type: "text", text: joined }] },
    );

    expect(decision.kind).toBe("accept");
    if (decision.kind !== "accept") throw new Error("expected accept");
    const text = decision.content?.[0]?.type === "text" ? decision.content[0].text : "";
    expect(Buffer.byteLength(text, "utf8")).toBeLessThanOrEqual(4096);
    expect(text).toContain("summary: all 3 checks passed");
    expect(text).toContain("footer: done");

    const match =
      /omitted lines (\d+)\.\.(\d+)[^;]+; read\(\{ path: "([^"]+)", start: (\d+), end: (\d+) \}\)/.exec(
        text,
      );
    expect(match).not.toBeNull();
    if (match === null) throw new Error("expected omission marker");
    const firstOmitted = Number(match[1]);
    const spillPath = match[3] ?? "";
    const spillLines = readFileSync(spillPath, "utf8").split("\n");
    // Line 1 is log1, so log2-line-k sits at 1-based line (k + 1) in the spill file.
    expect(spillLines[firstOmitted - 1]).toContain(`log2-line-${firstOmitted - 1}:`);
  });

  it("preserves image blocks when budgeting mixed text+image run_code output", async () => {
    const h = makeBudgetHarness({ config: { maxBytes: 2048 } });
    const bigText = Array.from({ length: 200 }, (_, i) => `line-${i}: ${"q".repeat(50)}`).join(
      "\n",
    );
    const imgBlock = {
      type: "image",
      attachment: { attachmentId: "att-1", mediaType: "image/png", width: 100, height: 100 },
    } as unknown as ContentBlock;

    const decision = await h.run(
      { name: "run_code" },
      { content: [{ type: "text", text: bigText }, imgBlock, { type: "text", text: "caption" }] },
    );

    expect(decision.kind).toBe("accept");
    if (decision.kind !== "accept") throw new Error("expected accept");
    expect(decision.content).toHaveLength(3);
    expect(decision.content?.[1]).toBe(imgBlock);
    expect(decision.content?.[2]).toEqual({ type: "text", text: "caption" });
    const firstText = decision.content?.[0]?.type === "text" ? decision.content[0].text : "";
    expect(Buffer.byteLength(firstText, "utf8")).toBeLessThanOrEqual(2048);
  });

  it("leaves standard-mode tools, nested calls, errors, and value-replacing decisions untouched", async () => {
    const h = makeBudgetHarness({ config: { maxBytes: 512 } });
    const huge = "x".repeat(20_000);

    for (const toolName of ["read", "bash", "pwsh", "grep", "glob", "job_output"]) {
      const std = await h.run({ name: toolName }, { content: [{ type: "text", text: huge }] });
      expect(std).toEqual({ kind: "accept" });
    }

    const nested = await h.run(
      {
        name: "run_code",
        parent: {
          token: Symbol("outer") as NonNullable<ToolExecution["parent"]>["token"],
          environment: undefined,
        },
      },
      { content: [{ type: "text", text: huge }] },
    );
    expect(nested).toEqual({ kind: "accept" });

    const errored = await h.run(
      { name: "run_code" },
      { isError: true, content: [{ type: "text", text: huge }] },
    );
    expect(errored).toEqual({ kind: "accept" });

    const valueReplaced = await h.run(
      { name: "run_code" },
      { content: [{ type: "text", text: huge }] },
      { kind: "accept", value: { ok: true } },
    );
    expect(valueReplaced).toEqual({ kind: "accept", value: { ok: true } });
  });

  it("prefers ctx.spillStore when available and passes session ownership", async () => {
    const saved: Array<{ sessionId: string; toolName: string; contentLen: number }> = [];
    const h = makeBudgetHarness({
      config: { maxBytes: 1024 },
      spillStore: {
        async saveText(req) {
          saved.push({
            sessionId: req.owner.sessionId,
            toolName: req.source.toolName,
            contentLen: req.content.length,
          });
          return {
            locator: "/spill/store/run_code-1.txt",
            bytes: Buffer.byteLength(req.content, "utf8"),
          };
        },
      },
    });

    const output = Array.from({ length: 120 }, (_, i) => `stdout-${i + 1}: ${"k".repeat(40)}`).join(
      "\n",
    );
    const decision = await h.run(
      { name: "run_code" },
      { content: [{ type: "text", text: output }] },
    );

    expect(saved).toEqual([
      { sessionId: "sess-1", toolName: "run_code", contentLen: output.length },
    ]);
    if (decision.kind !== "accept") throw new Error("expected accept");
    const text = decision.content?.[0]?.type === "text" ? decision.content[0].text : "";
    expect(Buffer.byteLength(text, "utf8")).toBeLessThanOrEqual(1024);
    expect(text).toContain("/spill/store/run_code-1.txt");
  });

  it("respects outputBudget: false and validates schema options", async () => {
    const h = makeBudgetHarness({ config: false });
    const huge = "a".repeat(50_000);
    const decision = await h.run({ name: "run_code" }, { content: [{ type: "text", text: huge }] });
    expect(decision).toEqual({ kind: "accept" });

    const parsedDefault = Config({});
    expect(parsedDefault.outputBudget).toBe(true);
    const parsedCustom = Config({
      outputBudget: { maxBytes: 32_768, dispatchLogMaxBytes: 512, dispatchLogSummaryMaxBytes: 192 },
    });
    const resolved = resolveOutputBudgetConfig(parsedCustom.outputBudget);
    expect(resolved.maxBytes).toBe(32_768);
    expect(resolved.dispatchLogMaxBytes).toBe(512);
    expect(resolved.dispatchLogSummaryMaxBytes).toBe(192);
    expect(resolveOutputBudgetConfig(undefined).maxBytes).toBe(DEFAULT_PTC_MAX_BYTES);
    expect(resolveOutputBudgetConfig(undefined).dispatchLogMaxBytes).toBe(
      DEFAULT_DISPATCH_LOG_MAX_BYTES,
    );
    expect(resolveOutputBudgetConfig(undefined).dispatchLogSummaryMaxBytes).toBe(
      DEFAULT_DISPATCH_LOG_SUMMARY_MAX_BYTES,
    );
    expect(resolveOutputBudgetConfig({ dispatchLogMaxBytes: 0 }).dispatchLogMaxBytes).toBe(0);
    expect(
      resolveOutputBudgetConfig({ dispatchLogSummaryMaxBytes: 0 }).dispatchLogSummaryMaxBytes,
    ).toBe(0);
  });

  it("summarizes navigation/context sub-calls to 1 header line and caps general sub-calls without spilling", async () => {
    let spillCalls = 0;
    const h = makeBudgetHarness({
      spillStore: {
        async saveText() {
          spillCalls++;
          return { locator: "/unexpected", bytes: 0 };
        },
      },
    });
    const bigRead = [
      "src/app.ts (1-200/200)",
      ...Array.from({ length: 200 }, (_, i) => `${i + 1}#abc| const v${i} = ${i};`),
    ].join("\n");

    // Navigation/context-loading sub-calls summarize to 1 header line <= 256 B.
    for (const toolName of [
      "read",
      "grep",
      "glob",
      "outline",
      "skill",
      "list_agents",
      "memory",
      "history",
    ]) {
      const logged = await h.runDispatchLog(toolName, [{ type: "text", text: bigRead }]);
      const text = logged[0]?.type === "text" ? logged[0].text : "";
      expect(Buffer.byteLength(text, "utf8")).toBeLessThanOrEqual(256);
      expect(text).toContain("src/app.ts (1-200/200)");
      expect(text).not.toContain("2#abc|");
      expect(text).toContain("[ptc-kit: dispatch log truncated;");
    }

    // General sub-calls (bash/check/job_output/mcp) keep up to 1024 B multi-line preview.
    for (const toolName of ["bash", "check", "job_output", "mcp__hub__call"]) {
      const logged = await h.runDispatchLog(toolName, [{ type: "text", text: bigRead }]);
      const text = logged[0]?.type === "text" ? logged[0].text : "";
      expect(Buffer.byteLength(text, "utf8")).toBeLessThanOrEqual(1024);
      expect(text).toContain("src/app.ts (1-200/200)");
      expect(text).toContain("2#abc|");
      expect(text).toContain("[ptc-kit: dispatch log truncated;");
    }
    expect(spillCalls).toBe(0);

    // Preserved tools and errors stay untouched in dispatch logs.
    for (const toolName of [
      "patch",
      "create_file",
      "move_file",
      "delete_file",
      "apply_patch",
      "write",
      "edit",
      "todo_write",
      "ask_user_question",
    ]) {
      const kept = await h.runDispatchLog(toolName, [{ type: "text", text: bigRead }]);
      expect(kept).toEqual([{ type: "text", text: bigRead }]);
    }
    const errLogged = await h.runDispatchLog("read", [{ type: "text", text: bigRead }], true);
    expect(errLogged).toEqual([{ type: "text", text: bigRead }]);

    // dispatchLogSummaryMaxBytes: 0 falls back to dispatchLogMaxBytes multi-line preview.
    const fallbackSummary = makeBudgetHarness({ config: { dispatchLogSummaryMaxBytes: 0 } });
    const fallbackRead = await fallbackSummary.runDispatchLog("read", [
      { type: "text", text: bigRead },
    ]);
    const fallbackText = fallbackRead[0]?.type === "text" ? fallbackRead[0].text : "";
    expect(Buffer.byteLength(fallbackText, "utf8")).toBeLessThanOrEqual(1024);
    expect(fallbackText).toContain("2#abc|");

    // dispatchLogMaxBytes: 0 disables all dispatch-log trimming.
    const disabled = makeBudgetHarness({ config: { dispatchLogMaxBytes: 0 } });
    const untouched = await disabled.runDispatchLog("read", [{ type: "text", text: bigRead }]);
    expect(untouched).toEqual([{ type: "text", text: bigRead }]);
  });
});
