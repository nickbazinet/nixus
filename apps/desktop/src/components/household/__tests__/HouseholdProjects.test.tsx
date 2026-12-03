import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HouseholdProjectRows } from "@/components/household/HouseholdProjectRows";
import { ProjectContributionForm } from "@/components/projects/ProjectContributionForm";
import { ValuesVisibilityProvider } from "@/contexts/ValuesVisibilityContext";
import type { HouseholdStatus } from "@/hooks/useHousehold";
import type { RowAttribution } from "@/hooks/useRowAttribution";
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

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const EN = en as Record<string, string>;

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) => {
      const template = EN[key] ?? key;
      if (!options) return template;
      return template.replace(/\{\{(\w+)\}\}/g, (_match, name: string) =>
        String(options[name] ?? ""),
      );
    },
    i18n: { language: "en" },
  }),
}));

const HOUSEHOLD_DATASET = "hh-ds";

function member(): HouseholdStatus {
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
  };
}

const ROSTER = {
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

/** The household ledger's own accounts: `get_accounts` reads the OPEN dataset and nothing else. */
const JOINT_ACCOUNTS = [
  {
    id: 3,
    name: "Joint Chequing",
    institution: "Tangerine",
    account_type: "chequing",
    balance_cents: 820_000,
    is_asset: true,
    currency: "CAD",
  },
  {
    id: 4,
    name: "Household Savings",
    institution: "EQ Bank",
    account_type: "savings",
    balance_cents: 1_500_000,
    is_asset: true,
    currency: "CAD",
  },
];

let container: HTMLDivElement;
let root: Root;
let client: QueryClient;
let contributions: unknown[] = [];
let attribution: RowAttribution[] = [];

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });

  contributions = [
    {
      id: 10,
      project_id: 7,
      account_id: 3,
      amount_cents: 400_000,
      source: "manual",
      date: "2026-10-02",
      created_at: "2026-10-02 12:00:00",
    },
    {
      id: 11,
      project_id: 7,
      account_id: 3,
      amount_cents: 30_000,
      source: "manual",
      date: "2026-11-28",
      created_at: "2026-11-28 12:00:00",
    },
  ];
  attribution = [
    {
      row_id: 11,
      member_sub: "sub-partner",
      changed_at: "2026-11-28 12:00:00",
    },
    { row_id: 10, member_sub: "sub-me", changed_at: "2026-10-02 12:00:00" },
  ];

  invokeMock.mockReset();
  invokeMock.mockImplementation((command: string) => {
    switch (command) {
      case "household_status":
        return Promise.resolve(member());
      case "get_active_dataset_id":
        return Promise.resolve(HOUSEHOLD_DATASET);
      case "household_me":
        return Promise.resolve(ROSTER);
      case "household_row_attribution":
        return Promise.resolve(attribution);
      case "get_project_contributions":
        return Promise.resolve(contributions);
      case "get_accounts":
        return Promise.resolve(JOINT_ACCOUNTS);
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
      </QueryClientProvider>,
    );
  });

  // Three drains: the attribution query starts only once the status read says "household view",
  // and the roster starts only once the attribution has named a subject.
  const deadline = Date.now() + 2_000;
  for (let pass = 0; pass < 3; pass += 1) {
    do {
      await tick();
    } while (client.isFetching() > 0 && Date.now() < deadline);
    await tick();
  }
}

const row = (testId: string) =>
  container.querySelector(`[data-testid='${testId}']`);

describe("shared savings projects (FR-11, story 40.2)", () => {
  it("says which joint account holds the money and who added to it last", async () => {
    await mount(<HouseholdProjectRows projectId={7} />);

    expect(row("project-set-aside-in")?.textContent).toContain(
      "Joint Chequing",
    );
    expect(row("project-set-aside-in")?.textContent).toContain("Set aside in");

    const lastAdded = row("project-last-added")?.textContent ?? "";
    expect(lastAdded).toContain("Émilie");
    expect(lastAdded).toContain("$300.00");
    expect(lastAdded).toContain("Nov 28");
    // The newest contribution, not the biggest one.
    expect(lastAdded).not.toContain("$4,000.00");

    expect(invokeMock).toHaveBeenCalledWith("household_row_attribution", {
      table: "project_contributions",
    });
  });

  it("names the member themselves rather than guessing at a name", async () => {
    attribution = [
      { row_id: 11, member_sub: "sub-me", changed_at: "2026-11-28 12:00:00" },
    ];

    await mount(<HouseholdProjectRows projectId={7} />);

    const lastAdded = row("project-last-added")?.textContent ?? "";
    expect(lastAdded).toContain("You");
    expect(lastAdded).not.toContain("Nicolas");
  });

  it("adds no rows to a shared goal nobody has funded yet", async () => {
    contributions = [];

    await mount(<HouseholdProjectRows projectId={7} />);

    expect(row("project-set-aside-in")).toBeNull();
    expect(row("project-last-added")).toBeNull();
  });

  it("names a goal funded from several joint accounts by their count", async () => {
    contributions = [
      ...(contributions as Record<string, unknown>[]),
      {
        id: 12,
        project_id: 7,
        account_id: 4,
        amount_cents: 10_000,
        source: "manual",
        date: "2026-11-20",
        created_at: "2026-11-20 12:00:00",
      },
    ];

    await mount(<HouseholdProjectRows projectId={7} />);

    expect(row("project-set-aside-in")?.textContent).toContain(
      "2 joint accounts",
    );
  });

  it("offers only the open ledger's accounts when funding a project", async () => {
    // The picker reads `get_accounts`, which answers for the ACTIVE dataset — in household view
    // the household ledger. The guarantee is that nothing in the form reaches a second dataset:
    // no registry read, no dataset switch, no personal-profile command.
    await mount(<ProjectContributionForm projectId={7} onClose={() => {}} />);

    const commands = invokeMock.mock.calls.map((call) => call[0] as string);
    expect(commands).toContain("get_accounts");
    for (const forbidden of [
      "list_datasets",
      "select_dataset",
      "open_dataset",
      "get_active_profile",
    ]) {
      expect(commands).not.toContain(forbidden);
    }
    // `get_accounts` takes no argument, so there is no parameter through which another ledger
    // could be named.
    const accountsCall = invokeMock.mock.calls.find(
      (call) => call[0] === "get_accounts",
    );
    expect(accountsCall?.[1]).toBeUndefined();
  });
});
