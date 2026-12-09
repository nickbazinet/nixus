import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { historyToUiMessages, useAgentChat } from "@/hooks/useAgentChat";
import type { ActionPayload } from "@/components/chat/ActionCard";
import type { ChatStreamEvent } from "@/lib/chatStream";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const invokeMock = vi.fn();
const invalidateQueries = vi.fn();

const { FakeChannel } = vi.hoisted(() => ({
  FakeChannel: class {
    onmessage: ((event: unknown) => void) | undefined;
  },
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  Channel: FakeChannel,
}));

vi.mock("@tanstack/react-query", () => ({
  useQueryClient: () => ({ invalidateQueries }),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { message?: string }) =>
      options?.message ? `${key}: ${options.message}` : key,
  }),
}));

const CANCEL_COMMAND = "record_chat_action_cancelled";

const CATEGORY_ACTION: ActionPayload = {
  action: true,
  action_type: "create_budget_category",
  display: { label: "Add Category", details: [{ field: "Category", value: "House" }] },
  params: { category_name: "House", group_name: "Housing" },
};

type Chat = ReturnType<typeof useAgentChat>;

let chat: Chat;

function Harness() {
  chat = useAgentChat({ agentId: "budget-helper" });
  return null;
}

let container: HTMLDivElement;
let root: Root;

/** Calls of one command, so an assertion never depends on the order of unrelated IPC. */
function callsOf(command: string): Record<string, unknown>[] {
  return invokeMock.mock.calls
    .filter((call) => call[0] === command)
    .map((call) => (call[1] ?? {}) as Record<string, unknown>);
}

/** Answers `send_chat_message` the way the backend does: events down the channel, then a result. */
function answerWith(events: ChatStreamEvent[]) {
  invokeMock.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
    if (command !== "send_chat_message") return {};
    const channel = args?.on_event as InstanceType<typeof FakeChannel>;
    for (const event of events) channel.onmessage?.(event);
    return { conversation_id: 7, user_message_id: 1 };
  });
}

const ANSWER: ChatStreamEvent[] = [
  { type: "turn_started", conversation_id: 7 },
  { type: "text_delta", text: "Done " },
  { type: "text_delta", text: "now." },
  { type: "finished", reason: "completed" },
];

async function send(text: string) {
  await act(async () => {
    chat.sendMessage(text);
    await new Promise((resolve) => setTimeout(resolve, 20));
  });
}

function textOf(index: number): string {
  const part = chat.messages[index]?.parts[0];
  return part && part.type === "text" ? part.text : "";
}

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  invokeMock.mockReset();
  invalidateQueries.mockReset();
  invokeMock.mockResolvedValue({});
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root.render(<Harness />);
  });
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  container.remove();
});

describe("useAgentChat sending", () => {
  it("streams the answer into one assistant message and learns the conversation id", async () => {
    answerWith(ANSWER);

    await send("How am I doing?");

    expect(chat.messages.map((m) => m.role)).toEqual(["user", "assistant"]);
    expect(textOf(1)).toBe("Done now.");
    expect(chat.streaming).toBe(false);
    const sent = callsOf("send_chat_message")[0];
    expect(sent.message).toBe("How am I doing?");
    expect(sent.conversation_id).toBeNull();
    expect(typeof sent.turn_id).toBe("string");
  });

  it("refreshes the conversation list once, when the turn opens a new conversation", async () => {
    answerWith(ANSWER);

    await send("How am I doing?");

    expect(invalidateQueries).toHaveBeenCalledTimes(1);
    expect(invalidateQueries).toHaveBeenCalledWith({
      queryKey: ["chat-conversations", "budget-helper"],
    });
  });

  it("sends a follow-up into the conversation the first turn opened", async () => {
    answerWith(ANSWER);
    await send("How am I doing?");
    await send("And last month?");

    expect(callsOf("send_chat_message")[1].conversation_id).toBe(7);
    expect(invalidateQueries).toHaveBeenCalledTimes(1);
  });

  it("narrows a hosted failure and keeps the question in the transcript", async () => {
    answerWith([
      { type: "turn_started", conversation_id: 7 },
      {
        type: "failed",
        error: {
          type: "hosted_ai",
          code: "quota_exhausted",
          message: "No requests left",
          recoverable: true,
        },
      },
    ]);

    await send("How am I doing?");

    expect(chat.chatError?.type).toBe("hosted_ai");
    expect(chat.chatError?.code).toBe("quota_exhausted");
    expect(chat.messages.map((m) => m.role)).toEqual(["user"]);
  });

  /* The attachment was refused before anything was stored, so the question must not stay behind
   * as a turn the conversation never received. */
  it("withdraws the question when the attachment is refused", async () => {
    answerWith([
      {
        type: "failed",
        error: {
          type: "validation",
          message: "That file is empty",
          field: "attachment_empty",
        },
      },
    ]);

    await send("What is in this file?");

    expect(chat.chatError?.type).toBe("attachment");
    expect(chat.chatError?.messageKey).toBe("chat.attachmentEmpty");
    expect(chat.messages).toHaveLength(0);
  });

  it("offers a retry after a failure and re-runs the turn without a new question", async () => {
    answerWith([
      { type: "turn_started", conversation_id: 7 },
      { type: "failed", error: { type: "ai_service", message: "down", recoverable: true } },
    ]);
    await send("How am I doing?");
    expect(chat.chatError?.type).toBe("generic");
    expect(chat.canRetry).toBe(true);

    invokeMock.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      const channel = args?.on_event as InstanceType<typeof FakeChannel> | undefined;
      if (command === "retry_chat_turn") for (const event of ANSWER) channel?.onmessage?.(event);
      return { conversation_id: 7, user_message_id: 1 };
    });
    await act(async () => {
      chat.retry();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });

    expect(callsOf("retry_chat_turn")).toHaveLength(1);
    expect(callsOf("retry_chat_turn")[0].conversation_id).toBe(7);
    expect(callsOf("send_chat_message")).toHaveLength(1);
    expect(chat.chatError).toBeNull();
    expect(chat.messages.map((m) => m.role)).toEqual(["user", "assistant"]);
  });

  it("regenerates through its own command and replaces the last answer", async () => {
    answerWith(ANSWER);
    await send("How am I doing?");
    expect(chat.canRegenerate).toBe(true);

    invokeMock.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      const channel = args?.on_event as InstanceType<typeof FakeChannel> | undefined;
      if (command === "regenerate_chat_turn") {
        channel?.onmessage?.({ type: "turn_started", conversation_id: 7 });
        channel?.onmessage?.({ type: "text_delta", text: "A new answer." });
        channel?.onmessage?.({ type: "finished", reason: "completed" });
      }
      return { conversation_id: 7, user_message_id: 1 };
    });
    await act(async () => {
      chat.regenerate();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });

    expect(callsOf("regenerate_chat_turn")).toHaveLength(1);
    expect(chat.messages).toHaveLength(2);
    expect(textOf(1)).toBe("A new answer.");
  });
});

describe("useAgentChat action cancellation", () => {
  it("records the cancellation through the backend command", async () => {
    await act(async () => {
      await chat.cancelAction("db-1", CATEGORY_ACTION);
    });

    const calls = callsOf(CANCEL_COMMAND);
    expect(calls).toHaveLength(1);
    expect(calls[0].action_type).toBe("create_budget_category");
  });

  /* The persisted note is server-generated. Anything the frontend adds to this payload becomes
   * text the model reads as instruction next turn, so the argument list stays closed. */
  it("sends only the conversation and the action type, never free text", async () => {
    await act(async () => {
      await chat.cancelAction("db-1", CATEGORY_ACTION);
    });

    expect(Object.keys(callsOf(CANCEL_COMMAND)[0]).sort()).toEqual([
      "action_type",
      "conversation_id",
    ]);
  });

  it("cancels against the conversation the send established", async () => {
    answerWith(ANSWER);
    await send("Add House to Housing");

    await act(async () => {
      await chat.cancelAction(chat.messages[1].id, CATEGORY_ACTION);
    });

    expect(callsOf(CANCEL_COMMAND)[0].conversation_id).toBe(7);
  });

  it("marks the card settled so the buttons cannot be pressed twice", async () => {
    answerWith(ANSWER);
    await send("Add House to Housing");
    const cardId = chat.messages[1].id;

    await act(async () => {
      await chat.cancelAction(cardId, CATEGORY_ACTION);
    });

    expect(chat.messages[1].metadata?.actionOutcome).toBe("cancelled");
    expect(textOf(chat.messages.length - 1)).toBe("chat.actionCancelled");
  });

  /* A cancel the user already saw succeed must not silently un-cancel: the card stays handled and
   * the failure is reported, rather than leaving a live card whose cancellation was never stored. */
  it("keeps the card handled and reports the failure when recording fails", async () => {
    answerWith(ANSWER);
    await send("Add House to Housing");
    const cardId = chat.messages[1].id;
    invokeMock.mockRejectedValue({ message: "database is locked" });

    await act(async () => {
      await chat.cancelAction(cardId, CATEGORY_ACTION);
    });

    expect(chat.messages[1].metadata?.actionOutcome).toBe("cancelled");
    expect(textOf(chat.messages.length - 1)).toContain("database is locked");
  });
});

describe("useAgentChat action confirmation", () => {
  it("refreshes budget group and category reads after a category is created", async () => {
    invokeMock.mockResolvedValue({ message: "Done. House added to Housing." });

    await act(async () => {
      await chat.confirmAction("db-1", CATEGORY_ACTION);
    });

    const invalidated = invalidateQueries.mock.calls.map(
      (call) => (call[0] as { queryKey: string[] }).queryKey[0]
    );
    expect(invalidated).toEqual(
      expect.arrayContaining([
        "budget-groups",
        "budget-categories",
        "all-budget-categories",
        "budget-status",
        "budget-summary",
      ])
    );
  });
});

describe("historyToUiMessages", () => {
  const CARD =
    '```action\n{"action":true,"action_type":"create_budget_category","display":{"label":"Add","details":[]},"params":{"category_name":"House","group_name":"Housing"}}\n```';

  it("keys each stored row by its id and settles a card the next row answered", () => {
    const messages = historyToUiMessages([
      { id: 1, role: "user", content: "Add House" },
      { id: 2, role: "assistant", content: CARD },
      { id: 3, role: "assistant", content: "Done. House added." },
    ]);

    expect(messages.map((m) => m.id)).toEqual(["db-1", "db-2", "db-3"]);
    expect(messages[1].metadata?.actionOutcome).toBe("confirmed");
    expect(messages[2].metadata?.actionOutcome).toBeUndefined();
  });

  it("rebuilds a stored tool step ahead of the answer it led to", () => {
    const summary = { applied: { category_name: "Groceries" }, row_count: 12, truncated: false };

    const [, answer] = historyToUiMessages([
      { id: 1, role: "user", content: "Groceries?" },
      { id: 4, role: "assistant", content: "12 purchases.", tool_steps: [{ tool: "query_expenses", summary }] },
    ]);

    expect(answer.parts.map((part) => part.type)).toEqual(["dynamic-tool", "text"]);
    expect(answer.parts[0]).toMatchObject({
      toolName: "query_expenses",
      state: "output-available",
      output: summary,
    });
  });

  it("leaves the newest card live", () => {
    const messages = historyToUiMessages([
      { id: 1, role: "user", content: "Add House" },
      { id: 2, role: "assistant", content: CARD },
    ]);

    expect(messages[1].metadata?.actionOutcome).toBeUndefined();
  });
});
