import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AddToHouseholdBudgetDialog } from "@/components/household/AddToHouseholdBudgetDialog";
import type { HouseholdCategory } from "@/hooks/useHouseholdBudget";
import type { Expense } from "@/lib/types";
import en from "@/locales/en.json";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const EN = en as Record<string, string>;

function translate(key: string, vars?: Record<string, unknown>): string {
  const template = EN[key] ?? key;
  if (vars === undefined) return template;

  return template.replace(/\{\{(\w+)\}\}/g, (_match, name: string) =>
    String(vars[name] ?? "")
  );
}

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, vars?: Record<string, unknown>) => translate(key, vars),
    i18n: { language: "en" },
  }),
}));

const CATEGORIES: HouseholdCategory[] = [
  { name: "Groceries", group_name: "Food", identity: "cat-groceries" },
  { name: "Restaurants", group_name: "Food", identity: null },
];

vi.mock("@/hooks/useHouseholdBudget", async () => {
  const actual = await vi.importActual<typeof import("@/hooks/useHouseholdBudget")>(
    "@/hooks/useHouseholdBudget"
  );

  return { ...actual, useHouseholdCategories: () => ({ data: CATEGORIES }) };
});

const EXPENSE: Expense = {
  id: 7,
  merchant: "IGA #8123",
  amount_cents: 9712,
  budget_category_id: 3,
  account_id: null,
  date: "2026-12-01",
  source: "manual",
  created_at: "2026-12-01T00:00:00Z",
};

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.clearAllMocks();
});

function renderDialog(
  over: Partial<Parameters<typeof AddToHouseholdBudgetDialog>[0]> = {}
) {
  const onConfirm = vi.fn();
  act(() => {
    root.render(
      <QueryClientProvider client={new QueryClient()}>
        <AddToHouseholdBudgetDialog
          open
          onOpenChange={vi.fn()}
          expenses={[EXPENSE]}
          personalCategoryName="groceries"
          householdName="Our home"
          partnerName="Émilie"
          pending={false}
          onConfirm={onConfirm}
          {...over}
        />
      </QueryClientProvider>
    );
  });

  return { onConfirm };
}

function find(testid: string): HTMLElement | null {
  return document.body.querySelector(`[data-testid="${testid}"]`);
}

describe("AddToHouseholdBudgetDialog (mockup 09-p-transactions)", () => {
  /** AC 1: the summary, the picker pre-selected by the case-insensitive name match with its
   * `Same name` chip, the three facts and the offline note. */
  it("shows the dialog's four parts and pre-selects the same-named household category", () => {
    renderDialog();

    expect(find("add-to-household-summary")?.textContent).toContain("IGA #8123");
    expect(find("same-name-chip")?.textContent).toBe(EN["household.assignSameName"]);
    expect(find("household-category-select")?.textContent).toContain("Groceries");
    // Mockup `09-p-transactions` puts the chip beside the selected value, inside the control: it
    // is a claim about THAT category, so it has to move with it.
    expect(
      find("household-category-select")?.querySelector(
        "[data-testid='same-name-chip']"
      )
    ).not.toBeNull();
    // The footer sits inside the panel beside the offline note, not as a bar bled past its
    // padding (the overhang of the pre-fix layout).
    const footer = document.body.querySelector("[data-slot='dialog-footer']");
    expect(footer?.className).not.toMatch(/-mb-card-pad/);
    expect(footer?.textContent).toContain(EN["household.assignOfflineNote"]);

    const body = document.body.textContent ?? "";
    expect(body).toContain("sees it as");
    expect(body).toContain(EN["household.assignFactNoAccountTitle"]);
    expect(body).toContain(EN["household.assignFactLinkedTitle"]);
    expect(body).toContain(EN["household.assignOfflineNote"]);
  });

  /** AC 2's input: confirming hands back the CHOSEN household category with its uuid, so the
   * delivered message can name the category by identity and not by name alone. */
  it("confirms with the chosen household category, uuid included", () => {
    const { onConfirm } = renderDialog();

    act(() => {
      find("confirm-add-to-household")?.click();
    });

    expect(onConfirm).toHaveBeenCalledWith(CATEGORIES[0]);
  });

  /** No match, no claim: a personal category no household category is named after gets no chip. */
  it("shows no Same name chip when the names differ", () => {
    renderDialog({ personalCategoryName: "Pharmacy" });

    expect(find("same-name-chip")).toBeNull();
  });
});
