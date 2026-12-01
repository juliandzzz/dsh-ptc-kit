import type { Context } from "@deepseek-ai/cordis";
import z from "@deepseek-ai/schemastery";
import type {} from "@deepseek-ai/dsh-fs";
import type {} from "@deepseek-ai/dsh-shell";
import type {} from "@deepseek-ai/dsh-system-prompt";
import type {} from "@deepseek-ai/dsh-tools";
import type {} from "@deepseek-ai/dsh-working-directory";
import { applyCheckTool } from "./check.js";
import { applyGlobTool } from "./glob.js";
import { applyGrepTool } from "./grep.js";
import { resolveKitBinary } from "./kit.js";
import { applyOutlineTool } from "./outline.js";
import { applyPatchTool } from "./patch.js";
import { applyReadTool } from "./read.js";
import { applyPromptGuidance } from "./prompt.js";
import type { ModelPromptRule, PromptGuideConfig } from "./prompt.js";
import { applyOutputBudget, resolveOutputBudgetConfig } from "./output-budget.js";
import type { OutputBudgetConfig } from "./output-budget.js";

export const name = "dsh-ptc-kit";
export const inject = ["tools", "fs", "shell", "workingDirectory"] as const;

export interface Config {
  /** Register hashed `read` tool. Defaults to true. */
  read?: boolean;
  /** Register `.gitignore`-aware path-relative `glob` tool. Defaults to true. */
  glob?: boolean;
  /** Register single-pass hashed `grep` tool. Defaults to true. */
  grep?: boolean;
  /** Register 55-language `outline` tool. Defaults to true. */
  outline?: boolean;
  /** Register atomic symbol/hash `patch` tool. Defaults to true. */
  patch?: boolean;
  /** Register concurrent bounded `check` tool. Defaults to true. */
  check?: boolean;
  /** Explicit path to the `ptc-kit` Rust binary; auto-detected when omitted. */
  binaryPath?: string;
  /** Default max paths returned by `glob` (0 = unlimited). Defaults to 2000. */
  defaultMaxGlobResults?: number;
  /** Default max matches returned by `grep` (0 = unlimited). Defaults to 500. */
  defaultMaxGrepMatches?: number;
  /** Optional workflow guide markdown injected after TOOLS_SDK (string or `{ ptc?, standard? }`; omitted injects nothing). */
  promptGuide?: PromptGuideConfig;
  /** Inject configured model-scoped guidance rules into system prompt. Defaults to true. */
  modelGuidance?: boolean;
  /** Model-scoped guidance rules (configured in cordis.patch.yml; defaults to []). */
  modelRules?: ModelPromptRule[];
  /** Structure-aware output budgeting & spill recovery for PTC (`run_code`). Defaults to true. */
  outputBudget?: boolean | OutputBudgetConfig;
}

export const Config: z<Config> = z.object({
  read: z.boolean().default(true),
  glob: z.boolean().default(true),
  grep: z.boolean().default(true),
  outline: z.boolean().default(true),
  patch: z.boolean().default(true),
  check: z.boolean().default(true),
  binaryPath: z.string(),
  defaultMaxGlobResults: z.number().default(2000),
  defaultMaxGrepMatches: z.number().default(500),
  promptGuide: z.union([z.string(), z.object({ ptc: z.string(), standard: z.string() })]),
  modelGuidance: z.boolean().default(true),
  modelRules: z
    .array(
      z.object({
        id: z.string(),
        enabled: z.boolean(),
        model: z.string(),
        provider: z.string(),
        mode: z.union(["ptc", "standard", "any"]),
        role: z.union(["root", "subagent", "any"]),
        text: z.string().required(),
      }),
    )
    .default([]),
  outputBudget: z
    .union([
      z.boolean(),
      z.object({
        enabled: z.boolean(),
        maxBytes: z.number(),
        dispatchLogMaxBytes: z.number(),
      }),
    ])
    .default(true),
});

export function apply(ctx: Context, config: Config): void {
  const binary = resolveKitBinary(config.binaryPath);
  const maxGlob = config.defaultMaxGlobResults ?? 2000;
  const maxGrep = config.defaultMaxGrepMatches ?? 500;
  if (config.read !== false) applyReadTool(ctx, binary);
  if (config.glob !== false) applyGlobTool(ctx, binary, maxGlob);
  if (config.grep !== false) applyGrepTool(ctx, binary, maxGrep);
  if (config.outline !== false) applyOutlineTool(ctx, binary);
  if (config.patch !== false) applyPatchTool(ctx, binary);
  if (config.check !== false) applyCheckTool(ctx, binary);
  if (typeof ctx.on === "function") {
    applyOutputBudget(ctx, resolveOutputBudgetConfig(config.outputBudget));
  }
  if (typeof ctx.inject === "function") {
    ctx.inject(["systemPrompt"], (promptCtx) => {
      applyPromptGuidance(promptCtx, config);
    });
  }
}

export { resolveKitBinary, lineHash, splitLines } from "./kit.js";
export {
  applyPromptGuidance,
  detectAssemblyMeta,
  normalizeRules,
  resolveModelGuidance,
  resolvePromptGuide,
} from "./prompt.js";
export type {
  AssemblyMeta,
  ModelPromptRule,
  NormalizedModelRule,
  PromptGuideConfig,
  PromptMode,
  PromptRole,
} from "./prompt.js";
export {
  DEFAULT_DISPATCH_LOG_MAX_BYTES,
  DEFAULT_PTC_MAX_BYTES,
  applyOutputBudget,
  resolveOutputBudgetConfig,
} from "./output-budget.js";
export type { OutputBudgetConfig, ResolvedOutputBudget } from "./output-budget.js";
