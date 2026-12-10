import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MemoryNote } from "@/components/chat/MemoryNote";
import { memoryPart, type MemoryAction, type MemoryScope } from "@/lib/chatMemory";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

let container: HTMLDivElement;
let root: Root;

function show(
  action: MemoryAction,
  scope: MemoryScope,
  undone: boolean,
  onUndo?: (callId: string) => Promise<void>
) {
  act(() => root.render(<MemoryNote part={memoryPart("m1", action, scope, undone)} onUndo={onUndo} />));
}

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("MemoryNote", () => {
  it.each([
    ["add", "agent", "chat.memory.added"],
    ["add", "shared", "chat.memory.addedShared"],
    ["update", "shared", "chat.memory.updated"],
    ["delete", "agent", "chat.memory.deleted"],
  ] as const)("words a %s in the %s scope as %s", (action, scope, key) => {
    show(action, scope, false, vi.fn());

    expect(container.textContent).toContain(key);
    expect(container.querySelector('[data-testid="memory-undo"]')).not.toBeNull();
  });

  it("keeps what happened and the Undo out of sight until the icon is hovered or focused", () => {
    show("add", "agent", false, vi.fn());

    const icon = container.querySelector('[data-testid="memory-icon"]');
    expect(icon?.getAttribute("aria-label")).toBe("chat.memory.added");
    const reveal = container.querySelector('[data-testid="memory-undo"]')?.parentElement;
    expect(reveal?.className).toContain("hidden");
    expect(reveal?.className).toContain("group-hover/memory:inline-flex");
    expect(reveal?.className).toContain("group-focus-within/memory:inline-flex");
  });

  it("undoes by the call id alone and says when it could not", async () => {
    const onUndo = vi.fn().mockRejectedValue(new Error("gone"));
    show("add", "agent", false, onUndo);

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="memory-undo"]')?.click();
    });

    expect(onUndo).toHaveBeenCalledWith("m1");
    expect(container.querySelector('[data-testid="memory-undo-failed"]')).not.toBeNull();
  });

  it("shows an undone change with no Undo, and nothing when it has no Undo to offer", () => {
    show("add", "agent", true, vi.fn());
    expect(container.textContent).toContain("chat.memory.undone");
    expect(container.querySelector('[data-testid="memory-undo"]')).toBeNull();

    show("add", "agent", false);
    expect(container.querySelector('[data-testid="memory-undo"]')).toBeNull();
  });
});
