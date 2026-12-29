import { describe, expect, it } from "vitest";
import type { PostToolDecision, ToolExecution, ToolExecutionResult } from "@deepseek-ai/dsh-tools";
import {
  applyRunCodeSyntaxHint,
  formatRunCodeTypeScriptSyntaxHint,
} from "../src/run-code-syntax-hint.js";

describe("run_code TypeScript syntax hint workaround", () => {
  it("formats a windowed line:col code frame for long-line TS syntax errors", () => {
    const lines = [
      "const items = [",
      '  "ok line",',
      `  "${"a".repeat(90)} Function("Zeta", [3]) ${"b".repeat(90)}",`,
      '  "after line",',
      "];",
    ];
    const code = lines.join("\n");
    const errText =
      "Error: code run failed (exception): Expected ',', got 'ident'\nFile sandbox: danger-full-access.";
    const hint = formatRunCodeTypeScriptSyntaxHint(code, errText);
    expect(hint).not.toBeNull();
    expect(hint).toContain("TypeScript syntax error at line 3, column ");
    expect(hint).toContain('Function("Zeta", [3])');
    expect(hint).toContain("^^^^");
    expect(hint).toContain("  2 | ");
    expect(hint).toContain("  4 | ");
    // Caret must align directly under `Zeta` inside the windowed error line.
    const hintLines = hint!.split("\n");
    const errRow = hintLines.find((l) => l.startsWith("> 3 | "))!;
    const caretRow = hintLines[hintLines.indexOf(errRow) + 1]!;
    const zetaStart = errRow.indexOf("Zeta");
    const caretStart = caretRow.indexOf("^^^^");
    expect(caretStart).toBe(zetaStart);
  });

  it("covers ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX (e.g. enum) and tab-indented lines", () => {
    const enumHint = formatRunCodeTypeScriptSyntaxHint(
      "enum Mode { Fast, Safe }\n",
      "Error: code run failed (exception): TypeScript enum is not supported in strip-only mode",
    );
    expect(enumHint).toContain("TypeScript syntax error at line 1, column 1:");
    expect(enumHint).toContain("enum Mode { Fast, Safe }");

    const tabCode = 'function f() {\n\tconst s = "hello "world"";\n}';
    const tabHint = formatRunCodeTypeScriptSyntaxHint(
      tabCode,
      "Error: code run failed (exception): Expected a semicolon",
    );
    expect(tabHint).not.toBeNull();
    const rows = tabHint!.split("\n");
    const errRow = rows.find((l) => l.startsWith("> 2 | "))!;
    const caretRow = rows[rows.indexOf(errRow) + 1]!;
    expect(caretRow.indexOf("^^^^^")).toBe(errRow.indexOf("world"));
  });

  it("auto-disables when upstream already includes a code frame or error does not match", () => {
    const code = "const x = [1 2];";
    const alreadyHasFrame =
      "Error: code run failed (exception): :1\nconst x = [1 2];\n             ^\nExpected ',', got 'numeric literal'";
    expect(formatRunCodeTypeScriptSyntaxHint(code, alreadyHasFrame)).toBeNull();

    // Valid TS that failed at runtime produces no hint.
    expect(
      formatRunCodeTypeScriptSyntaxHint(
        "throw new Error('boom');",
        "Error: code run failed (exception): boom",
      ),
    ).toBeNull();

    // Mismatched runtime message produces no hint.
    expect(
      formatRunCodeTypeScriptSyntaxHint(
        code,
        "Error: code run failed (exception): unrelated failure",
      ),
    ).toBeNull();
  });

  it("attaches the code frame via tools/post-execute on outer run_code errors only", async () => {
    type PostListener = (
      exec: ToolExecution,
      result: Readonly<ToolExecutionResult>,
      next: () => Promise<PostToolDecision>,
    ) => Promise<PostToolDecision>;
    let listener: PostListener | undefined;
    const mockCtx = {
      on(event: string, fn: PostListener) {
        if (event === "tools/post-execute") listener = fn;
      },
    };
    applyRunCodeSyntaxHint(mockCtx as never);
    expect(listener).toBeDefined();

    const badCode = "const a = 1;\nconst b = [1 2];\n";
    const exec = {
      name: "run_code",
      arguments: { code: badCode },
      parent: undefined,
    } as unknown as ToolExecution;
    const errResult: ToolExecutionResult = {
      isError: true,
      error: { message: "code run failed (exception): Expected ',', got 'numeric literal'" },
      content: [
        {
          type: "text",
          text: "Error: code run failed (exception): Expected ',', got 'numeric literal'\nFile sandbox: danger-full-access.",
        },
      ],
    };

    const decision = await listener!(exec, errResult, async () => ({ kind: "accept" }));
    expect(decision.kind).toBe("accept");
    const text =
      decision.kind === "accept" && decision.content?.[0]?.type === "text"
        ? decision.content[0].text
        : "";
    expect(text).toContain("TypeScript syntax error at line 2, column 14:");
    expect(text).toContain("> 2 | const b = [1 2];");

    // Nested calls or non-error calls stay untouched.
    const nestedExec = { ...exec, parent: { token: Symbol() } } as unknown as ToolExecution;
    const nestedDecision = await listener!(nestedExec, errResult, async () => ({ kind: "accept" }));
    expect(nestedDecision).toEqual({ kind: "accept" });
  });
});
