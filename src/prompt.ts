import type { Context } from "@deepseek-ai/cordis";
import type { AssembleContext, PromptPresentation } from "@deepseek-ai/dsh-system-prompt";

export type PromptMode = "ptc" | "standard" | "any";
export type PromptRole = "root" | "subagent" | "any";

export type PromptGuideConfig = string | { ptc?: string; standard?: string };

export interface ModelPromptRule {
  id?: string;
  enabled?: boolean;
  /** Case-insensitive regex string matched against active model id. */
  model?: string;
  /** Case-insensitive regex string matched against active provider id. */
  provider?: string;
  /** Scope to "ptc", "standard", or "any" (default "any"). */
  mode?: PromptMode;
  /** Scope to "root", "subagent", or "any" (default "any"). */
  role?: PromptRole;
  text: string;
}

export interface NormalizedModelRule {
  id: string;
  modelRe: RegExp | null;
  providerRe: RegExp | null;
  mode: PromptMode;
  role: PromptRole;
  text: string;
}

export interface AssemblyMeta {
  provider: string;
  model: string;
  mode: "ptc" | "standard";
  role: "root" | "subagent";
}

export interface PromptGuidanceConfig {
  promptGuide?: PromptGuideConfig;
  modelGuidance?: boolean;
  modelRules?: ModelPromptRule[];
}

interface PromptContextFields {
  modelSelection?: { provider?: unknown; model?: unknown };
  agent?: { options?: { provider?: unknown; model?: unknown } };
  session?: { header?: { delegationDepth?: number; origin?: string } };
}

const WORKFLOW_SECTION_NAME = "ptc-kit:workflow-guide";
const MODEL_GUIDANCE_SECTION_NAME = "ptc-kit:model-guidance";

function compilePattern(pattern: string | undefined, field: string): RegExp | null {
  if (pattern === undefined || pattern.length === 0) return null;
  try {
    return new RegExp(pattern, "i");
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    throw new TypeError(`dsh-ptc-kit: modelRules[].${field} invalid regex: ${msg}`);
  }
}

export function normalizeRules(rawRules: readonly ModelPromptRule[]): NormalizedModelRule[] {
  const out: NormalizedModelRule[] = [];
  for (let i = 0; i < rawRules.length; i++) {
    const r = rawRules[i];
    if (r === undefined || r.enabled === false || r.text.trim().length === 0) continue;
    out.push({
      id: r.id !== undefined && r.id.trim().length > 0 ? r.id.trim() : `rule-${i + 1}`,
      modelRe: compilePattern(r.model, "model"),
      providerRe: compilePattern(r.provider, "provider"),
      mode: r.mode === "ptc" || r.mode === "standard" ? r.mode : "any",
      role: r.role === "root" || r.role === "subagent" ? r.role : "any",
      text: r.text.trim(),
    });
  }
  return out;
}

export function resolvePromptGuide(
  guide: PromptGuideConfig | undefined,
  mode: "ptc" | "standard",
): string {
  if (typeof guide === "string") return guide.trim();
  if (guide !== undefined && typeof guide === "object") {
    const raw = mode === "ptc" ? guide.ptc : guide.standard;
    return typeof raw === "string" ? raw.trim() : "";
  }
  return "";
}

function hasConfiguredGuide(guide: PromptGuideConfig | undefined): boolean {
  return (
    resolvePromptGuide(guide, "ptc").length > 0 || resolvePromptGuide(guide, "standard").length > 0
  );
}

export function detectAssemblyMeta(
  assembly: PromptPresentation,
  assembleCtx: AssembleContext,
): AssemblyMeta {
  const ext = assembleCtx as PromptContextFields;
  const sel = ext.modelSelection;
  const provider = String(
    sel?.provider ?? assembly.variables.provider ?? ext.agent?.options?.provider ?? "",
  );
  const model = String(sel?.model ?? assembly.variables.model ?? ext.agent?.options?.model ?? "");
  const isPtc = assembly.sections.some(
    (s) => s.name === "tools:ptc-only" && s.text.trim().length > 0,
  );
  const mode = isPtc ? "ptc" : "standard";
  const header = ext.session?.header;
  const depth = header?.delegationDepth ?? 0;
  const origin = header?.origin;
  const role = origin === "subagent" || depth > 0 ? "subagent" : "root";
  return { provider, model, mode, role };
}

export function resolveModelGuidance(
  rules: readonly NormalizedModelRule[],
  meta: AssemblyMeta,
): string {
  if (!meta.model && !meta.provider) return "";
  const matched: string[] = [];
  for (const rule of rules) {
    if (rule.modelRe !== null && !rule.modelRe.test(meta.model)) continue;
    if (rule.providerRe !== null && !rule.providerRe.test(meta.provider)) continue;
    if (rule.mode !== "any" && rule.mode !== meta.mode) continue;
    if (rule.role !== "any" && rule.role !== meta.role) continue;
    matched.push(rule.text);
  }
  if (matched.length === 0) return "";
  return `## Model-Specific Guidance\n\n${matched.join("\n\n")}`;
}

export function applyPromptGuidance(ctx: Context, config: PromptGuidanceConfig): void {
  const emitWorkflow = hasConfiguredGuide(config.promptGuide);
  const emitModel = config.modelGuidance !== false;
  const rules = emitModel ? normalizeRules(config.modelRules ?? []) : [];
  if (!emitWorkflow && rules.length === 0) return;

  const baseOrder = ctx.systemPrompt.getSectionOrder("TOOLS_SDK");
  const workflowOrder = baseOrder + 100;
  const modelOrder = baseOrder + 200;

  ctx.on("system-prompt/assemble", async (assembly, assembleCtx, next) => {
    const meta = detectAssemblyMeta(assembly, assembleCtx);
    const sections = assembly.sections.filter(
      (s) => s.name !== WORKFLOW_SECTION_NAME && s.name !== MODEL_GUIDANCE_SECTION_NAME,
    );
    if (emitWorkflow) {
      const guideText = resolvePromptGuide(config.promptGuide, meta.mode);
      if (guideText.length > 0) {
        sections.push({
          name: WORKFLOW_SECTION_NAME,
          order: workflowOrder,
          text: guideText,
          interpolate: false,
        });
      }
    }
    if (rules.length > 0) {
      const guidance = resolveModelGuidance(rules, meta);
      if (guidance.length > 0) {
        sections.push({
          name: MODEL_GUIDANCE_SECTION_NAME,
          order: modelOrder,
          text: guidance,
          interpolate: false,
        });
      }
    }
    assembly.sections = sections;
    return next();
  });
}
