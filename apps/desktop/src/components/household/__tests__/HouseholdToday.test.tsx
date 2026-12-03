import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HouseholdToday } from "@/components/household/HouseholdToday";
import { ValuesVisibilityProvider } from "@/contexts/ValuesVisibilityContext";
import type { HouseholdStatus } from "@/hooks/useHousehold";
import type { HouseholdFeedEntry } from "@/hooks/useHouseholdToday";
import en from "@/locales/en.json";

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: async () => () => {},
}));

vi.mock("@tanstack/react-router", () => ({
  useRouterState: ({ select }: { select: (state: unknown) => unknown }) =>
    select({ location: { pathname: "/", search: {} } }),
  Link: ({
    to,
    children,
    ...rest
  }: { to: string; children?: unknown } & Record<string, unknown>) => (
    <a href={to} {...rest}>
      {children as never}
    </a>
  ),
}));

// The period comes from the router's search params, which no component test mounts.
vi.mock("@/hooks/usePeriod", () => ({
  usePeriod: () => ({ year: 2026, month: 12, setPeriod: () => {} }),
}));

const EN = en as Record<string, string>;

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, vars?: Record<string, unknown>) => {
      const count = vars?.count;
      const plural =
        typeof count === "number"
          ? EN[`${key}_${count === 1 ? "one" : "other"}`]
          : undefined;
      return (plural ?? EN[key] ?? key).replace(
        /\{\{(\w+)\}\}/g,
        (_match: string, name: string) => String(vars?.[name] ?? ""),
      );
    },
    i18n: { language: "en" },
  }),
}));

const HOUSEHOLD_DATASET = "hh-ds";
const ME = "sub-me";
const PARTNER = "sub-emilie";

function status(): HouseholdStatus {
  return {
    household_id: "hh-1",
    household_name: "Our home",
    member_status: "active",
    dataset_id: HOUSEHOLD_DATASET,
    read_only: false,
    access: null,
    grace_ends_at: null,
    partner: { display_name: "Émilie", status: "active", grace_ends_at: null },
    eligible: true,
    sync_ready: true,
    departure: null,
  };
}

function expenseEntry(over: Partial<HouseholdFeedEntry> = {}): HouseholdFeedEntry {
  return {
    kind: "expense",
    row_id: 7,
    member_sub: PARTNER,
    action: "added",
    entity: "Costco",
    detail: "Groceries",
    amount_cents: 12_884,
    from_member_sub: PARTNER,
    changed_at: sqliteAgo(2 * 3600),
    ...over,
  };
}

/** SQLite's own `datetime('now')` spelling, `seconds` in the past — what the feed carries. */
function sqliteAgo(seconds: number): string {
  return new Date(Date.now() - seconds * 1000)
    .toISOString()
    .replace("T", " ")
    .slice(0, 19);
}

describe("HouseholdToday (story 40.1)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let client: QueryClient;
  let backend: {
    since: string | null;
    entries: HouseholdFeedEntry[];
  };

  beforeEach(() => {
    globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    invokeMock.mockReset();
    backend = { since: sqliteAgo(86_400), entries: [expenseEntry()] };

    invokeMock.mockImplementation((command: string) => {
      switch (command) {
        case "household_status":
          return Promise.resolve(status());
        case "get_active_dataset_id":
          return Promise.resolve(HOUSEHOLD_DATASET);
        case "household_today_feed":
          return Promise.resolve({
            since: backend.since,
            my_sub: ME,
            entries: backend.entries,
          });
        case "household_contributions_refresh":
          return Promise.resolve({ member_sub: ME, items: [] });
        case "household_me":
          return Promise.resolve({
            membership: {
              household: { household_id: "hh-1", name: "Our home" },
              member_sub: ME,
              members: [
                { member_sub: ME, display_name: "Nicolas", status: "active" },
                { member_sub: PARTNER, display_name: "Émilie", status: "active" },
              ],
            },
            pending_invites: [],
          });
        case "get_current_net_worth":
          return Promise.resolve({
            total_cents: 50_296_277,
            members: [
              { member_sub: ME, net_cents: 13_844_593 },
              { member_sub: PARTNER, net_cents: 6_802_010 },
            ],
          });
        case "get_recent_net_worth_snapshots":
          return Promise.resolve([
            { snapshot_date: "2026-11-30", total_cents: 49_984_437 },
          ]);
        case "get_budget_summary":
          return Promise.resolve({
            total_target_cents: 548_000,
            total_spent_cents: 291_436,
            remaining_cents: 256_564,
          });
        case "get_savings_projects_summary":
          return Promise.resolve({
            active_project_count: 2,
            total_saved_cents: 570_000,
            total_target_cents: 1_200_000,
          });
        default:
          return Promise.resolve(null);
      }
    });

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    client = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    client.clear();
  });

  async function mount() {
    act(() => {
      root.render(
        <QueryClientProvider client={client}>
          <ValuesVisibilityProvider>
            <HouseholdToday />
          </ValuesVisibilityProvider>
        </QueryClientProvider>,
      );
    });
    // The surface's reads are CHAINED (household_status -> active dataset -> the household
    // queries), so one microtask flush is not enough to settle them.
    for (let round = 0; round < 6; round += 1) {
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
      });
    }
  }

  /** AC1: three stats with the month delta, the split bar with its legend, and the settings CTA. */
  it("shows the three household stats, the split and the settings button", async () => {
    await mount();

    const netWorth = container.querySelector(
      "[data-testid='household-today-net-worth']",
    );
    expect(netWorth?.textContent).toContain("$502,962.77");
    // 38.4's snapshot before the first of the month, not the previous row of the series.
    expect(netWorth?.textContent).toContain("Up $3,118.40 this month");

    expect(
      container.querySelector("[data-testid='household-today-budget']")?.textContent,
    ).toContain("$2,565.64");
    expect(
      container.querySelector("[data-testid='household-today-projects']")?.textContent,
    ).toContain("saved across 2 projects");

    // The legend is a partition of the hero figure: Joint is the remainder (38.4).
    const legend = container.querySelectorAll(
      "[data-testid='household-split-legend-item']",
    );
    expect(legend.length).toBe(3);
    expect(legend[0].textContent).toContain("$296,496.74");
    expect(legend[2].textContent).toContain("Émilie's shares");
    expect(
      container.querySelectorAll("[data-testid='household-split-segment']").length,
    ).toBe(3);

    expect(
      container
        .querySelector("[data-testid='household-settings-btn']")
        ?.getAttribute("href"),
    ).toBe("/settings/household");
  });

  /** AC2: a human-readable line per change, with the `From <Name>` chip on an assigned expense. */
  it("names the member, the entity, the amount and when, and chips an assigned expense", async () => {
    backend.entries = [
      expenseEntry(),
      expenseEntry({
        kind: "account",
        row_id: 3,
        action: "updated",
        entity: "Mortgage",
        detail: null,
        amount_cents: -41_238_055,
        from_member_sub: null,
        changed_at: sqliteAgo(26 * 3600),
      }),
    ];
    await mount();

    const entries = container.querySelectorAll(
      "[data-testid='household-feed-entry']",
    );
    expect(entries.length).toBe(2);
    expect(entries[0].textContent).toContain(
      "Émilie added Costco · $128.84 to Groceries",
    );
    expect(entries[0].textContent).toContain("2 hours ago");
    expect(entries[1].textContent).toContain("Émilie updated the Mortgage balance to");

    // 39.1/39.2: only the row paid from a member's personal card carries the chip, and it is
    // 39.3's avatar chip (UX-DR4) rather than a grey sentence.
    const chips = container.querySelectorAll("[data-testid='from-member-chip']");
    expect(chips.length).toBe(1);
    expect(chips[0].textContent).toContain("From Émilie");
    expect(
      chips[0].querySelector("[data-testid='from-member-avatar']")?.textContent,
    ).toBe("É");
  });

  /** AC2 / UX-DR4: the member's OWN change is addressed to them, never in the third person. */
  it("reads a member's own change as 'You added…' and chips it as 'From you'", async () => {
    backend.entries = [
      expenseEntry({
        member_sub: ME,
        row_id: 9,
        entity: "IGA",
        amount_cents: 9_712,
        from_member_sub: ME,
      }),
    ];
    await mount();

    const entry = container.querySelector("[data-testid='household-feed-entry']");
    expect(entry?.textContent).toContain("You added IGA · $97.12 to Groceries");
    expect(entry?.textContent).not.toContain("Nicolas added");
    expect(
      container.querySelector("[data-testid='from-member-chip']")?.textContent,
    ).toBe("From you");    // The subtitle does not tell the member about themselves in the third person either.
    expect(
      container.querySelector("[data-testid='page-subtitle']")?.textContent ?? "",
    ).not.toContain("Nicolas");
  });

  /** AC1 / UX-DR2: "⌂ OUR HOME · TODAY", and no month navigator (mockup `01-hh-today`). */
  it("kickers the household and the surface, and offers no month navigator", async () => {
    await mount();

    const eyebrow = container.querySelector("[data-testid='household-eyebrow']");
    expect(eyebrow?.textContent).toContain("Our home");
    expect(eyebrow?.textContent).toContain("Today");
    expect(container.querySelector("[data-testid='month-navigator']")).toBeNull();
  });

  /** AC3: nothing applied since the mark reads as "Nothing new since <time>." */
  it("says nothing is new, and when the member last looked", async () => {
    backend.entries = [];
    await mount();

    expect(
      container.querySelector("[data-testid='household-feed-empty']")?.textContent,
    ).toBe("Nothing new since yesterday.");
    expect(
      container.querySelectorAll("[data-testid='household-feed-entry']").length,
    ).toBe(0);
  });
});
