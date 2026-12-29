import type { Context } from "@deepseek-ai/cordis";
import { FsError } from "@deepseek-ai/dsh-fs";
import type { FsInfo, FsTarget, FsVersion, FsWriteIntent } from "@deepseek-ai/dsh-fs";
import { ToolArgsError, defineTool } from "@deepseek-ai/dsh-tools";
import type {
  DiffResultView,
  FileDiff,
  GenericCallView,
  ToolExecution,
  ToolResult,
} from "@deepseek-ai/dsh-tools";
import type { CallEnvironment, CallFileOperations } from "./environment.js";
import { splitLines } from "./kit.js";
import { PATCH_DIFF_META_MAX_BYTES, computeBoundedHunkDiffs, diffsFromMeta } from "./patch-diff.js";
import { PatchSandboxController } from "./sandbox.js";
import type { FsEscalationArgs } from "./sandbox.js";

interface CreateFileArgs extends FsEscalationArgs {
  path: string;
  content: string | string[];
  overwrite?: boolean;
}

interface MoveFileArgs extends FsEscalationArgs {
  from: string;
  to: string;
  overwrite?: boolean;
}

interface DeleteFileArgs extends FsEscalationArgs {
  path: string;
}

export function applyCreateFileTool(ctx: Context, env: CallEnvironment): void {
  const sandbox = new PatchSandboxController(ctx);
  const diffsByArgs = new WeakMap<object, FileDiff[]>();

  ctx.tools.register(
    defineTool({
      name: "create_file",
      description:
        "Create a new UTF-8 text file. Refuses to overwrite an existing file unless overwrite: true is set (use patch to modify existing files).",
      parameters: {
        path: { type: "string", required: true, description: "Target file path." },
        content: {
          required: true,
          description:
            "File content as a string or array of lines (arrays are joined with newlines plus a trailing newline when non-empty).",
          oneOf: [
            { type: "string" as const },
            { type: "array" as const, items: { type: "string" as const } },
          ] as const,
        },
        overwrite: {
          type: "boolean",
          description:
            "Allow replacing an existing file. Default false (prefer patch for existing files).",
        },
        ...sandbox.schemaFields(),
      },
      output: {
        schema: {
          type: "object",
          additionalProperties: false,
          properties: {
            path: { type: "string", required: true },
            operation: {
              type: "string",
              enum: ["create", "overwrite", "skipped"],
              required: true,
            },
            totalLines: { type: "integer", required: true },
          },
        },
        render: (_args, value) => {
          const v = value as {
            path: string;
            operation: "create" | "overwrite" | "skipped";
            totalLines: number;
          };
          const verb =
            v.operation === "create"
              ? "created"
              : v.operation === "overwrite"
                ? "overwritten"
                : "unchanged";
          return [{ type: "text", text: `${v.path}: ${verb} (${v.totalLines}L)` }];
        },
        presentationMeta: (args, _value) => {
          const key = typeof args === "object" && args !== null ? args : undefined;
          const diffs = key ? diffsByArgs.get(key) : undefined;
          if (key) diffsByArgs.delete(key);
          return {
            diffs: (diffs ?? []).map(({ path, oldText, newText }) => ({ path, oldText, newText })),
          };
        },
      },
      host: "bound",
      isConcurrencySafe: () => false,
      async execute(args: CreateFileArgs, exec) {
        if (args.path.trim().length === 0) {
          throw new ToolArgsError(["path must be a non-empty string"]);
        }
        const content = normalizeCreateContent(args.content);
        const files = await env.files(exec);
        const sandboxPolicy = await files.policy(
          await sandbox.resolvePolicy("create_file", args, exec),
        );
        const target = await files.fs.resolve(args.path, files.resolveOptions);
        assertNoNul(content, target.displayPath);
        const { info, intent } = await preflightDestination(
          ctx,
          files.fs,
          target,
          Boolean(args.overwrite),
          "create",
          exec,
        );
        const beforeText =
          info !== undefined ? await files.fs.readText(target, exec.signal) : undefined;
        const totalLines = splitLines(content).length;
        if (beforeText !== undefined && beforeText === content) {
          return {
            path: files.fs.processPath(target),
            operation: "skipped" as const,
            totalLines,
          };
        }
        const written = await files.fs.writeText(
          target,
          content,
          { createMode: 0o644, expected: intent },
          exec.signal,
          sandboxPolicy,
        );
        ctx.emit("fs/observed", target, { kind: "present", version: written.version }, exec);
        if (beforeText !== undefined) {
          const computed = computeBoundedHunkDiffs(args.path, beforeText, content, {
            maxBytes: PATCH_DIFF_META_MAX_BYTES,
          });
          if (computed.diffs.length > 0) diffsByArgs.set(args, computed.diffs);
        }
        return {
          path: files.fs.processPath(target),
          operation: (beforeText !== undefined ? "overwrite" : "create") as "create" | "overwrite",
          totalLines,
        };
      },
      presentCall(args: CreateFileArgs): GenericCallView {
        return {
          card: "generic",
          kind: "edit",
          title: `Create ${args.path}`,
          locations: [{ path: args.path }],
        };
      },
      presentResult(_args: CreateFileArgs, result: ToolResult): DiffResultView | undefined {
        if (result.isError) return undefined;
        const diffs = diffsFromMeta(result.meta);
        if (diffs === undefined) return undefined;
        return { card: "diff", title: "Overwrite file", diffs };
      },
    }),
  );
}

export function applyMoveFileTool(ctx: Context, env: CallEnvironment): void {
  const sandbox = new PatchSandboxController(ctx);

  ctx.tools.register(
    defineTool({
      name: "move_file",
      description:
        "Move or rename an existing regular file. Refuses symbolic links and existing destinations unless overwrite: true.",
      parameters: {
        from: { type: "string", required: true, description: "Existing source file path." },
        to: { type: "string", required: true, description: "Destination file path." },
        overwrite: {
          type: "boolean",
          description: "Allow replacing an existing destination file. Default false.",
        },
        ...sandbox.schemaFields(),
      },
      output: {
        schema: {
          type: "object",
          additionalProperties: false,
          properties: {
            from: { type: "string", required: true },
            to: { type: "string", required: true },
            overwritten: { type: "boolean", required: true },
          },
        },
        render: (_args, value) => {
          const v = value as { from: string; to: string; overwritten: boolean };
          const suffix = v.overwritten ? " (overwrote destination)" : "";
          return [{ type: "text", text: `${v.from} -> ${v.to}: moved${suffix}` }];
        },
      },
      host: "bound",
      isConcurrencySafe: () => false,
      async execute(args: MoveFileArgs, exec) {
        if (args.from.trim().length === 0) {
          throw new ToolArgsError(["from must be a non-empty string"]);
        }
        if (args.to.trim().length === 0) {
          throw new ToolArgsError(["to must be a non-empty string"]);
        }
        const files = await env.files(exec);
        const sandboxPolicy = await files.policy(
          await sandbox.resolvePolicy("move_file", args, exec),
        );
        const [srcTarget, dstTarget] = await Promise.all([
          files.fs.resolve(args.from, files.resolveOptions),
          files.fs.resolve(args.to, files.resolveOptions),
        ]);
        if (srcTarget.targetKey === dstTarget.targetKey) {
          throw new FsError(`cannot move "${srcTarget.displayPath}" to itself`, "FS_SAME_TARGET");
        }
        await rejectSymlinkSource(files.fs, args.from, srcTarget.displayPath, "move", files, exec);
        const sourceVersion = await preflightExistingSource(ctx, files.fs, srcTarget, "move", exec);
        const destCheck = await preflightDestination(
          ctx,
          files.fs,
          dstTarget,
          Boolean(args.overwrite),
          "move",
          exec,
        );
        const moved = await files.fs.moveFile(
          srcTarget,
          dstTarget,
          {
            expectedSource: { version: sourceVersion },
            expectedDestination: destCheck.intent,
          },
          exec.signal,
          sandboxPolicy,
        );
        ctx.emit(
          "fs/observed",
          dstTarget,
          { kind: "present", version: moved.destination.version },
          exec,
        );
        if (!moved.sourceDeleted) {
          throw new FsError(
            `moved "${srcTarget.displayPath}" to "${dstTarget.displayPath}", but failed to remove source: ${moved.sourceFailure.message}`,
            moved.sourceFailure.code,
          );
        }
        ctx.emit("fs/observed", srcTarget, { kind: "absent" }, exec);
        return {
          from: files.fs.processPath(srcTarget),
          to: files.fs.processPath(dstTarget),
          overwritten: destCheck.info !== undefined,
        };
      },
      presentCall(args: MoveFileArgs): GenericCallView {
        return {
          card: "generic",
          kind: "edit",
          title: `Move ${args.from} -> ${args.to}`,
          locations: [{ path: args.from }, { path: args.to }],
        };
      },
    }),
  );
}

export function applyDeleteFileTool(ctx: Context, env: CallEnvironment): void {
  const sandbox = new PatchSandboxController(ctx);

  ctx.tools.register(
    defineTool({
      name: "delete_file",
      description: "Delete an existing regular file. Refuses directories and symbolic links.",
      parameters: {
        path: { type: "string", required: true, description: "File path to delete." },
        ...sandbox.schemaFields(),
      },
      output: {
        schema: {
          type: "object",
          additionalProperties: false,
          properties: {
            path: { type: "string", required: true },
            removedLines: { type: "integer", required: true },
          },
        },
        render: (_args, value) => {
          const v = value as { path: string; removedLines: number };
          return [{ type: "text", text: `${v.path}: deleted (${v.removedLines}L)` }];
        },
      },
      host: "bound",
      isConcurrencySafe: () => false,
      async execute(args: DeleteFileArgs, exec) {
        if (args.path.trim().length === 0) {
          throw new ToolArgsError(["path must be a non-empty string"]);
        }
        const files = await env.files(exec);
        const sandboxPolicy = await files.policy(
          await sandbox.resolvePolicy("delete_file", args, exec),
        );
        const target = await files.fs.resolve(args.path, files.resolveOptions);
        await rejectSymlinkSource(files.fs, args.path, target.displayPath, "delete", files, exec);
        const deleteVersion = await preflightExistingSource(ctx, files.fs, target, "delete", exec);
        const deleted = await files.fs.deleteFile(
          target,
          { version: deleteVersion },
          exec.signal,
          sandboxPolicy,
        );
        ctx.emit("fs/observed", target, { kind: "absent" }, exec);
        const removedLines = deleted.before !== null ? splitLines(deleted.before).length : 0;
        return {
          path: files.fs.processPath(target),
          removedLines,
        };
      },
      presentCall(args: DeleteFileArgs): GenericCallView {
        return {
          card: "generic",
          kind: "edit",
          title: `Delete ${args.path}`,
          locations: [{ path: args.path }],
        };
      },
    }),
  );
}

function normalizeCreateContent(content: string | string[]): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content) || !content.every((line) => typeof line === "string")) {
    throw new ToolArgsError(["content must be a string or array of strings"]);
  }
  return content.length === 0 ? "" : `${content.join("\n")}\n`;
}

function assertNoNul(text: string, displayPath: string): void {
  if (text.includes("\0")) {
    throw new FsError(
      `cannot write "${displayPath}": binary content (contains NUL byte)`,
      "FS_NOT_TEXT",
    );
  }
}

async function rejectSymlinkSource(
  fs: CallFileOperations,
  rawPath: string,
  displayPath: string,
  verb: "delete" | "move",
  files: { readonly cwd: string | undefined },
  exec: ToolExecution,
): Promise<void> {
  const linfo = await fs.lstat(
    rawPath,
    files.cwd === undefined ? {} : { cwd: files.cwd },
    exec.signal,
  );
  if (linfo?.type === "symlink") {
    throw new FsError(
      `cannot ${verb} "${displayPath}": path is a symbolic link — operate on its target path instead`,
      "FS_NOT_REGULAR_FILE",
    );
  }
}

async function preflightExistingSource(
  ctx: Context,
  fs: CallFileOperations,
  target: FsTarget,
  kind: "delete" | "move",
  exec: ToolExecution,
): Promise<FsVersion> {
  const info = await fs.stat(target, exec.signal);
  if (info === undefined) {
    ctx.emit("fs/observed", target, { kind: "absent" }, exec);
    throw new FsError(`cannot ${kind} "${target.displayPath}": file not found`, "FS_NOT_FOUND");
  }
  if (info.type !== "file") {
    throw new FsError(
      `cannot ${kind} "${target.displayPath}": not a regular file`,
      "FS_NOT_REGULAR_FILE",
    );
  }
  const guardEvent = kind === "delete" ? "fs/delete-intent" : "fs/edit-intent";
  const guard = await ctx.waterfall(guardEvent, target, exec, () => undefined);
  if (guard !== undefined && guard.version !== info.version) {
    throw new FsError(
      `cannot ${kind} "${target.displayPath}": file changed since it was read`,
      "FS_STALE_VERSION",
    );
  }
  return guard?.version ?? info.version;
}

async function preflightDestination(
  ctx: Context,
  fs: CallFileOperations,
  destTarget: FsTarget,
  overwrite: boolean,
  verb: "create" | "move",
  exec: ToolExecution,
): Promise<{ info: FsInfo | undefined; intent: FsWriteIntent }> {
  const info = await fs.stat(destTarget, exec.signal);
  if (info !== undefined && info.type !== "file") {
    throw new FsError(
      `cannot ${verb} "${destTarget.displayPath}": not a regular file`,
      "FS_NOT_REGULAR_FILE",
    );
  }
  if (info !== undefined && !overwrite) {
    const hint =
      verb === "create"
        ? " (use patch to modify existing files, or set overwrite: true)"
        : " (set overwrite: true to replace the existing destination)";
    throw new FsError(
      `cannot ${verb} "${destTarget.displayPath}": file already exists${hint}`,
      "FS_ALREADY_EXISTS",
    );
  }
  const writeGuard = await ctx.waterfall("fs/write-intent", destTarget, exec, () => undefined);
  if (writeGuard?.kind === "createIfAbsent" && info !== undefined) {
    throw new FsError(
      `cannot overwrite existing "${destTarget.displayPath}" without reading it first`,
      "FS_NOT_OBSERVED",
    );
  }
  if (
    writeGuard?.kind === "replaceIfVersion" &&
    (info === undefined || info.version !== writeGuard.version)
  ) {
    throw new FsError(
      `cannot write "${destTarget.displayPath}": file changed since it was read`,
      "FS_STALE_VERSION",
    );
  }
  const intent: FsWriteIntent =
    writeGuard ??
    (info !== undefined
      ? { kind: "replaceIfVersion", version: info.version }
      : { kind: "createIfAbsent" });
  return { info, intent };
}
