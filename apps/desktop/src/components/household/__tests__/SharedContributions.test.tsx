import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  SharedAccountsGroup,
  SharedAssetsGroup,
  SharedMemberSplit,
} from "@/components/household/SharedContributionGroups";
import { ValuesVisibilityProvider } from "@/contexts/ValuesVisibilityContext";
import { useHouseholdContributions } from "@/hooks/useHouseholdContributions";
import {
  groupContributions,
  sharedAccountAssetsCents,
  sharedDebtsCents,
  type HouseholdContribution,
} from "@/lib/householdContributions";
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
  Link: ({ children }: { children?: React.ReactNode }) => <a href="#">{children}</a>,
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

function account(
  memberSub: string,
  name: string,
  cents: number,
  itemType = "tfsa"
): HouseholdContribution {
  return {
    member_sub: memberSub,
    source_uuid: `${memberSub}-${name}`,
    kind: "account",
    name,
    item_type: itemType,
    institution: "Wealthsimple",
    currency: "CAD",
    balance_cents: cents,
    value_cents: null,
    as_of: minutesAgo(12),
  };
}

function asset(
  memberSub: string,
  name: string,
  cents: number,
  itemType = "vehicle"
): HouseholdContribution {
  return {
    member_sub: memberSub,
    source_uuid: `${memberSub}-${name}`,
    kind: "passive_asset",
    name,
    item_type: itemType,
    institution: null,
    currency: null,
    balance_cents: null,
    value_cents: cents,
    as_of: minutesAgo(12),
  };
}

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

let container: HTMLDivElement;
let root: Root;
let client: QueryClient;
let cached: HouseholdContribution[] = [];

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  cached = [
    account(PARTNER, "Émilie TFSA", 4_892_010),
    account(PARTNER, "Student loan", 940_000, "student_loan"),
    asset(PARTNER, "RAV4 2022", 2_850_000),
    account(ME, "Self-Managed TFSA", 11_744_593),
    // A stock holding inside a shared account must never be itemized (UX-DR9).
    asset(PARTNER, "VFV", 1_000_000, "stock"),
  ];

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
        return Promise.resolve({ member_sub: ME, items: cached });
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

/** The whole surface in one harness: both groups and the two stat-card splits. */
function Surface() {
  const contributions = useHouseholdContributions();
  const groups = [
    ...contributions.others,
    ...(contributions.mine ? [contributions.mine] : []),
  ];

  return (
    <div>
      {groups.map((group) => (
        <SharedAccountsGroup
          key={`accounts-${group.memberSub}`}
          group={group}
          memberName={group.isMine ? null : contributions.nameOf(group.memberSub)}
        />
      ))}
      {groups.map((group) => (
        <SharedAssetsGroup
          key={`assets-${group.memberSub}`}
          group={group}
          memberName={group.isMine ? null : contributions.nameOf(group.memberSub)}
        />
      ))}
      <SharedMemberSplit
        groups={groups}
        nameOf={contributions.nameOf}
        amountOf={sharedAccountAssetsCents}
        testId="split"
      />
    </div>
  );
}

function texts(testId: string): string[] {
  return [...container.querySelectorAll(`[data-testid='${testId}']`)].map(
    (node) => node.textContent ?? ""
  );
}

describe("shared contributions (FR-18, UX-DR6)", () => {
  it("groups the partner's items under their name with a View only chip", async () => {
    await mount(<Surface />);

    const groups = texts("shared-accounts-group");
    expect(groups).toHaveLength(2);
    expect(groups[0]).toContain("Shared by Émilie");
    expect(groups[0]).toContain("View only");
    expect(groups[0]).toContain("Émilie TFSA");
    expect(groups[0]).toContain("Student loan");
  });

  it("puts the member's own shared items under 'Shared by you' with the way back to edit them", async () => {
    await mount(<Surface />);

    const mine = texts("shared-accounts-group")[1];
    expect(mine).toContain("Shared by you");
    expect(mine).toContain("Self-Managed TFSA");
    // UX-DR6: the household cannot edit a personal row, so it says where it can be edited.
    expect(mine).toContain("Me → Accounts");
    // Only in MY groups: a partner's item has nowhere for me to go, so the line is absent there.
    expect(texts("shared-edit-in-me")).toHaveLength(1);
  });

  it("locks every shared row instead of offering a menu, and never underlines the amount", async () => {
    await mount(<Surface />);

    // Four account rows (three of the partner's two accounts plus mine) and one asset row.
    expect(container.querySelectorAll("[data-testid='shared-account-row']")).toHaveLength(3);
    const locks = container.querySelectorAll("[data-testid='shared-item-lock'] svg");
    expect(locks.length).toBeGreaterThanOrEqual(4);
    expect(locks[0]?.getAttribute("aria-label")).toBe("View only");
    // An `aria-label` only names a node that HAS a role, so the lock must declare one — without it
    // the only words carrying "you cannot edit this" are dropped by the screen reader.
    expect(locks[0]?.getAttribute("role")).toBe("img");
    // No row menu and no inline-edit affordance anywhere in a shared group.
    expect(container.querySelectorAll("button")).toHaveLength(0);
    expect(container.querySelectorAll("[data-slot='inline-edit']")).toHaveLength(0);
  });

  it("dates every row from the item's own 'as of', not from the fetch", async () => {
    await mount(<Surface />);

    for (const line of texts("shared-as-of")) {
      expect(line).toContain("12 minutes ago");
    }
    expect(texts("shared-as-of").length).toBeGreaterThan(0);
  });

  it("shows the partner's things under their name and never itemizes a stock holding", async () => {
    await mount(<Surface />);

    const assets = texts("shared-assets-group");
    expect(assets).toHaveLength(1);
    expect(assets[0]).toContain("Shared by Émilie");
    expect(assets[0]).toContain("RAV4 2022");
    expect(assets[0]).not.toContain("VFV");
  });

  it("splits the stat card per member", async () => {
    await mount(<Surface />);

    const split = texts("split")[0] ?? "";
    expect(split).toContain("48,920.10");
    expect(split).toContain("117,445.93");
    // A debt is not part of the asset-side figure.
    expect(split).not.toContain("9,400");
  });

  /** Mockup `02-hh-accounts`: both monograms are faces — the member's own is their initial. */
  it("draws the member's own share with their own initial, never a 'Y' for 'You'", async () => {
    await mount(<Surface />);

    const monograms = [
      ...(container
        .querySelector("[data-testid='split']")
        ?.querySelectorAll("[data-testid='shared-group-avatar']") ?? []),
    ].map((node) => node.textContent);

    expect(monograms).toEqual(["É", "N"]);
  });
});

describe("grouping and sums", () => {
  const items = [
    account(PARTNER, "Émilie TFSA", 4_892_010),
    account(PARTNER, "Student loan", 940_000, "student_loan"),
    asset(PARTNER, "RAV4 2022", 2_850_000),
    asset(PARTNER, "VFV", 1_000_000, "stock"),
    account(ME, "Self-Managed TFSA", 11_744_593),
  ];

  it("decides 'mine' by member and keeps the stock holding out of the asset list", () => {
    const { mine, others } = groupContributions(items, ME);

    expect(mine?.memberSub).toBe(ME);
    expect(others).toHaveLength(1);
    expect(others[0].assets.map((item) => item.name)).toEqual(["RAV4 2022"]);
  });

  it("counts a liability as a debt and never as an asset", () => {
    const { others } = groupContributions(items, ME);

    expect(sharedAccountAssetsCents(others[0])).toBe(4_892_010);
    expect(sharedDebtsCents(others[0])).toBe(940_000);
  });

  it("claims no group as mine when the member cannot be identified", () => {
    const { mine, others } = groupContributions(items, null);

    expect(mine).toBeNull();
    expect(others).toHaveLength(2);
  });
});
