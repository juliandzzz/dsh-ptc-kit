import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { runKit } from "../src/kit.js";

describe("native transport", () => {
  it("keeps parallel relative searches scoped to their request working directories", async () => {
    const [left, right] = await Promise.all([
      mkdtemp(join(tmpdir(), "ptc-kit-left-")),
      mkdtemp(join(tmpdir(), "ptc-kit-right-")),
    ]);
    const cwdBefore = process.cwd();
    try {
      await Promise.all([
        writeFile(join(left, "note.txt"), "word left\n"),
        writeFile(join(right, "note.txt"), "word right\n"),
      ]);
      const [a, b] = await Promise.all(
        [left, right].map((cwd) => runKit("grep", { pattern: "^word" }, { cwd, caller: "grep" })),
      );
      expect(a).toMatchObject({ ok: true, matches: [{ path: "note.txt", line: "word left" }] });
      expect(b).toMatchObject({ ok: true, matches: [{ path: "note.txt", line: "word right" }] });
      expect(process.cwd()).toBe(cwdBefore);
    } finally {
      await Promise.all([left, right].map((path) => rm(path, { recursive: true, force: true })));
    }
  });

  it("rejects in-flight aborts and leaves the next operation usable", async () => {
    const controller = new AbortController();
    const options = { cwd: process.cwd(), caller: "outline", signal: controller.signal };
    const source = { path: "test.rs", text: "fn example() {}\n" };
    const pending = runKit("outline", source, options);
    controller.abort();
    await expect(pending).rejects.toThrow("outline: aborted");
    await expect(runKit("outline", source, options)).rejects.toThrow("outline: aborted");
    await expect(
      runKit("outline", source, { cwd: options.cwd, caller: "outline" }),
    ).resolves.toMatchObject({
      language: "rs",
      items: [{ name: "example" }],
    });
  });

  it("preserves safe integer limits larger than u32", async () => {
    await expect(
      runKit(
        "outline",
        { path: "test.rs", text: "fn example() {}", depth: 2 ** 32 },
        {
          cwd: process.cwd(),
          caller: "outline",
        },
      ),
    ).resolves.toMatchObject({ items: [{ name: "example" }] });
  });

  it("requires in-memory patch inputs and reports invalid native arguments", async () => {
    const options = { cwd: process.cwd(), caller: "patch" };
    await expect(
      runKit("stagePatch", { files: [{ path: "test.rs", ops: [] }] }, options),
    ).rejects.toThrow("patch staging requires in-memory file contents");
    await expect(runKit("outline", { path: "relative.rs" }, options)).rejects.toThrow(
      "native filesystem paths must be absolute",
    );
  });
});
