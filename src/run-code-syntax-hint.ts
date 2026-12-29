/**
 * Temporary upstream workaround for `@deepseek-ai/dsh-ptc-runtime-node`.
 *
 * Upstream `ProgramWorker.run()` (`packages/ptc-runtime/ptc-runtime-node/src/worker.ts`)
 * currently catches `stripTypeScriptTypes(spec.program)` errors and reports only
 * `messageOf(error)` (`error.message`), dropping the `:line`, source snippet, and
 * `^^^^` caret pointer that Node already formats into `error.stack`.
 *
 * Removal condition: delete this module, its test (`test/run-code-syntax-hint.test.ts`),
 * and its registration in `src/index.ts` once upstream `ptc-runtime-node` preserves the
 * `stripTypeScriptTypes` code frame in `run_code` parse errors. Even before removal,
 * this hook auto-disables whenever the error text already carries a code frame.
 */
import { stripTypeScriptTypes } from "node:module";
import type { Context } from "@deepseek-ai/cordis";
import type { ContentBlock } from "@deepseek-ai/dsh-llm";
import type { PostToolDecision } from "@deepseek-ai/dsh-tools";

const STRIP_WARNING =
  "stripTypeScriptTypes is an experimental feature and might change at any time";
const RUN_CODE_EXCEPTION_RE = /code run failed \(exception\):/;
const EXISTING_CODE_FRAME_RE =
  /(?:^|\n)[ \t]*\^+[ \t]*(?:\n|$)|ERR_(?:INVALID|UNSUPPORTED)_TYPESCRIPT_SYNTAX/;
const LINE_HEADER_RE = /^:(\d+)$/;
const CARET_LINE_RE = /^([ \t]*)(\^+)[ \t]*$/;
const MAX_LINE_CHARS = 140;
const WINDOW_LEAD_CHARS = 60;
const MAX_FALLBACK_HEADER_CHARS = 1200;

const TYPESCRIPT_STRIP_ERROR_CODES = new Set([
  "ERR_INVALID_TYPESCRIPT_SYNTAX",
  "ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX",
]);

function quietStripTypeScript(source: string): string {
  const originalEmitWarning = process.emitWarning;
  process.emitWarning = ((warning: string | Error, ...args: unknown[]) => {
    const text = typeof warning === "string" ? warning : warning.message;
    if (text === STRIP_WARNING) return;
    Reflect.apply(originalEmitWarning, process, [warning, ...args]);
  }) as typeof process.emitWarning;
  try {
    return stripTypeScriptTypes(source);
  } finally {
    process.emitWarning = originalEmitWarning;
  }
}

function truncateContextLine(line: string): string {
  if (line.length <= MAX_LINE_CHARS) return line;
  return `${line.slice(0, MAX_LINE_CHARS - 1)}…`;
}

function windowErrorLine(
  line: string,
  caretStart: number,
  caretLen: number,
): { text: string; caretOffset: number; caretWidth: number } {
  if (line.length <= MAX_LINE_CHARS) {
    return { text: line, caretOffset: caretStart, caretWidth: Math.max(1, caretLen) };
  }
  let start = Math.max(0, caretStart - WINDOW_LEAD_CHARS);
  const maxBody = MAX_LINE_CHARS - 2;
  let end = Math.min(line.length, start + maxBody);
  if (end - start < maxBody) {
    start = Math.max(0, end - maxBody);
  }
  const hasLeft = start > 0;
  const hasRight = end < line.length;
  const slice = line.slice(start, end);
  const text = `${hasLeft ? "…" : ""}${slice}${hasRight ? "…" : ""}`;
  const caretOffset = Math.max(0, caretStart - start) + (hasLeft ? 1 : 0);
  const maxWidth = Math.max(1, text.length - caretOffset);
  const caretWidth = Math.max(1, Math.min(caretLen, maxWidth));
  return { text, caretOffset, caretWidth };
}

function formatStackCodeFrame(stack: string): string | null {
  const header = stack.split("\n    at ", 1)[0]?.trimEnd() ?? "";
  if (header.length === 0) return null;

  const rawLines = header.split("\n");
  const lineMatch = LINE_HEADER_RE.exec(rawLines[0] ?? "");
  const caretIdx = rawLines.findIndex((line, i) => i >= 2 && CARET_LINE_RE.test(line));
  if (lineMatch !== null && caretIdx >= 2) {
    const lineNumber = Number.parseInt(lineMatch[1]!, 10);
    const caretMatch = CARET_LINE_RE.exec(rawLines[caretIdx]!);
    const errorLine = rawLines[caretIdx - 1];
    if (Number.isFinite(lineNumber) && caretMatch !== null && errorLine !== undefined) {
      const caretStart = caretMatch[1]!.length;
      const caretLen = caretMatch[2]!.length;
      const prevLine = caretIdx >= 3 ? rawLines[caretIdx - 2] : undefined;
      const candidateNext = rawLines[caretIdx + 1];
      const nextLine =
        candidateNext !== undefined &&
        candidateNext.length > 0 &&
        !candidateNext.startsWith("SyntaxError")
          ? candidateNext
          : undefined;

      const maxLineNum = nextLine !== undefined ? lineNumber + 1 : lineNumber;
      const width = String(maxLineNum).length;
      const pad = (n: number) => String(n).padStart(width);
      const blankNum = " ".repeat(width);
      const windowed = windowErrorLine(errorLine, caretStart, caretLen);

      const out: string[] = [
        `TypeScript syntax error at line ${lineNumber}, column ${caretStart + 1}:`,
      ];
      if (prevLine !== undefined) {
        out.push(`  ${pad(lineNumber - 1)} | ${truncateContextLine(prevLine)}`);
      }
      out.push(`> ${pad(lineNumber)} | ${windowed.text}`);
      out.push(
        `  ${blankNum} | ${" ".repeat(windowed.caretOffset)}${"^".repeat(windowed.caretWidth)}`,
      );
      if (nextLine !== undefined) {
        out.push(`  ${pad(lineNumber + 1)} | ${truncateContextLine(nextLine)}`);
      }
      return out.join("\n");
    }
  }

  return header.length > MAX_FALLBACK_HEADER_CHARS
    ? `${header.slice(0, MAX_FALLBACK_HEADER_CHARS)}…`
    : header;
}

/**
 * Re-parse a failed `run_code` TypeScript program in-memory (no execution) and
 * return a compact `line:col` code frame if `stripTypeScriptTypes` fails with
 * the same message reported by the runtime.
 */
export function formatRunCodeTypeScriptSyntaxHint(
  code: string,
  existingErrorText: string,
): string | null {
  if (code.length === 0) return null;
  if (!RUN_CODE_EXCEPTION_RE.test(existingErrorText)) return null;
  if (EXISTING_CODE_FRAME_RE.test(existingErrorText)) return null;

  try {
    quietStripTypeScript(code);
    return null;
  } catch (err: unknown) {
    if (!(err instanceof Error)) return null;
    const codeStr = (err as NodeJS.ErrnoException).code;
    if (typeof codeStr !== "string" || !TYPESCRIPT_STRIP_ERROR_CODES.has(codeStr)) {
      return null;
    }
    if (err.message.length > 0 && !existingErrorText.includes(err.message)) {
      return null;
    }
    if (typeof err.stack !== "string") return null;
    return formatStackCodeFrame(err.stack);
  }
}

function extractCodeArg(args: unknown): string | null {
  if (typeof args !== "object" || args === null) return null;
  const code = (args as { code?: unknown }).code;
  return typeof code === "string" && code.length > 0 ? code : null;
}

export function applyRunCodeSyntaxHint(ctx: Context): void {
  ctx.on("tools/post-execute", async (exec, result, next): Promise<PostToolDecision> => {
    const decision = await next();
    if (
      decision.kind !== "accept" ||
      Object.hasOwn(decision, "value") ||
      !result.isError ||
      exec.parent !== undefined ||
      exec.name !== "run_code"
    ) {
      return decision;
    }
    try {
      const code = extractCodeArg(exec.arguments);
      if (code === null) return decision;
      const blocks: readonly ContentBlock[] = decision.content ?? result.content;
      const textIdx = blocks.findIndex(
        (b) => b !== undefined && b.type === "text" && typeof b.text === "string",
      );
      if (textIdx === -1) return decision;
      const firstBlock = blocks[textIdx];
      if (firstBlock === undefined || firstBlock.type !== "text") return decision;

      const hint = formatRunCodeTypeScriptSyntaxHint(code, firstBlock.text);
      if (hint === null) return decision;

      const updatedText = `${firstBlock.text}\n\n${hint}`;
      const updatedBlocks = blocks.map((block, idx) =>
        idx === textIdx ? { type: "text" as const, text: updatedText } : block,
      );
      return {
        kind: "accept",
        content: updatedBlocks,
        ...(decision.additionalContexts !== undefined && decision.additionalContexts.length > 0
          ? { additionalContexts: decision.additionalContexts }
          : {}),
      };
    } catch {
      return decision;
    }
  });
}
