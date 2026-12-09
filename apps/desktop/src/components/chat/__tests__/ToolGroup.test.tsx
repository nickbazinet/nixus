import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DynamicToolUIPart } from "ai";
import { ToolGroup } from "@/components/chat/ToolGroup";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { count?: number; defaultValue?: string }) =>
      options?.count !== undefined ? `${key}=${options.count}` : (options?.defaultValue ?? key),
    i18n: { language: "en" },
  }),
}));

const SUMMARY = { applied: { category_name: "Groceries", sort: "date_desc" }, row_count: 8, truncated: false };

function lookup(id: string, state: DynamicToolUIPart["state"]): DynamicToolUIPart {
  const base = { type: "dynamic-tool" as const, toolName: "query_expenses", toolCallId: id, input: {} };
  if (state === "output-available") return { ...base, state, output: SUMMARY };
  if (state === "output-error") return { ...base, state, errorText: "error" };
  return { ...base, state: "input-available" };
}

let container: HTMLDivElement;
let root: Root;

function show(parts: DynamicToolUIPart[]) {
  act(() => root.render(<ToolGroup parts={parts} />));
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

describe("ToolGroup", () => {
  it("collapses several lookups to one line with a count", () => {
    show([lookup("a", "output-available"), lookup("b", "output-available"), lookup("c", "output-available")]);

    expect(container.querySelectorAll('[data-testid="tool-group"]')).toHaveLength(1);
    expect(container.textContent).toContain("chat.tool.queryExpenses.done · chat.tool.group.count=3");
  });

  it("says which of them did not work", () => {
    show([lookup("a", "output-available"), lookup("b", "output-error")]);

    expect(container.textContent).toContain("chat.tool.group.failed=1");
  });

  it("shows only the running sentence while a lookup is still going", () => {
    show([lookup("a", "output-available"), lookup("b", "input-available")]);

    expect(container.textContent).toContain("chat.tool.queryExpenses.running");
    expect(container.textContent).not.toContain("chat.tool.group.count");
  });

  it("keeps each lookup's detail in the list, without the sort order", () => {
    show([lookup("a", "output-available")]);
    act(() => container.querySelector("button")?.click());

    const text = container.textContent ?? "";
    expect(text).toContain("Groceries");
    expect(text).not.toContain("chat.tool.sort");
  });
});
