import type { Context } from "@deepseek-ai/cordis";
import { ToolArgsError } from "@deepseek-ai/dsh-tools";
import type { ToolExecution } from "@deepseek-ai/dsh-tools";
import {
  ESCALATION_TARGETS,
  approveEscalation,
  sandboxPermissionsDescription,
  validateEscalationArgs,
} from "@deepseek-ai/dsh-sandbox";
import type { SandboxExecutionPolicy, SandboxMode } from "@deepseek-ai/dsh-sandbox";
import type { SandboxPolicyService } from "@deepseek-ai/dsh-sandbox-policy";
import type {} from "@deepseek-ai/dsh-fs";
import type {} from "@deepseek-ai/dsh-user-approval";

export interface FsEscalationArgs {
  sandbox_permissions?: string;
  justification?: string;
}

export class PatchSandboxController {
  private readonly escalationModes: readonly SandboxMode[];
  private readonly policy: SandboxPolicyService | undefined;

  constructor(private readonly ctx: Context) {
    const defaultMode = ctx.fs.sandboxMode;
    this.escalationModes = defaultMode === undefined ? [] : ESCALATION_TARGETS;
    this.policy = defaultMode === undefined ? undefined : ctx.get("sandboxPolicy");
  }

  schemaFields() {
    if (this.escalationModes.length === 0) return {};
    return {
      sandbox_permissions: {
        type: "string" as const,
        enum: [...this.escalationModes],
        description: sandboxPermissionsDescription("operation"),
      },
      justification: {
        type: "string" as const,
        description:
          "Required with sandbox_permissions: one sentence explaining why this file operation needs wider access.",
      },
    };
  }

  async resolvePolicy(
    toolName: string,
    args: FsEscalationArgs,
    exec: ToolExecution,
  ): Promise<SandboxExecutionPolicy | undefined> {
    if (
      this.escalationModes.length === 0 &&
      (args.sandbox_permissions !== undefined || (args.justification ?? "").trim() !== "")
    ) {
      throw new ToolArgsError([
        "sandbox_permissions and justification are not available when no confining filesystem is mounted",
      ]);
    }
    const standingPolicy = this.policy?.resolve(exec.agent ? { session: exec.agent.session } : {});
    if (args.sandbox_permissions !== undefined && args.sandbox_permissions === standingPolicy?.mode)
      return standingPolicy;
    const justification =
      args.sandbox_permissions === undefined && args.justification?.trim() === ""
        ? undefined
        : args.justification;
    validateEscalationArgs(args.sandbox_permissions, justification);
    if (args.sandbox_permissions === undefined || args.justification === undefined) {
      return standingPolicy;
    }
    const policy = standingPolicy as SandboxExecutionPolicy;
    const approvedMode = await approveEscalation(
      {
        requestedMode: args.sandbox_permissions,
        justification: args.justification,
        effectiveMode: policy.mode,
        subject: "operation",
      },
      {
        approver: this.ctx.get("approval"),
        agent: exec.agent,
        callId: exec.callId,
        toolName,
        signal: exec.signal,
      },
    );
    return { ...policy, mode: approvedMode };
  }
}
