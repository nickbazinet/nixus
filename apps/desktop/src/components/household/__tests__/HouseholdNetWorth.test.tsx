import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HouseholdNetWorthSections } from "@/components/household/HouseholdNetWorthSections";
import { ValuesVisibilityProvider } from "@/contexts/ValuesVisibilityContext";
import { useHouseholdContributions } from "@/hooks/useHouseholdContributions";
import {
  sectionSubtotals,
  splitHouseholdNetWorth,
} from "@/lib/householdNetWorth";
import type { HouseholdContribution } from "@/lib/householdContributions";
import type { NetWorthCurrent } from "@/lib/types";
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
  Link: ({
    children,
    to,
    ...rest
  }: {
    children?: React.ReactNode;
    to?: string;
  }) => (
    <a href={to} {...rest}>
      {children}
    </a>
  ),
}));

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

const ME = "sub-me";
const PARTNER = "sub-partner";
const HOUSEHOLD_DATASET = "hh-ds";

/** SQLite's `datetime('now')` form: UTC with no offset marker. */
function minutesAgo(minutes: number): string {
  return new Date(Date.now() - minutes * 60_000)
    .toISOString()
    .replace("T", " ")
    .slice(0, 19);
}

function item(
  memberSub: string,
  kind: "account" | "passive_asset",
  name: string,
  cents: number,
  itemType: string
): HouseholdContribution {
  return {
    member_sub: memberSub,
    source_uuid: `${memberSub}-${name}`,
    kind,
    name,
    item_type: itemType,
    institution: "Wealthsimple",
    currency: "CAD",
    balance_cents: kind === "account" ? cents : null,
    value_cents: kind === "account" ? null : cents,
    as_of: minutesAgo(12),
  };
}

const CACHE: HouseholdContribution[] = [
  item(ME, "account", "Self-Managed TFSA", 11_744_593, "tfsa"),
  item(ME, "passive_asset", "GLI 2019", 2_100_000, "vehicle"),
  item(PARTNER, "account", "Émilie TFSA", 4_892_010, "tfsa"),
  item(PARTNER, "passive_asset", "RAV4 2022", 2_850_000, "vehicle"),
  item(PARTNER, "account", "Student loan", 940_000, "student_loan"),
];

/** What Rust answers in household view: the members' NET figures, folded from the same cache. */
const NET_WORTH: NetWorthCurrent = {
  total_cents: 50_296_277,
  cash_cents: 2_509_217,
  investments_cents: 0,
  assets_cents: 68_500_000,
  liabilities_cents: 41_238_055,
  members: [
    { member_sub: ME, net_cents: 13_844_593 },
    { member_sub: PARTNER, net_cents: 6_802_010 },
  ],
};

const ROSTER = {
  membership: {
    household: { household_id: "hh-1", name: "Our home", max_members: 2 },
    member_sub: ME,
    members: [
      {
        member_sub: ME,
        display_name: "Nicolas",
        status: "active",
        joined_at: "2026-11-01T00:00:00+00:00",
        grace_ends_at: null,
        removed_at: null,
        removal_reason: null,
      },
      {
        member_sub: PARTNER,
        display_name: "Émilie",
        status: "active",
        joined_at: "2026-11-02T00:00:00+00:00",
        grace_ends_at: null,
        removed_at: null,
        removal_reason: null,
      },
    ],
  },
  pending_invites: [],
};

const JOINT_LINES = [
  { key: "cash", label: "Cash", caption: "2 accounts", cents: 2_509_217 },
  { key: "assets", label: "Home", caption: null, cents: 68_500_000 },
  { key: "debt-1", label: "Mortgage", caption: null, cents: -41_238_055 },
];

let container: HTMLDivElement;
let root: Root;
let client: QueryClient;

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });

  invokeMock.mockReset();
  invokeMock.mockImplementation((command: string) => {
    switch (command) {
      case "household_status":
        return Promise.resolve({
          household_id: "hh-1",
          household_name: "Our home",
          member_status: "active",
          dataset_id: HOUSEHOLD_DATASET,
          read_only: false,
          eligible: true,
          sync_ready: true,
          departure: null,
        });
      case "get_active_dataset_id":
        return Promise.resolve(HOUSEHOLD_DATASET);
      case "household_me":
        return Promise.resolve(ROSTER);
      case "household_contributions_refresh":
        return Promise.resolve({ member_sub: ME, items: CACHE });
      default:
        return Promise.reject(new Error(`Unknown command: ${command}`));
    }
  });
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  client.clear();
});

const tick = async () => {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
};

async function mount(node: React.ReactNode) {
  act(() => {
    root.render(
      <QueryClientProvider client={client}>
        <ValuesVisibilityProvider>{node}</ValuesVisibilityProvider>
      </QueryClientProvider>
    );
  });

  const deadline = Date.now() + 2_000;
  for (let pass = 0; pass < 3; pass += 1) {
    do {
      await tick();
    } while (client.isFetching() > 0 && Date.now() < deadline);
    await tick();
  }
}

function Surface({ netWorth = NET_WORTH }: { netWorth?: NetWorthCurrent }) {
  const contributions = useHouseholdContributions();

  return (
    <HouseholdNetWorthSections
      split={splitHouseholdNetWorth(netWorth, contributions.mySub)}
      mine={contributions.mine}
      others={contributions.others}
      nameOf={contributions.nameOf}
      jointLines={JOINT_LINES}
    />
  );
}

const text = () => container.textContent ?? "";
const subtotalOf = (testId: string) =>
  container.querySelector(`[data-testid="${testId}-subtotal"]`)?.textContent ??
  "";

describe("household net worth sections (Story 38.4)", () => {
  it("partitions the hero total into Joint plus one section per member", () => {
    const split = splitHouseholdNetWorth(NET_WORTH, ME);

    expect(split.jointCents).toBe(
      NET_WORTH.total_cents - (13_844_593 + 6_802_010)
    );
    expect(
      sectionSubtotals(split).reduce((sum, cents) => sum + cents, 0)
    ).toBe(NET_WORTH.total_cents);
    expect(split.mine?.member_sub).toBe(ME);
    expect(split.others.map((member) => member.member_sub)).toEqual([PARTNER]);
  });

  it("keeps the partition exact when this member shares nothing at all", () => {
    const split = splitHouseholdNetWorth(
      { ...NET_WORTH, members: [{ member_sub: PARTNER, net_cents: 6_802_010 }] },
      ME
    );

    expect(split.mine).toBeNull();
    expect(
      sectionSubtotals(split).reduce((sum, cents) => sum + cents, 0)
    ).toBe(NET_WORTH.total_cents);
  });

  it("is the whole total when nobody shares anything", () => {
    const split = splitHouseholdNetWorth({ ...NET_WORTH, members: [] }, ME);

    expect(split.jointCents).toBe(NET_WORTH.total_cents);
    expect(sectionSubtotals(split)).toEqual([NET_WORTH.total_cents]);
  });

  it("renders the three cards of the mockup, each subtotal matching its section", async () => {
    await mount(<Surface />);

    expect(text()).toContain(EN["household.donutJoint"]);
    expect(text()).toContain(EN["household.donutYourShares"]);
    expect(text()).toContain("Émilie's shares");

    expect(subtotalOf("household-net-worth-joint")).toContain("296,496.74");
    expect(subtotalOf("household-net-worth-mine")).toContain("138,445.93");
    expect(subtotalOf("household-net-worth-member")).toContain("68,020.10");
  });

  it("itemises each member's shared rows with a debt pointing down", async () => {
    await mount(<Surface />);

    const rows = [
      ...container.querySelectorAll(
        '[data-testid="household-net-worth-member-line"]'
      ),
    ].map((row) => row.textContent ?? "");

    expect(rows.some((row) => row.includes("Émilie TFSA"))).toBe(true);
    expect(
      rows.some((row) => row.includes("Student loan") && row.includes("-"))
    ).toBe(true);
    // The joint section's mortgage is negative for the same reason.
    const joint = [
      ...container.querySelectorAll(
        '[data-testid="household-net-worth-joint-line"]'
      ),
    ].map((row) => row.textContent ?? "");
    expect(joint.some((row) => row.includes("Mortgage") && row.includes("-"))).toBe(
      true
    );
  });

  it("closes the gap when a shared holding is counted but not itemised", async () => {
    // A shared stock holding counts in the member's net figure (it is money no account balance
    // holds) and is deliberately not listed row by row (UX-DR9), so the card states the remainder
    // rather than showing rows that add up to less than its own subtotal.
    await mount(
      <Surface
        netWorth={{
          ...NET_WORTH,
          members: [
            { member_sub: ME, net_cents: 13_844_593 },
            { member_sub: PARTNER, net_cents: 6_802_010 + 1_250_000 },
          ],
        }}
      />
    );

    const rows = [
      ...container.querySelectorAll(
        '[data-testid="household-net-worth-member-line"]'
      ),
    ].map((row) => row.textContent ?? "");

    expect(
      rows.some((row) => row.includes(EN["household.netWorthOtherShared"]))
    ).toBe(true);
    expect(rows.some((row) => row.includes("12,500.00"))).toBe(true);
  });

  it("dates the partner's card and never the member's own", async () => {
    await mount(<Surface />);

    const asOf = container.querySelectorAll(
      '[data-testid="household-net-worth-member-as-of"]'
    );
    expect(asOf.length).toBe(1);
    expect(asOf[0].textContent).toContain("12 minutes ago");
  });

  it("offers the way to change what is shared, pointing at Settings → Household", async () => {
    await mount(<Surface />);

    const link = container.querySelector(
      '[data-testid="household-net-worth-choose-shares"]'
    );
    expect(link?.textContent).toContain(EN["household.netWorthChooseShares"]);
    expect(link?.getAttribute("href")).toBe("/settings/household");
  });

  it("still offers that link when the member shares nothing yet", async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === "household_contributions_refresh") {
        return Promise.resolve({ member_sub: ME, items: [] });
      }
      if (command === "household_status") {
        return Promise.resolve({
          household_id: "hh-1",
          household_name: "Our home",
          member_status: "active",
          dataset_id: HOUSEHOLD_DATASET,
          read_only: false,
          eligible: true,
          sync_ready: true,
          departure: null,
        });
      }
      if (command === "get_active_dataset_id") {
        return Promise.resolve(HOUSEHOLD_DATASET);
      }
      return Promise.resolve(ROSTER);
    });

    await mount(<Surface netWorth={{ ...NET_WORTH, members: [] }} />);

    expect(text()).toContain(EN["household.netWorthNothingShared"]);
    expect(
      container.querySelector(
        '[data-testid="household-net-worth-choose-shares"]'
      )
    ).not.toBeNull();
  });

  it("names a member the roster cannot name yet without blanking their figure", async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === "household_me") {
        return Promise.reject(new Error("offline"));
      }
      if (command === "household_contributions_refresh") {
        return Promise.resolve({ member_sub: ME, items: CACHE });
      }
      if (command === "get_active_dataset_id") {
        return Promise.resolve(HOUSEHOLD_DATASET);
      }
      return Promise.resolve({
        household_id: "hh-1",
        household_name: "Our home",
        member_status: "active",
        dataset_id: HOUSEHOLD_DATASET,
        read_only: false,
        eligible: true,
        sync_ready: true,
        departure: null,
      });
    });

    await mount(<Surface />);

    expect(text()).toContain(EN["household.sharedByMemberUnnamed"]);
    expect(subtotalOf("household-net-worth-member")).toContain("68,020.10");
  });
});
