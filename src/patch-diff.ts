import type { FileDiff } from "@deepseek-ai/dsh-tools";

export const PATCH_DIFF_CONTEXT_LINES = 3;
export const PATCH_DIFF_META_MAX_BYTES = 16 * 1024;
const MAX_MYERS_DISTANCE = 1500;

interface SpanChange {
  oldStart: number;
  oldEnd: number;
  newStart: number;
  newEnd: number;
}

function toLfLines(text: string): string[] {
  if (text.length === 0) return [];
  const normalized = text.replace(/\r\n/g, "\n");
  const trimmed = normalized.endsWith("\n") ? normalized.slice(0, -1) : normalized;
  return trimmed.length === 0 ? [""] : trimmed.split("\n");
}

/** Myers O(ND) shortest edit script over line arrays, capped at MAX_MYERS_DISTANCE. */
function diffLineSpans(oldLines: readonly string[], newLines: readonly string[]): SpanChange[] {
  let prefix = 0;
  const minLen = Math.min(oldLines.length, newLines.length);
  while (prefix < minLen && oldLines[prefix] === newLines[prefix]) prefix++;

  let suffix = 0;
  while (
    suffix < minLen - prefix &&
    oldLines[oldLines.length - 1 - suffix] === newLines[newLines.length - 1 - suffix]
  ) {
    suffix++;
  }

  const a = oldLines.slice(prefix, oldLines.length - suffix);
  const b = newLines.slice(prefix, newLines.length - suffix);
  const n = a.length;
  const m = b.length;
  if (n === 0 && m === 0) return [];
  if (n === 0 || m === 0) {
    return [{ oldStart: prefix, oldEnd: prefix + n, newStart: prefix, newEnd: prefix + m }];
  }

  const maxD = Math.min(n + m, MAX_MYERS_DISTANCE);
  const offset = maxD;
  const v = new Int32Array(2 * maxD + 1);
  const trace: Int32Array[] = [];
  let foundD = -1;

  for (let d = 0; d <= maxD; d++) {
    trace.push(v.slice());
    for (let k = -d; k <= d; k += 2) {
      const down = k === -d || (k !== d && v[offset + k - 1]! < v[offset + k + 1]!);
      let x = down ? v[offset + k + 1]! : v[offset + k - 1]! + 1;
      let y = x - k;
      while (x < n && y < m && a[x] === b[y]) {
        x++;
        y++;
      }
      v[offset + k] = x;
      if (x >= n && y >= m) {
        foundD = d;
        break;
      }
    }
    if (foundD >= 0) break;
  }

  if (foundD < 0) {
    return [{ oldStart: prefix, oldEnd: prefix + n, newStart: prefix, newEnd: prefix + m }];
  }

  // Backtrack edit steps: 'eq' | 'del' | 'ins'
  const ops: Array<0 | 1 | 2> = [];
  let x = n;
  let y = m;
  for (let d = foundD; d > 0; d--) {
    const prev = trace[d]!;
    const k = x - y;
    const down = k === -d || (k !== d && prev[offset + k - 1]! < prev[offset + k + 1]!);
    const prevK = down ? k + 1 : k - 1;
    const prevX = prev[offset + prevK]!;
    const prevY = prevX - prevK;
    while (x > prevX && y > prevY) {
      ops.push(0);
      x--;
      y--;
    }
    if (x === prevX) {
      ops.push(2);
      y--;
    } else {
      ops.push(1);
      x--;
    }
  }
  while (x > 0 && y > 0) {
    ops.push(0);
    x--;
    y--;
  }
  ops.reverse();

  const spans: SpanChange[] = [];
  let oi = prefix;
  let ni = prefix;
  let current: SpanChange | undefined;
  for (const op of ops) {
    if (op === 0) {
      if (current !== undefined) {
        spans.push(current);
        current = undefined;
      }
      oi++;
      ni++;
    } else {
      if (current === undefined) {
        current = { oldStart: oi, oldEnd: oi, newStart: ni, newEnd: ni };
      }
      if (op === 1) {
        oi++;
        current.oldEnd = oi;
      } else {
        ni++;
        current.newEnd = ni;
      }
    }
  }
  if (current !== undefined) spans.push(current);
  return spans;
}

function diffBytes(diff: FileDiff): number {
  return (
    Buffer.byteLength(diff.path, "utf8") +
    (diff.oldText === null ? 0 : Buffer.byteLength(diff.oldText, "utf8")) +
    Buffer.byteLength(diff.newText, "utf8") +
    32
  );
}

/**
 * Compute contextual FileDiff hunks between before/after text, bounded by `maxBytes`.
 * Returns hunks and total UTF-8 bytes consumed so multi-file patches share one budget.
 */
export function computeBoundedHunkDiffs(
  path: string,
  before: string,
  after: string,
  options?: { context?: number; maxBytes?: number },
): { diffs: FileDiff[]; bytes: number } {
  const context = options?.context ?? PATCH_DIFF_CONTEXT_LINES;
  const maxBytes = options?.maxBytes ?? PATCH_DIFF_META_MAX_BYTES;
  if (maxBytes <= 0 || before === after) return { diffs: [], bytes: 0 };

  const oldLines = toLfLines(before);
  const newLines = toLfLines(after);
  const spans = diffLineSpans(oldLines, newLines);
  if (spans.length === 0) return { diffs: [], bytes: 0 };

  // Merge spans whose context windows overlap or touch.
  const groups: SpanChange[] = [];
  for (const span of spans) {
    const prev = groups[groups.length - 1];
    if (prev !== undefined && span.oldStart - context <= prev.oldEnd + context) {
      prev.oldEnd = span.oldEnd;
      prev.newEnd = span.newEnd;
    } else {
      groups.push({ ...span });
    }
  }

  const diffs: FileDiff[] = [];
  let usedBytes = 0;
  for (const g of groups) {
    const oStart = Math.max(0, g.oldStart - context);
    const oEnd = Math.min(oldLines.length, g.oldEnd + context);
    const nStart = Math.max(0, g.newStart - context);
    const nEnd = Math.min(newLines.length, g.newEnd + context);
    const oldSlice = oldLines.slice(oStart, oEnd);
    const newSlice = newLines.slice(nStart, nEnd);
    const diff: FileDiff = {
      path,
      oldText: oldSlice.length > 0 ? oldSlice.join("\n") : null,
      newText: newSlice.join("\n"),
    };
    const sz = diffBytes(diff);
    if (usedBytes + sz > maxBytes) break;
    diffs.push(diff);
    usedBytes += sz;
  }
  return { diffs, bytes: usedBytes };
}

function isFileDiff(value: unknown): value is FileDiff {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const rec = value as Record<string, unknown>;
  return (
    typeof rec.path === "string" &&
    (rec.oldText === null || typeof rec.oldText === "string") &&
    typeof rec.newText === "string"
  );
}

export function diffsFromMeta(meta: unknown): FileDiff[] | undefined {
  if (typeof meta !== "object" || meta === null || Array.isArray(meta)) return undefined;
  const diffs = (meta as Record<string, unknown>).diffs;
  if (!Array.isArray(diffs) || diffs.length === 0 || !diffs.every(isFileDiff)) return undefined;
  return diffs;
}
