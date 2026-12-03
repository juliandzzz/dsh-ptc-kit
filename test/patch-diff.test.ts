import { describe, expect, it } from "vitest";
import { computeBoundedHunkDiffs, diffsFromMeta } from "../src/patch-diff.js";

describe("patch-diff", () => {
  it("returns empty diffs for identical text and computes 3-line contextual hunks for scattered edits", () => {
    expect(computeBoundedHunkDiffs("a.ts", "x\n", "x\n")).toEqual({ diffs: [], bytes: 0 });

    const before = Array.from({ length: 20 }, (_, i) => `line-${i + 1}`).join("\n") + "\n";
    const afterLines = Array.from({ length: 20 }, (_, i) => `line-${i + 1}`);
    afterLines[1] = "line-2-edited";
    afterLines[17] = "line-18-edited";
    const after = afterLines.join("\n") + "\n";

    const { diffs } = computeBoundedHunkDiffs("a.ts", before, after);
    expect(diffs).toHaveLength(2);
    expect(diffs[0]?.oldText).toContain("line-1\nline-2\nline-3");
    expect(diffs[0]?.newText).toContain("line-1\nline-2-edited\nline-3");
    expect(diffs[1]?.oldText).toContain("line-18");
    expect(diffs[1]?.newText).toContain("line-18-edited");
  });

  it("merges overlapping context windows and handles pure insertion and pure deletion", () => {
    const ins = computeBoundedHunkDiffs("ins.ts", "", "a\nb\n");
    expect(ins.diffs).toEqual([{ path: "ins.ts", oldText: null, newText: "a\nb" }]);

    const del = computeBoundedHunkDiffs("del.ts", "a\nb\n", "");
    expect(del.diffs).toEqual([{ path: "del.ts", oldText: "a\nb", newText: "" }]);

    const before = Array.from({ length: 10 }, (_, i) => `L${i + 1}`).join("\n") + "\n";
    const afterArr = Array.from({ length: 10 }, (_, i) => `L${i + 1}`);
    afterArr[2] = "L3*";
    afterArr[5] = "L6*";
    const merged = computeBoundedHunkDiffs("m.ts", before, afterArr.join("\n") + "\n");
    expect(merged.diffs).toHaveLength(1);
  });

  it("enforces maxBytes budget and validates meta payloads", () => {
    const before =
      Array.from({ length: 40 }, (_, i) => `row-${i}-${"x".repeat(40)}`).join("\n") + "\n";
    const afterArr = Array.from({ length: 40 }, (_, i) =>
      i % 10 === 0 ? `row-${i}-${"y".repeat(40)}` : `row-${i}-${"x".repeat(40)}`,
    );
    const bounded = computeBoundedHunkDiffs("big.ts", before, afterArr.join("\n") + "\n", {
      maxBytes: 700,
    });
    expect(bounded.bytes).toBeLessThanOrEqual(700);
    expect(bounded.diffs.length).toBeGreaterThan(0);
    expect(bounded.diffs.length).toBeLessThan(4);

    expect(diffsFromMeta({ diffs: bounded.diffs })).toEqual(bounded.diffs);
    expect(diffsFromMeta({ diffs: [] })).toBeUndefined();
    expect(diffsFromMeta({ diffs: [{ path: "a", oldText: 123, newText: "x" }] })).toBeUndefined();
    expect(diffsFromMeta(null)).toBeUndefined();
  });
});
