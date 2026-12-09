import type { DynamicToolUIPart } from "ai";
import type { ActionPreview, ProposalState } from "@/lib/chatStream";

export type DynamicToolPart = DynamicToolUIPart;

/**
 * A proposal as a tool part, in the state its outcome stands for. A pending one waits in
 * `approval-requested` with its preview as input; the others are what the user's answer, or the
 * stored result, left it as.
 */
export function proposalPart(
  callId: string,
  actionType: string,
  preview: ActionPreview | null,
  state: ProposalState
): DynamicToolPart {
  const base = {
    type: "dynamic-tool" as const,
    toolName: actionType,
    toolCallId: callId,
    input: preview,
  };
  switch (state) {
    case "pending":
      return { ...base, state: "approval-requested", approval: { id: callId } };
    case "confirmed":
      return {
        ...base,
        state: "output-available",
        output: {},
        approval: { id: callId, approved: true },
      };
    case "cancelled":
      return { ...base, state: "output-denied", approval: { id: callId, approved: false } };
    case "failed":
      return { ...base, state: "output-error", errorText: "failed" };
  }
}
