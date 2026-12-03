import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ShareAccountToggle } from "@/components/household/ShareItemToggles";
import { SharedWithHouseholdChip } from "@/components/household/SharedWithHouseholdChip";
import { WhatYouShareCard } from "@/components/household/WhatYouShareCard";
import { ValuesVisibilityProvider } from "@/contexts/ValuesVisibilityContext";
import type { HouseholdStatus } from "@/hooks/useHousehold";
import { queryKeys } from "@/lib/constants";
import type { Account, PassiveAsset } from "@/lib/types";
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

vi.mock("sonner", () => ({
  toast: { error: () => {}, success: () => {} },
}));

const EN = en as Record<string, string>;

// `t` resolves `{{partner}}` the way i18next would, which is the only interpolation this surface
// uses — asserting on the rendered sentence is the point of the test.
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

const HOUSEHOLD_DATASET = "hh-ds";
const PERSONAL_DATASET = "cloud-1";

function member(over: Partial<HouseholdStatus> = {}): HouseholdStatus {
  return {
    household_id: "hh-1",
    household_name: "Our home",
    member_status: "active",
    dataset_id: HOUSEHOLD_DATASET,
    read_only: false,
    access: null,
    grace_ends_at: null,
    partner: null,
    eligible: true,
    sync_ready: true,
    departure: null,
    ...over,
  };
}

function account(over: Partial<Account> = {}): Account {
  return {
    id: 1,
    name: "Compte conjoint",
    institution: "Desjardins",
    account_type: "chequing",
    currency: "CAD",
    balance_cents: 684_217,
    created_at: "2026-01-02T00:00:00+00:00",
    updated_at: "2026-11-30T00:00:00+00:00",
    share_with_household: false,
    ...over,
  };
}

function asset(over: Partial<PassiveAsset> = {}): PassiveAsset {
  return {
    id: 7,
    name: "Maison",
    asset_type: "real_estate",
    value_cents: 42_000_000,
    created_at: "2026-01-02T00:00:00+00:00",
    updated_at: "2026-11-30T00:00:00+00:00",
    share_with_household: false,
    stock: null,
    ...over,
  };
}

const PARTNER_ROSTER = {
  membership: {
    household: { household_id: "hh-1", name: "Our home", max_members: 2 },
    member_sub: "sub-me",
    members: [
      {
        member_sub: "sub-me",
        display_name: "Nicolas",
        status: "active",
        joined_at: "2026-11-01T00:00:00+00:00",
        grace_ends_at: null,
        removed_at: null,
        removal_reason: null,
      },
      {
        member_sub: "sub-partner",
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
        return Promise.resolve(member());
      case "get_active_dataset_id":
        return Promise.resolve(PERSONAL_DATASET);
      case "household_me":
        return Promise.resolve(PARTNER_ROSTER);
      case "get_accounts":
        return Promise.resolve([account({ share_with_household: true })]);
      case "get_assets":
        return Promise.resolve([asset({ share_with_household: true })]);
      case "set_account_share_with_household":
        return Promise.resolve(account({ share_with_household: true }));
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

/** Mounts and lets the status, roster and list reads settle (the switcher test's own helper). */
async function mount(node: React.ReactNode) {
  act(() => {
    root.render(
      <QueryClientProvider client={client}>
        <ValuesVisibilityProvider>{node}</ValuesVisibilityProvider>
      </QueryClientProvider>
    );
  });

  // Drained three times, not once: the roster query only STARTS once `household_status` has told
  // this computer it is a member, so a single quiet tick is reached before that fetch exists.
  const deadline = Date.now() + 2_000;
  for (let pass = 0; pass < 3; pass += 1) {
    do {
      await tick();
    } while (
      (client.isFetching() > 0 || client.isMutating() > 0) &&
      Date.now() < deadline
    );
    await tick();
  }
}

function toggle(): HTMLElement | null {
  return container.querySelector("[data-testid='account-share-toggle']");
}

describe("Share with household", () => {
  it("shows the control with the partner's name for a member in personal view", async () => {
    await mount(
      <ShareAccountToggle account={account()} testId="account-share-toggle" />
    );

    const control = toggle();
    expect(control).not.toBeNull();
    expect(control?.textContent).toContain(EN["household.shareWithHousehold"]);
    expect(control?.textContent).toContain("Visible to Émilie: name and balance");
  });

  it("keeps the label and the switch on one row, with the helper under them", async () => {
    // The menu is anchored to an icon button, so a column layout broke every label into one word
    // per line and left the switch beside "Share". The row IS the fix, so its shape is asserted.
    await mount(
      <ShareAccountToggle account={account()} testId="account-share-toggle" />
    );

    const control = toggle();
    const row = control?.firstElementChild as HTMLElement | null;
    expect(row?.className).toContain("items-center");
    expect(
      row?.querySelector("[data-testid='account-share-toggle-switch']")
    ).not.toBeNull();
    const label = row?.querySelector("p");
    expect(label?.className).toContain("whitespace-nowrap");
    expect(label?.textContent).toBe(EN["household.shareWithHousehold"]);

    const helper = control?.lastElementChild as HTMLElement | null;
    expect(helper?.tagName).toBe("P");
    expect(helper?.className).toContain("text-caption");
    expect(helper?.className).toContain("whitespace-nowrap");
    // A minimum width on the control is what widens the content-sized menu around it.
    expect(control?.className).toContain("min-w-64");
  });

  it("falls back to wording that names nobody when the roster has not arrived", async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === "household_status") return Promise.resolve(member());
      if (command === "get_active_dataset_id")
        return Promise.resolve(PERSONAL_DATASET);
      // The roster is the one household read that needs the network (NFR-8).
      return Promise.reject(new Error("offline"));
    });

    await mount(
      <ShareAccountToggle account={account()} testId="account-share-toggle" />
    );

    expect(toggle()?.textContent).toContain(
      EN["household.shareHelperGeneric"]
    );
    expect(toggle()?.textContent).not.toContain("{{");
  });

  it("shows nothing at all to a non-member", async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === "household_status")
        return Promise.resolve(
          member({ household_id: null, member_status: null, dataset_id: null })
        );
      return Promise.reject(new Error(`Unknown command: ${command}`));
    });

    await mount(
      <ShareAccountToggle account={account()} testId="account-share-toggle" />
    );

    expect(toggle()).toBeNull();
  });

  it("shows nothing in household view, where the open ledger is not the member's own", async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === "household_status") return Promise.resolve(member());
      if (command === "get_active_dataset_id")
        return Promise.resolve(HOUSEHOLD_DATASET);
      if (command === "household_me") return Promise.resolve(PARTNER_ROSTER);
      return Promise.reject(new Error(`Unknown command: ${command}`));
    });

    await mount(
      <ShareAccountToggle account={account()} testId="account-share-toggle" />
    );

    expect(toggle()).toBeNull();
  });

  it("sends the flag and nothing else when the switch is flipped", async () => {
    await mount(
      <ShareAccountToggle account={account()} testId="account-share-toggle" />
    );

    expect(
      container.querySelector("[data-testid='account-share-toggle-switch']")
    ).not.toBeNull();
    // The visible control is a `span[role=switch]`; its hidden checkbox is the element a click
    // event reaches in jsdom, and it is what a real pointer ends up toggling too.
    const input = container.querySelector<HTMLElement>(
      "[data-testid='account-share-toggle'] input[type='checkbox']"
    );
    await act(async () => {
      input?.click();
    });
    await tick();

    const call = invokeMock.mock.calls.find(
      ([command]) => command === "set_account_share_with_household"
    );
    expect(call).toBeDefined();
    expect(call?.[1]).toEqual({ id: 1, share_with_household: true });
  });

  it("renders the chip with the household wording", async () => {
    await mount(<SharedWithHouseholdChip />);

    const chip = container.querySelector(
      "[data-testid='shared-with-household-chip']"
    );
    expect(chip?.textContent).toBe(EN["household.sharedChip"]);
  });

  it("lists every shared item with its value on Settings › Household", async () => {
    await mount(<WhatYouShareCard />);

    const rows = container.querySelectorAll(
      "[data-testid='what-you-share-row']"
    );
    expect(rows).toHaveLength(2);
    expect(rows[0]?.textContent).toContain("Compte conjoint");
    expect(rows[0]?.textContent).toContain("6,842.17");
    expect(rows[1]?.textContent).toContain("Maison");
    expect(rows[1]?.textContent).toContain("420,000.00");
  });

  it("says so when nothing is shared yet", async () => {
    invokeMock.mockImplementation((command: string) => {
      switch (command) {
        case "household_status":
          return Promise.resolve(member());
        case "get_active_dataset_id":
          return Promise.resolve(PERSONAL_DATASET);
        case "get_accounts":
          return Promise.resolve([account()]);
        case "get_assets":
          return Promise.resolve([asset()]);
        default:
          return Promise.reject(new Error(`Unknown command: ${command}`));
      }
    });

    await mount(<WhatYouShareCard />);

    expect(
      container.querySelector("[data-testid='what-you-share-empty']")
        ?.textContent
    ).toBe(EN["household.whatYouShareEmpty"]);
    expect(
      container.querySelectorAll("[data-testid='what-you-share-row']")
    ).toHaveLength(0);
  });

  it("keeps the query keys the mutation invalidates to the accounts family", async () => {
    // FR-21: sharing moves no money, so no net-worth or health key is stale because of it.
    expect(queryKeys.accounts).toEqual(["accounts"]);
    expect(queryKeys.assets).toEqual(["assets"]);
  });
});
