import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  addedByMembersCents,
  expensesForFilter,
  memberSpendFilterKey,
  parseMemberSpendFilter,
  spentCentsOf,
  statusesForFilter,
} from "@/components/budget/memberSpend";
import {
  FromMemberChip,
  PersonalCardCell,
} from "@/components/household/FromMemberChip";
import type { BudgetCategoryStatus, Expense } from "@/lib/types";
import en from "@/locales/en.json";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const EN = en as Record<string, string>;

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) => {
      const template = EN[key] ?? key;
      if (!options) return template;
      return template.replace(/\{\{(\w+)\}\}/g, (_match, name: string) =>
        String(options[name] ?? "")
      );
    },
    i18n: { language: "en" },
  }),
}));

function expense(over: Partial<Expense>): Expense {
  return {
    id: 1,
    merchant: "Costco",
    amount_cents: 1_000,
    budget_category_id: 10,
    account_id: null,
    date: "2026-12-02",
    source: "manual",
    created_at: "2026-12-02T00:00:00Z",
    ...over,
  };
}

function status(over: Partial<BudgetCategoryStatus>): BudgetCategoryStatus {
  return {
    id: 10,
    group_id: 1,
    name: "Groceries",
    target_cents: 80_000,
    spent_cents: 0,
    is_deleted: false,
    project_id: null,
    ...over,
  };
}

// The mockup's Groceries month: one row Émilie added from her card, one the member added from
// theirs, and one paid from the joint Visa.
const COSTCO = expense({ id: 1, amount_cents: 12_884 });
const IGA = expense({ id: 2, merchant: "IGA #8123", amount_cents: 9_712 });
const METRO = expense({
  id: 3,
  merchant: "Metro Plus",
  amount_cents: 18_640,
  account_id: 7,
});
const BY_CATEGORY = { 10: [COSTCO, IGA, METRO] };
const ADDED_BY = new Map([
  [1, "sub-partner"],
  [2, "sub-me"],
]);

describe("member-added spending in the household budget (39.3)", () => {
  it("counts what the members added, whatever segment is on screen", () => {
    expect(addedByMembersCents([COSTCO, IGA, METRO], ADDED_BY)).toBe(22_596);
    expect(addedByMembersCents([METRO], ADDED_BY)).toBe(0);
  });

  it("recomputes rows and totals for the selected segment", () => {
    const everyone = expensesForFilter(BY_CATEGORY, ADDED_BY, "everyone");
    expect(everyone).toBe(BY_CATEGORY);
    expect(spentCentsOf(statusesForFilter([status({})], everyone, "everyone"))).toBe(0);

    const joint = expensesForFilter(BY_CATEGORY, ADDED_BY, "joint");
    expect(joint[10].map((row) => row.merchant)).toEqual(["Metro Plus"]);
    expect(spentCentsOf(statusesForFilter([status({})], joint, "joint"))).toBe(18_640);

    const members = expensesForFilter(BY_CATEGORY, ADDED_BY, "members");
    expect(members[10].map((row) => row.merchant)).toEqual(["Costco", "IGA #8123"]);
    const restated = statusesForFilter([status({})], members, "members");
    expect(restated[0].spent_cents).toBe(22_596);
    // The plan is not a segment of itself: only what was SPENT is narrowed.
    expect(restated[0].target_cents).toBe(80_000);
  });

  it("keeps a savings line's set-aside out of the member segment", () => {
    const linked = [status({ id: 20, project_id: 3, spent_cents: 25_000 })];

    expect(statusesForFilter(linked, {}, "joint")[0].spent_cents).toBe(25_000);
    expect(statusesForFilter(linked, {}, "members")[0].spent_cents).toBe(0);
  });

  it("remembers the choice per household and ignores a value it does not know", () => {
    expect(memberSpendFilterKey("hh-1")).not.toBe(memberSpendFilterKey("hh-2"));
    expect(parseMemberSpendFilter("members")).toBe("members");
    expect(parseMemberSpendFilter("whatever")).toBe("everyone");
    expect(parseMemberSpendFilter(null)).toBe("everyone");
  });
});

describe("the From <Name> cue", () => {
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
  });

  it("names the member, says 'you' for my own row, and never guesses a name", () => {
    act(() => root.render(<FromMemberChip name="Émilie" isMine={false} />));
    expect(container.textContent).toContain("From Émilie");
    expect(
      container.querySelector('[data-testid="from-member-avatar"]')?.textContent
    ).toBe("É");

    act(() => root.render(<FromMemberChip name="Nicolas" isMine={true} />));
    expect(container.textContent).toContain("From you");

    act(() => root.render(<FromMemberChip name={null} isMine={false} />));
    expect(container.textContent).toContain("From a member");
  });

  it("says which personal card paid, where an account would be", () => {
    act(() => root.render(<PersonalCardCell name="Émilie" isMine={false} />));
    expect(container.textContent).toBe("Émilie’s personal card");

    act(() => root.render(<PersonalCardCell name="Nicolas" isMine={true} />));
    expect(container.textContent).toBe("Your personal card");
  });
});
