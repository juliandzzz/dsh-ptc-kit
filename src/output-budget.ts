import { randomUUID } from "node:crypto";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Context } from "@deepseek-ai/cordis";
import type { ContentBlock } from "@deepseek-ai/dsh-llm";
import type { PostToolDecision, ToolExecution, ToolExecutionResult } from "@deepseek-ai/dsh-tools";

export interface OutputBudgetConfig {
  /** Enable PTC (`run_code`) output budgeting hook. Defaults to true. */
  enabled?: boolean;
  /** Maximum UTF-8 bytes for outer `run_code` text output. Defaults to 24576 (24 KiB). */
  maxBytes?: number;
  /** Maximum UTF-8 bytes kept in persisted `tool/ptc-dispatch` logs for general non-error sub-calls (`bash`, `check`, `job_output`, `mcp__hub__call`, etc.). Set 0 to disable dispatch-log trimming. Defaults to 1024 (1 KiB). */
  dispatchLogMaxBytes?: number;
  /** Maximum UTF-8 bytes kept in persisted `tool/ptc-dispatch` logs for high-frequency navigation and context-loading sub-calls (`read`, `grep`, `ast_grep`, `glob`, `outline`, `skill`, `list_agents`, `memory`, `history`), summarized to a single header line plus omitted counts. Set 0 to use `dispatchLogMaxBytes` without single-line summarization. Defaults to 256. */
  dispatchLogSummaryMaxBytes?: number;
}

export interface ResolvedOutputBudget {
  enabled: boolean;
  maxBytes: number;
  dispatchLogMaxBytes: number;
  dispatchLogSummaryMaxBytes: number;
}

interface PtcDispatchLogLike {
  readonly name: string;
  readonly isError: boolean;
  readonly content: ContentBlock[];
}

interface SpillStoreLike {
  saveText(req: {
    owner: { sessionId: string };
    source: { kind: "tool"; toolName: string; callId: string; label: string };
    suggestedName: string;
    content: string;
  }): Promise<{ locator: string; bytes: number; retrievalHint?: string }>;
}

interface SavedSpill {
  locator: string;
  bytes: number;
}

interface StructuredEntry {
  text: string;
  startLine: number;
  endLine: number;
}

interface StructuredSplit {
  open: string;
  close: string;
  multiline: boolean;
  entries: StructuredEntry[];
}

const KiB = 1024;
export const DEFAULT_PTC_MAX_BYTES = 24 * KiB;
export const DEFAULT_DISPATCH_LOG_MAX_BYTES = KiB;
export const DEFAULT_DISPATCH_LOG_SUMMARY_MAX_BYTES = 256;
const MIN_ENTRY_WATERFILL_BYTES = 160;
const MAX_STRUCTURE_DEPTH = 2;
const SUMMARY_DISPATCH_LOG_TOOLS = new Set([
  "read",
  "grep",
  "ast_grep",
  "glob",
  "outline",
  "skill",
  "list_agents",
  "memory",
  "history",
]);
const PRESERVED_DISPATCH_LOG_TOOLS = new Set([
  "todo_write",
  "ask_user_question",
  "patch",
  "create_file",
  "move_file",
  "delete_file",
  "apply_patch",
  "write",
  "edit",
]);
const utf8Decoder = new TextDecoder("utf-8", { fatal: true });
const FALLBACK_SPILL_PARENT = process.platform === "linux" ? "/var/tmp" : tmpdir();
let fallbackSpillDir: string | undefined;

export function utf8Bytes(text: string): number {
  return Buffer.byteLength(text, "utf8");
}

export function resolveOutputBudgetConfig(
  raw?: boolean | OutputBudgetConfig,
): ResolvedOutputBudget {
  if (raw === false) {
    return {
      enabled: false,
      maxBytes: DEFAULT_PTC_MAX_BYTES,
      dispatchLogMaxBytes: DEFAULT_DISPATCH_LOG_MAX_BYTES,
      dispatchLogSummaryMaxBytes: DEFAULT_DISPATCH_LOG_SUMMARY_MAX_BYTES,
    };
  }
  const cfg = typeof raw === "object" && raw !== null ? raw : {};
  const maxBytes =
    cfg.maxBytes !== undefined && Number.isFinite(cfg.maxBytes) && cfg.maxBytes >= 256
      ? Math.floor(cfg.maxBytes)
      : DEFAULT_PTC_MAX_BYTES;
  const dispatchLogMaxBytes =
    cfg.dispatchLogMaxBytes === 0
      ? 0
      : cfg.dispatchLogMaxBytes !== undefined &&
          Number.isFinite(cfg.dispatchLogMaxBytes) &&
          cfg.dispatchLogMaxBytes > 0
        ? Math.max(128, Math.floor(cfg.dispatchLogMaxBytes))
        : DEFAULT_DISPATCH_LOG_MAX_BYTES;
  const dispatchLogSummaryMaxBytes =
    cfg.dispatchLogSummaryMaxBytes === 0
      ? 0
      : cfg.dispatchLogSummaryMaxBytes !== undefined &&
          Number.isFinite(cfg.dispatchLogSummaryMaxBytes) &&
          cfg.dispatchLogSummaryMaxBytes > 0
        ? Math.max(128, Math.floor(cfg.dispatchLogSummaryMaxBytes))
        : DEFAULT_DISPATCH_LOG_SUMMARY_MAX_BYTES;
  return {
    enabled: cfg.enabled !== false,
    maxBytes,
    dispatchLogMaxBytes,
    dispatchLogSummaryMaxBytes,
  };
}

/** Slice a UTF-8 string from start or end without splitting multi-byte code points. */
export function sliceUtf8Edge(text: string, limitBytes: number, fromEnd = false): string {
  if (limitBytes <= 0) return "";
  const buf = Buffer.from(text, "utf8");
  if (buf.length <= limitBytes) return text;
  const floor = Math.max(0, limitBytes - 4);
  for (let n = limitBytes; n > floor; n--) {
    const part = fromEnd ? buf.subarray(buf.length - n) : buf.subarray(0, n);
    try {
      return utf8Decoder.decode(part);
    } catch {
      // Try one byte shorter to align on a UTF-8 codepoint boundary.
    }
  }
  return "";
}

/**
 * Max-min fair (water-filling) byte budget allocation.
 * Every item smaller than the water level keeps 100% of its bytes;
 * remaining budget is divided evenly among oversized items.
 */
export function allocateBudgets(sizes: readonly number[], totalBudget: number): number[] {
  const n = sizes.length;
  if (n === 0) return [];
  const budget = Math.max(0, Math.floor(totalBudget));
  const alloc = Array.from({ length: n }, () => 0);
  const order = sizes.map((size, index) => ({ size: Math.max(0, size), index }));
  order.sort((a, b) => a.size - b.size);

  let remaining = budget;
  for (let i = 0; i < n; i++) {
    const left = n - i;
    const entry = order[i];
    if (entry === undefined) break;
    const share = Math.floor(remaining / left);
    if (entry.size <= share) {
      alloc[entry.index] = entry.size;
      remaining -= entry.size;
    } else {
      const base = Math.floor(remaining / left);
      let extra = remaining - base * left;
      for (let j = i; j < n; j++) {
        const rem = order[j];
        if (rem === undefined) break;
        const give = base + (extra > 0 ? 1 : 0);
        if (extra > 0) extra--;
        alloc[rem.index] = Math.min(rem.size, give);
      }
      break;
    }
  }
  return alloc;
}

function countNewlines(text: string): number {
  let count = 0;
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) === 10) count++;
  }
  return count;
}

function formatOmissionMarker(
  firstLine: number,
  lastLine: number,
  omittedBytes: number,
  spillLocator: string,
  extra?: string,
): string {
  const lineCount = Math.max(0, lastLine - firstLine + 1);
  const endSuggest = Math.min(lastLine, firstLine + 199);
  const detail =
    lineCount > 0
      ? `omitted lines ${firstLine}..${lastLine} (${lineCount} lines, ${omittedBytes} B${extra ? `, ${extra}` : ""})`
      : `omitted ${omittedBytes} B${extra ? ` (${extra})` : ""}`;
  const readHint =
    lineCount > 0
      ? `read({ path: ${JSON.stringify(spillLocator)}, start: ${firstLine}, end: ${endSuggest} })`
      : `read({ path: ${JSON.stringify(spillLocator)}, start: ${firstLine}, end: ${firstLine + 50} })`;
  return `... [ptc-kit: ${detail}; ${readHint}] ...`;
}

function packHeadTail(
  sizes: readonly number[],
  sepBytes: number,
  available: number,
  headRatio = 0.65,
): { headCount: number; headBytes: number; tailCount: number; tailBytes: number } {
  const total = sizes.length;
  const targetHead = Math.floor(available * headRatio);
  const targetTail = available - targetHead;

  let headCount = 0;
  let headBytes = 0;
  while (headCount < total) {
    const cost = (sizes[headCount] ?? 0) + (headCount > 0 ? sepBytes : 0);
    if (headBytes + cost > targetHead) break;
    headBytes += cost;
    headCount++;
  }

  let tailCount = 0;
  let tailBytes = 0;
  const tailLimit = Math.max(targetTail, available - headBytes);
  while (tailCount < total - headCount) {
    const idx = total - 1 - tailCount;
    const cost = (sizes[idx] ?? 0) + (tailCount > 0 ? sepBytes : 0);
    if (tailBytes + cost > tailLimit) break;
    tailBytes += cost;
    tailCount++;
  }

  // Give any unused tail budget back to the head.
  const leftover = available - headBytes - tailBytes;
  if (leftover > 0) {
    let extra = 0;
    while (headCount < total - tailCount) {
      const cost = (sizes[headCount] ?? 0) + (headCount > 0 ? sepBytes : 0);
      if (extra + cost > leftover) break;
      extra += cost;
      headCount++;
    }
    headBytes += extra;
  }

  return { headCount, headBytes, tailCount, tailBytes };
}

export function sliceLinesToBudget(
  text: string,
  maxBytes: number,
  startLine: number,
  spillLocator: string,
  headRatio = 0.65,
): string {
  if (utf8Bytes(text) <= maxBytes) return text;
  const lines = text.split("\n");
  const totalLines = lines.length;
  const lastSpillLine = startLine + totalLines - 1;
  const totalTextBytes = utf8Bytes(text);
  const worstMarker = formatOmissionMarker(startLine, lastSpillLine, totalTextBytes, spillLocator);
  const markerCost = utf8Bytes(worstMarker) + 2;

  if (maxBytes <= markerCost + 16) {
    const compact = `[ptc-kit: omitted ${totalTextBytes} B (lines ${startLine}..${lastSpillLine}); spill: ${spillLocator}]`;
    return utf8Bytes(compact) <= maxBytes ? compact : sliceUtf8Edge(compact, maxBytes);
  }

  const available = maxBytes - markerCost;
  const targetHead = Math.floor(available * headRatio);
  const targetTail = available - targetHead;

  if (totalLines === 1) {
    const head = sliceUtf8Edge(text, targetHead, false);
    const tail = sliceUtf8Edge(text, targetTail, true);
    const omitted = Math.max(0, totalTextBytes - utf8Bytes(head) - utf8Bytes(tail));
    const marker = formatOmissionMarker(startLine, startLine, omitted, spillLocator);
    return `${head}\n${marker}\n${tail}`;
  }

  const lineSizes = lines.map((line) => utf8Bytes(line));
  const { headCount, headBytes, tailCount, tailBytes } = packHeadTail(
    lineSizes,
    1,
    available,
    headRatio,
  );

  if (headCount === 0 && tailCount === 0) {
    const first = lines[0] ?? "";
    const last = lines[totalLines - 1] ?? "";
    const head = sliceUtf8Edge(first, targetHead, false);
    const tail = sliceUtf8Edge(last, targetTail, true);
    const omitted = Math.max(0, totalTextBytes - utf8Bytes(head) - utf8Bytes(tail));
    const marker = formatOmissionMarker(startLine, lastSpillLine, omitted, spillLocator);
    return `${head}\n${marker}\n${tail}`;
  }

  if (headCount + tailCount >= totalLines) return text;

  const firstOmitted = startLine + headCount;
  const lastOmitted = startLine + totalLines - tailCount - 1;
  const omittedBytes = Math.max(0, totalTextBytes - headBytes - tailBytes);
  const marker = formatOmissionMarker(firstOmitted, lastOmitted, omittedBytes, spillLocator);

  const parts: string[] = [];
  if (headCount > 0) parts.push(lines.slice(0, headCount).join("\n"));
  parts.push(marker);
  if (tailCount > 0) parts.push(lines.slice(totalLines - tailCount).join("\n"));
  return parts.join("\n");
}

/**
 * Lexically split a top-level JSON or Node `util.inspect` object/array into its entries
 * while tracking each entry's exact 1-based line range in the spill artifact.
 */
export function splitStructuredTopLevel(text: string, startLine: number): StructuredSplit | null {
  const len = text.length;
  let leadStart = 0;
  while (leadStart < len && /\s/.test(text[leadStart] ?? "")) leadStart++;
  let trailEnd = len;
  while (trailEnd > leadStart && /\s/.test(text[trailEnd - 1] ?? "")) trailEnd--;
  if (trailEnd - leadStart < 2) return null;

  // Find opening `{` or `[` on the first line (allowing `ClassName {` or `Array(N) [`).
  const firstNewline = text.indexOf("\n", leadStart);
  const firstLineEnd = firstNewline === -1 ? trailEnd : Math.min(firstNewline, trailEnd);
  let openPos = -1;
  for (let i = leadStart; i < firstLineEnd; i++) {
    const ch = text[i];
    if (ch === "{" || ch === "[") {
      openPos = i;
      break;
    }
    if (ch === "'" || ch === '"' || ch === "`") return null;
  }
  if (openPos === -1) return null;

  const openChar = text[openPos];
  const expectedClose = openChar === "{" ? "}" : "]";
  if (text[trailEnd - 1] !== expectedClose) return null;

  let depth = 0;
  let quote: string | null = null;
  let escaped = false;
  let line = startLine + countNewlines(text.slice(0, openPos));
  const entries: StructuredEntry[] = [];

  let entryStart = openPos + 1;
  let entryStartLine = line;

  const pushEntry = (rawStart: number, rawEnd: number, rawStartLine: number): void => {
    let s = rawStart;
    let e = rawEnd;
    let curLine = rawStartLine;
    while (s < e && (text[s] === "\n" || text[s] === "\r")) {
      if (text[s] === "\n") curLine++;
      s++;
    }
    while (
      e > s &&
      (text[e - 1] === " " || text[e - 1] === "\t" || text[e - 1] === "\r" || text[e - 1] === "\n")
    ) {
      e--;
    }
    if (s >= e) return;
    const slice = text.slice(s, e);
    entries.push({
      text: slice,
      startLine: curLine,
      endLine: curLine + countNewlines(slice),
    });
  };

  let closePos = -1;
  for (let i = openPos; i < trailEnd; i++) {
    const ch = text[i] ?? "";
    if (ch === "\n") line++;

    if (quote !== null) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }

    if (ch === "'" || ch === '"' || ch === "`") {
      quote = ch;
      continue;
    }

    if (ch === "{" || ch === "[" || ch === "(") {
      depth++;
      continue;
    }

    if (ch === "}" || ch === "]" || ch === ")") {
      depth--;
      if (depth === 0) {
        if (i !== trailEnd - 1) return null;
        closePos = i;
        pushEntry(entryStart, i, entryStartLine);
        break;
      }
      if (depth < 0) return null;
      continue;
    }

    if (ch === "," && depth === 1) {
      pushEntry(entryStart, i, entryStartLine);
      entryStart = i + 1;
      entryStartLine = line;
    }
  }

  if (closePos === -1 || depth !== 0 || entries.length === 0) return null;

  const openPrefix = text.slice(leadStart, openPos + 1);
  const multiline = text.slice(openPos, closePos).includes("\n");
  return {
    open: openPrefix,
    close: expectedClose,
    multiline,
    entries,
  };
}

function compressEntry(
  entry: StructuredEntry,
  budgetBytes: number,
  spillLocator: string,
  depth: number,
): string {
  if (utf8Bytes(entry.text) <= budgetBytes) return entry.text;

  // If this is an object property `key: { ... }` or `key: [ ... ]`, compress the value structurally.
  if (depth < MAX_STRUCTURE_DEPTH) {
    const colonIdx = findTopLevelColon(entry.text);
    if (colonIdx > 0) {
      const prefix = entry.text.slice(0, colonIdx + 1);
      let valStart = colonIdx + 1;
      while (
        valStart < entry.text.length &&
        (entry.text[valStart] === " " || entry.text[valStart] === "\t")
      ) {
        valStart++;
      }
      const sep = entry.text.slice(colonIdx + 1, valStart);
      const valText = entry.text.slice(valStart);
      const valStartLine = entry.startLine + countNewlines(entry.text.slice(0, valStart));
      const valBudget = budgetBytes - utf8Bytes(prefix) - utf8Bytes(sep);
      if (valBudget >= 200) {
        const nested = compressStructured(
          valText,
          valBudget,
          valStartLine,
          spillLocator,
          depth + 1,
        );
        if (utf8Bytes(nested) <= valBudget) {
          return `${prefix}${sep}${nested}`;
        }
      }
    }
  }

  return sliceLinesToBudget(entry.text, budgetBytes, entry.startLine, spillLocator);
}

function findTopLevelColon(entryText: string): number {
  let quote: string | null = null;
  let escaped = false;
  for (let i = 0; i < entryText.length; i++) {
    const ch = entryText[i] ?? "";
    if (ch === "\n") return -1;
    if (quote !== null) {
      if (escaped) escaped = false;
      else if (ch === "\\") escaped = true;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch === "{" || ch === "[" || ch === "(") return -1;
    if (ch === ":") return i;
  }
  return -1;
}

function compressCollectionHeadTail(
  split: StructuredSplit,
  entryBudget: number,
  spillLocator: string,
): string {
  const { open, close, multiline, entries } = split;
  const joiner = multiline ? ",\n" : ", ";
  const joinerBytes = utf8Bytes(joiner);
  const totalEntries = entries.length;
  const sizes = entries.map((e) => utf8Bytes(e.text));
  const totalEntryBytes = sizes.reduce((sum, s) => sum + s, 0);
  const firstLine = entries[0]?.startLine ?? 1;
  const lastLine = entries[totalEntries - 1]?.endLine ?? firstLine;

  const worstMarker = formatOmissionMarker(
    firstLine,
    lastLine,
    totalEntryBytes,
    spillLocator,
    `${totalEntries} entries omitted`,
  );
  const indent = multiline ? "  " : "";
  const markerReserve = utf8Bytes(indent) + utf8Bytes(worstMarker) + joinerBytes * 2;
  const available = Math.max(0, entryBudget - markerReserve);
  const { headCount, headBytes, tailCount, tailBytes } = packHeadTail(
    sizes,
    joinerBytes,
    available,
  );

  if (headCount + tailCount >= totalEntries) {
    const body = entries.map((e) => e.text).join(joiner);
    return multiline ? `${open}\n${body}\n${close}` : `${open} ${body} ${close}`;
  }

  const omittedCount = totalEntries - headCount - tailCount;
  const omittedFirst = entries[headCount]?.startLine ?? firstLine;
  const omittedLast = entries[totalEntries - tailCount - 1]?.endLine ?? lastLine;
  const omittedBytes = Math.max(0, totalEntryBytes - headBytes - tailBytes);
  const markerLine = `${indent}${formatOmissionMarker(omittedFirst, omittedLast, omittedBytes, spillLocator, `${omittedCount} entries omitted`)}`;

  const kept: string[] = [];
  for (let i = 0; i < headCount; i++) {
    const e = entries[i];
    if (e !== undefined) kept.push(e.text);
  }
  kept.push(markerLine);
  for (let i = totalEntries - tailCount; i < totalEntries; i++) {
    const e = entries[i];
    if (e !== undefined) kept.push(e.text);
  }
  const body = kept.join(joiner);
  return multiline ? `${open}\n${body}\n${close}` : `${open} ${body} ${close}`;
}

export function compressStructured(
  text: string,
  maxBytes: number,
  startLine: number,
  spillLocator: string,
  depth = 0,
): string {
  if (utf8Bytes(text) <= maxBytes) return text;
  const split = splitStructuredTopLevel(text, startLine);
  if (split === null || split.entries.length < 2) {
    return sliceLinesToBudget(text, maxBytes, startLine, spillLocator);
  }

  const { open, close, multiline, entries } = split;
  const joiner = multiline ? ",\n" : ", ";
  const frameBytes = utf8Bytes(open) + utf8Bytes(close) + 2;
  const sepBytes = utf8Bytes(joiner) * Math.max(0, entries.length - 1);
  const entryBudget = maxBytes - frameBytes - sepBytes;
  const sizes = entries.map((e) => utf8Bytes(e.text));
  const alloc = entryBudget > 0 ? allocateBudgets(sizes, entryBudget) : null;
  const canWaterfill =
    alloc !== null &&
    sizes.every((sz, idx) => {
      const give = alloc[idx] ?? 0;
      return sz <= give || give >= MIN_ENTRY_WATERFILL_BYTES;
    });

  // Huge collection where keeping every entry header would starve truncated entries:
  // keep complete head + tail entries and summarize the omitted middle range.
  if (!canWaterfill || alloc === null) {
    const rawBudget = maxBytes - frameBytes;
    if (rawBudget < 120) {
      return sliceLinesToBudget(text, maxBytes, startLine, spillLocator);
    }
    const reduced = compressCollectionHeadTail(split, rawBudget, spillLocator);
    if (utf8Bytes(reduced) <= maxBytes) return reduced;
    return sliceLinesToBudget(text, maxBytes, startLine, spillLocator);
  }

  const rendered = entries.map((entry, idx) =>
    compressEntry(entry, alloc[idx] ?? MIN_ENTRY_WATERFILL_BYTES, spillLocator, depth),
  );
  const body = rendered.join(joiner);
  const candidate = multiline ? `${open}\n${body}\n${close}` : `${open} ${body} ${close}`;
  if (utf8Bytes(candidate) <= maxBytes) return candidate;
  return sliceLinesToBudget(text, maxBytes, startLine, spillLocator);
}

function makeFallbackSpillDir(): string | null {
  for (const parent of new Set([FALLBACK_SPILL_PARENT, tmpdir()])) {
    try {
      return mkdtempSync(join(parent, "dsh-ptc-kit-spill-"));
    } catch {
      // Try next temp parent.
    }
  }
  return null;
}

function saveFallbackSpill(text: string, label: string): SavedSpill | null {
  try {
    fallbackSpillDir ??= makeFallbackSpillDir() ?? undefined;
    if (fallbackSpillDir === undefined) return null;
    const safeLabel = label.replace(/[^a-zA-Z0-9._-]+/g, "_") || "output";
    const path = join(fallbackSpillDir, `${safeLabel}-${randomUUID()}.txt`);
    writeFileSync(path, text, { encoding: "utf8", mode: 0o600, flag: "wx" });
    return { locator: path, bytes: utf8Bytes(text) };
  } catch {
    return null;
  }
}

async function saveSpill(
  ctx: Context,
  exec: ToolExecution,
  content: string,
): Promise<SavedSpill | null> {
  const extCtx = ctx as unknown as { get?: (name: string) => unknown };
  const store =
    typeof extCtx.get === "function"
      ? (extCtx.get("spillStore") as SpillStoreLike | undefined)
      : undefined;
  const extExec = exec as unknown as {
    agent?: { session?: { header?: { id?: string }; id?: string } };
  };
  const sessionId = extExec.agent?.session?.header?.id ?? extExec.agent?.session?.id;
  if (
    store !== undefined &&
    typeof store.saveText === "function" &&
    typeof sessionId === "string" &&
    sessionId.length > 0
  ) {
    try {
      const ref = await store.saveText({
        owner: { sessionId },
        source: { kind: "tool", toolName: exec.name, callId: String(exec.callId), label: "result" },
        suggestedName: `${exec.name}.txt`,
        content,
      });
      return { locator: String(ref.locator), bytes: ref.bytes };
    } catch {
      // Fall back to local temp spill file if store fails.
    }
  }
  return saveFallbackSpill(content, exec.name);
}

function extractRunCodeLogs(result: Readonly<ToolExecutionResult>): string[] | null {
  if (result.isError) return null;
  const value = result.value;
  if (typeof value !== "object" || value === null) return null;
  const logs = (value as { logs?: unknown }).logs;
  if (!Array.isArray(logs) || logs.length <= 1) return null;
  if (!logs.every((entry): entry is string => typeof entry === "string")) return null;
  return logs;
}

function replaceContent(
  decision: Extract<PostToolDecision, { kind: "accept" }>,
  content: ContentBlock[],
): PostToolDecision {
  return {
    kind: "accept",
    content,
    ...(decision.additionalContexts !== undefined && decision.additionalContexts.length > 0
      ? { additionalContexts: decision.additionalContexts }
      : {}),
  };
}

function budgetTextSlots(
  blocks: readonly ContentBlock[],
  textSlots: readonly { index: number; text: string; bytes: number }[],
  decision: Extract<PostToolDecision, { kind: "accept" }>,
  limit: number,
  compress: (text: string, budget: number, startLine: number) => string,
): PostToolDecision {
  const alloc = allocateBudgets(
    textSlots.map((s) => s.bytes),
    limit,
  );
  let cursorLine = 1;
  const updated = new Map<number, string>();
  for (let i = 0; i < textSlots.length; i++) {
    const slot = textSlots[i];
    if (slot === undefined) continue;
    const slotBudget = alloc[i] ?? limit;
    updated.set(slot.index, compress(slot.text, slotBudget, cursorLine));
    cursorLine += countNewlines(slot.text) + 1;
  }
  return replaceContent(
    decision,
    blocks.map((block, idx) => {
      const replacement = updated.get(idx);
      return replacement !== undefined ? { type: "text" as const, text: replacement } : block;
    }),
  );
}

async function applyBudgetToDecision(
  ctx: Context,
  exec: ToolExecution,
  result: Readonly<ToolExecutionResult>,
  decision: Extract<PostToolDecision, { kind: "accept" }>,
  config: ResolvedOutputBudget,
): Promise<PostToolDecision> {
  const blocks: readonly ContentBlock[] = decision.content ?? result.content;
  if (!Array.isArray(blocks) || blocks.length === 0) return decision;

  const textSlots: Array<{ index: number; text: string; bytes: number }> = [];
  let totalTextBytes = 0;
  for (let i = 0; i < blocks.length; i++) {
    const block = blocks[i];
    if (block !== undefined && block.type === "text" && typeof block.text === "string") {
      const sz = utf8Bytes(block.text);
      textSlots.push({ index: i, text: block.text, bytes: sz });
      totalTextBytes += sz;
    }
  }
  const limit = config.maxBytes;
  if (textSlots.length === 0 || totalTextBytes <= limit) return decision;

  const fullText = textSlots.map((slot) => slot.text).join("\n");
  const spill = await saveSpill(ctx, exec, fullText);
  if (spill === null) return decision;

  // Preserve per-inspect() boundaries when available, then compress each segment structurally.
  const logs = textSlots.length === 1 ? extractRunCodeLogs(result) : null;
  if (logs !== null && textSlots[0] !== undefined && logs.join("") === textSlots[0].text) {
    const alloc = allocateBudgets(
      logs.map((entry) => utf8Bytes(entry)),
      limit,
    );
    let cursorLine = 1;
    const reducedLogs: string[] = [];
    for (let i = 0; i < logs.length; i++) {
      const entry = logs[i] ?? "";
      const entryBudget = alloc[i] ?? limit;
      const hadTrailingNl = entry.endsWith("\n");
      const body = hadTrailingNl ? entry.slice(0, -1) : entry;
      const bodyBudget = hadTrailingNl ? Math.max(0, entryBudget - 1) : entryBudget;
      const compressed = compressStructured(body, bodyBudget, cursorLine, spill.locator);
      reducedLogs.push(hadTrailingNl ? `${compressed}\n` : compressed);
      cursorLine += countNewlines(entry);
    }
    let joined = reducedLogs.join("");
    if (utf8Bytes(joined) > limit) {
      joined = sliceLinesToBudget(fullText, limit, 1, spill.locator);
    }
    const targetIdx = textSlots[0].index;
    return replaceContent(
      decision,
      blocks.map((block, idx) =>
        idx === targetIdx ? { type: "text" as const, text: joined } : block,
      ),
    );
  }

  return budgetTextSlots(blocks, textSlots, decision, limit, (text, budget, startLine) => {
    const compressed = compressStructured(text, budget, startLine, spill.locator);
    return utf8Bytes(compressed) <= budget
      ? compressed
      : sliceLinesToBudget(text, budget, startLine, spill.locator);
  });
}

function trimDispatchLogText(
  text: string,
  maxBytes: number,
  maxLines = Number.POSITIVE_INFINITY,
): string {
  const totalBytes = utf8Bytes(text);
  if (totalBytes <= maxBytes) return text;
  const lines = text.split("\n");
  const worstFooter = `\n... [ptc-kit: dispatch log truncated; ${totalBytes} B (${lines.length} lines) omitted]`;
  const footerReserve = utf8Bytes(worstFooter);
  if (maxBytes <= footerReserve + 16) {
    const compact = `[ptc-kit: dispatch log truncated; ${totalBytes} B (${lines.length} lines)]`;
    return utf8Bytes(compact) <= maxBytes ? compact : sliceUtf8Edge(compact, maxBytes);
  }
  const previewBudget = maxBytes - footerReserve;
  let startIdx = 0;
  if (maxLines === 1) {
    while (startIdx < lines.length && (lines[startIdx] ?? "").trim().length === 0) startIdx++;
    if (startIdx >= lines.length) startIdx = 0;
  }
  let keptLines = 0;
  let keptBytes = 0;
  while (keptLines < maxLines && startIdx + keptLines < lines.length) {
    const sz = utf8Bytes(lines[startIdx + keptLines] ?? "");
    const next = keptBytes + (keptLines > 0 ? 1 : 0) + sz;
    if (next > previewBudget) break;
    keptBytes = next;
    keptLines++;
  }
  const preview =
    keptLines > 0
      ? lines.slice(startIdx, startIdx + keptLines).join("\n")
      : sliceUtf8Edge(lines[startIdx] ?? text, previewBudget);
  const actualKeptBytes = utf8Bytes(preview);
  const omittedBytes = Math.max(0, totalBytes - actualKeptBytes);
  const omittedLines = Math.max(0, lines.length - keptLines);
  const footer = `... [ptc-kit: dispatch log truncated; ${omittedBytes} B (${omittedLines} lines) omitted]`;
  return `${preview}\n${footer}`;
}

function trimDispatchLogContent(
  content: ContentBlock[],
  maxBytes: number,
  maxLines = Number.POSITIVE_INFINITY,
): ContentBlock[] {
  const textSlots: Array<{ index: number; text: string; bytes: number }> = [];
  let totalTextBytes = 0;
  for (let i = 0; i < content.length; i++) {
    const block = content[i];
    if (block !== undefined && block.type === "text" && typeof block.text === "string") {
      const sz = utf8Bytes(block.text);
      textSlots.push({ index: i, text: block.text, bytes: sz });
      totalTextBytes += sz;
    }
  }
  if (textSlots.length === 0 || totalTextBytes <= maxBytes) return content;
  const alloc = allocateBudgets(
    textSlots.map((s) => s.bytes),
    maxBytes,
  );
  const updated = new Map<number, string>();
  for (let i = 0; i < textSlots.length; i++) {
    const slot = textSlots[i];
    if (slot === undefined) continue;
    updated.set(slot.index, trimDispatchLogText(slot.text, alloc[i] ?? maxBytes, maxLines));
  }
  return content.map((block, idx) => {
    const replacement = updated.get(idx);
    return replacement !== undefined ? { type: "text" as const, text: replacement } : block;
  });
}

export function applyOutputBudget(ctx: Context, config: ResolvedOutputBudget): void {
  if (!config.enabled) return;
  ctx.on("tools/post-execute", async (exec, result, next): Promise<PostToolDecision> => {
    const decision = await next();
    if (
      decision.kind !== "accept" ||
      Object.hasOwn(decision, "value") ||
      result.isError ||
      exec.parent !== undefined ||
      exec.name !== "run_code"
    ) {
      return decision;
    }
    return applyBudgetToDecision(ctx, exec, result, decision, config);
  });

  if (config.dispatchLogMaxBytes > 0) {
    const onDispatchLog = (
      ctx as unknown as {
        on: (
          event: "tools/ptc-dispatch-log",
          listener: (
            dispatch: PtcDispatchLogLike,
            next: () => Promise<ContentBlock[]>,
          ) => Promise<ContentBlock[]>,
        ) => void;
      }
    ).on.bind(ctx);
    onDispatchLog("tools/ptc-dispatch-log", async (dispatch, next) => {
      const content = await next();
      if (dispatch.isError || PRESERVED_DISPATCH_LOG_TOOLS.has(dispatch.name)) {
        return content;
      }
      if (SUMMARY_DISPATCH_LOG_TOOLS.has(dispatch.name) && config.dispatchLogSummaryMaxBytes > 0) {
        const budget = Math.min(config.dispatchLogSummaryMaxBytes, config.dispatchLogMaxBytes);
        return trimDispatchLogContent(content, budget, 1);
      }
      return trimDispatchLogContent(content, config.dispatchLogMaxBytes);
    });
  }
}
