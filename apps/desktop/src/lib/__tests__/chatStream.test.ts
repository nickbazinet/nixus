import { describe, expect, it } from "vitest";
import type { UIMessageChunk } from "ai";
import {
  isTerminalEvent,
  newChunkState,
  toUiChunks,
  type ActionPreview,
  type ChatStreamEvent,
  type ToolSummary,
} from "@/lib/chatStream";

function run(events: ChatStreamEvent[]): UIMessageChunk[] {
  const state = newChunkState();
  return events.flatMap((event) => toUiChunks(event, state));
}

const SUMMARY: ToolSummary = {
  applied: { category_name: "Groceries", limit: 50 },
  row_count: 12,
  truncated: false,
};

describe("toUiChunks", () => {
  it("opens the message and hands the conversation id over as a transient data part", () => {
    expect(run([{ type: "turn_started", conversation_id: 7 }])).toEqual([
      { type: "start" },
      { type: "data-conversation", data: { conversation_id: 7 }, transient: true },
    ]);
  });

  it("opens one text part for a run of deltas and closes it when the turn finishes", () => {
    expect(
      run([
        { type: "text_delta", text: "You " },
        { type: "text_delta", text: "spent $40." },
        { type: "finished", reason: "completed" },
      ])
    ).toEqual([
      { type: "text-start", id: "text-1" },
      { type: "text-delta", id: "text-1", delta: "You " },
      { type: "text-delta", id: "text-1", delta: "spent $40." },
      { type: "text-end", id: "text-1" },
      { type: "finish" },
    ]);
  });

  it("turns a proposal into a tool part waiting for approval, with the preview as its input", () => {
    const preview: ActionPreview = {
      rows: [
        { field: "merchant", value: { type: "text", value: "Costco" } },
        { field: "amount", value: { type: "cents", value: 4500 } },
      ],
      items: [],
    };

    expect(
      run([
        { type: "text_delta", text: "Here you go." },
        { type: "action_proposed", call_id: "tooluse_1", action_type: "create_expense", preview },
        { type: "finished", reason: "completed" },
      ])
    ).toEqual([
      { type: "text-start", id: "text-1" },
      { type: "text-delta", id: "text-1", delta: "Here you go." },
      { type: "text-end", id: "text-1" },
      {
        type: "tool-input-available",
        toolCallId: "tooluse_1",
        toolName: "create_expense",
        input: preview,
        dynamic: true,
      },
      { type: "tool-approval-request", approvalId: "tooluse_1", toolCallId: "tooluse_1" },
      { type: "finish" },
    ]);
  });

  it("maps a failed lookup onto a tool error rather than an empty result", () => {
    expect(
      run([
        {
          type: "tool_finished",
          call_id: "call_2",
          tool: "query_expenses",
          summary: { applied: {}, row_count: 0, truncated: false },
          is_error: true,
        },
      ])
    ).toEqual([
      { type: "tool-output-error", toolCallId: "call_2", errorText: "error", dynamic: true },
    ]);
  });

  it("turns a saved note into a finished memory part and a transient signal, with no note text", () => {
    expect(
      run([
        { type: "text_delta", text: "Got it." },
        { type: "memory_changed", call_id: "m1", action: "add", scope: "shared" },
        { type: "finished", reason: "completed" },
      ])
    ).toEqual([
      { type: "text-start", id: "text-1" },
      { type: "text-delta", id: "text-1", delta: "Got it." },
      { type: "text-end", id: "text-1" },
      {
        type: "tool-input-available",
        toolCallId: "m1",
        toolName: "memory",
        input: { action: "add", scope: "shared" },
        dynamic: true,
      },
      {
        type: "tool-output-available",
        toolCallId: "m1",
        output: { action: "add", scope: "shared", undone: false },
        dynamic: true,
      },
      { type: "data-memory", data: { call_id: "m1" }, transient: true },
      { type: "finish" },
    ]);
  });

  it("marks a turn that stopped after its last lookup so the note can say so", () => {
    expect(run([{ type: "finished", reason: "lookup_limit" }])).toEqual([
      { type: "finish", messageMetadata: { lookupLimit: true } },
    ]);
  });

  it("maps a tool turn onto a dynamic tool call between two steps, each with its own text part", () => {
    expect(
      run([
        { type: "turn_started", conversation_id: 1 },
        { type: "text_delta", text: "Let me look." },
        { type: "tool_started", call_id: "call_1", tool: "query_expenses" },
        {
          type: "tool_finished",
          call_id: "call_1",
          tool: "query_expenses",
          summary: SUMMARY,
          is_error: false,
        },
        { type: "step_started" },
        { type: "text_delta", text: "12 purchases." },
        { type: "finished", reason: "completed" },
      ])
    ).toEqual([
      { type: "start" },
      { type: "data-conversation", data: { conversation_id: 1 }, transient: true },
      { type: "text-start", id: "text-1" },
      { type: "text-delta", id: "text-1", delta: "Let me look." },
      { type: "text-end", id: "text-1" },
      {
        type: "tool-input-available",
        toolCallId: "call_1",
        toolName: "query_expenses",
        input: {},
        dynamic: true,
      },
      { type: "tool-output-available", toolCallId: "call_1", output: SUMMARY, dynamic: true },
      { type: "finish-step" },
      { type: "start-step" },
      { type: "text-start", id: "text-2" },
      { type: "text-delta", id: "text-2", delta: "12 purchases." },
      { type: "text-end", id: "text-2" },
      { type: "finish" },
    ]);
  });

  it("closes an open text part before a new step starts", () => {
    const chunks = run([{ type: "text_delta", text: "Hi" }, { type: "step_started" }]);

    expect(chunks.map((chunk) => chunk.type)).toEqual([
      "text-start",
      "text-delta",
      "text-end",
      "finish-step",
      "start-step",
    ]);
  });

  it("finishes a stopped turn with the partial text kept and a stopped marker", () => {
    expect(
      run([
        { type: "text_delta", text: "You spe" },
        { type: "finished", reason: "stopped" },
      ])
    ).toEqual([
      { type: "text-start", id: "text-1" },
      { type: "text-delta", id: "text-1", delta: "You spe" },
      { type: "text-end", id: "text-1" },
      { type: "finish", messageMetadata: { stopped: true } },
    ]);
  });

  it("turns a failure after text started into an error chunk that carries the serialized AppError", () => {
    const error = { type: "hosted_ai", code: "quota_exhausted", message: "No requests left" };

    const chunks = run([
      { type: "text_delta", text: "Partial" },
      { type: "failed", error },
    ]);

    expect(chunks.slice(-2)).toEqual([
      { type: "text-end", id: "text-1" },
      { type: "error", errorText: JSON.stringify(error) },
    ]);
  });

  it("treats only finished and failed as the end of a turn", () => {
    expect(isTerminalEvent({ type: "finished", reason: "completed" })).toBe(true);
    expect(isTerminalEvent({ type: "failed", error: {} })).toBe(true);
    expect(isTerminalEvent({ type: "step_started" })).toBe(false);
    expect(isTerminalEvent({ type: "text_delta", text: "x" })).toBe(false);
  });
});
