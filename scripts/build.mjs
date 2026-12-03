import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, renameSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = new Set(process.argv.slice(2));

if (!args.has("--ts")) buildNative();
if (!args.has("--rust")) {
  execFileSync("pnpm", ["exec", "tsrs", "-p", "tsconfig.json"], { cwd: root, stdio: "inherit" });
}

function buildNative() {
  const messages = execFileSync(
    "cargo",
    [
      "build",
      "--locked",
      "--release",
      "-p",
      "ptc-kit",
      "-p",
      "ptc-kit-napi",
      "--message-format=json-render-diagnostics",
    ],
    {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      stdio: ["ignore", "pipe", "inherit"],
    },
  );
  const artifact = messages
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line))
    .find(
      (message) => message.reason === "compiler-artifact" && message.target.name === "ptc_kit_napi",
    );
  const library = artifact?.filenames.find((path) => /\.(dylib|so|dll)$/.test(path));
  if (!library) throw new Error("Cargo did not produce the ptc-kit-napi dynamic library");

  const lib = join(root, "lib");
  mkdirSync(lib, { recursive: true });
  const temporary = mkdtempSync(join(lib, ".ptc-kit-"));
  try {
    const staged = join(temporary, "ptc-kit.node");
    copyFileSync(library, staged);
    copyFileSync(
      join(root, "crates/ptc-kit-grammars/THIRD_PARTY_NOTICES.md"),
      join(lib, "THIRD_PARTY_NOTICES.md"),
    );
    // A loaded native image can remain mapped: publish a new inode, never overwrite it.
    renameSync(staged, join(lib, "ptc-kit.node"));
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
}
