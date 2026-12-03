import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RowAttributionNote } from "@/components/household/RowAttributionNote";
import { relativeChangeAge } from "@/lib/householdAttribution";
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

/** SQLite's `datetime('now')` form, which is UTC with no offset marker. */
function minutesAgo(minutes: number): string {
  return new Date(Date.now() - minutes * 60_000)
    .toISOString()
    .replace("T", " ")
    .slice(0, 19);
}

let container: HTMLDivElement;
let root: Root;
let client: QueryClient;
let activeDataset = HOUSEHOLD_DATASET;
let attribution: RowAttribution[] = [];

beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  activeDataset = HOUSEHOLD_DATASET;
  attribution = [
    { row_id: 1, member_sub: "sub-partner", changed_at: minutesAgo(120) },
    { row_id: 2, member_sub: "sub-me", changed_at: minutesAgo(4 * 24 * 60) },
    { row_id: 3, member_sub: null, changed_at: minutesAgo(5) },
    { row_id: 4, member_sub: "sub-nobody-knows", changed_at: minutesAgo(5) },
  ];

  invokeMock.mockReset();
  invokeMock.mockImplementation((command: string) => {
    switch (command) {
      case "household_status":
        return Promise.resolve(member());
      case "get_active_dataset_id":
        return Promise.resolve(activeDataset);
      case "household_me":
        return Promise.resolve(ROSTER);
      case "household_row_attribution":
        return Promise.resolve(attribution);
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
    root.render(<QueryClientProvider client={client}>{node}</QueryClientProvider>);
  });

  // Three drains: the attribution query starts only once the status read says "household view",
  // and the roster starts only once the attribution has named a subject worth naming.
  const deadline = Date.now() + 2_000;
  for (let pass = 0; pass < 3; pass += 1) {
    do {
      await tick();
    } while (client.isFetching() > 0 && Date.now() < deadline);
    await tick();
  }
}

function cue(): HTMLElement | null {
  return container.querySelector("[data-testid='row-attribution']");
}

describe("row attribution (FR-14)", () => {
  it("names the partner who last changed the row", async () => {
    await mount(<RowAttributionNote table="accounts" rowId={1} />);

    expect(cue()?.textContent).toContain("Émilie");
    expect(cue()?.textContent).toContain("2 hours ago");
  });

  it("says 'by you' for the member's own change rather than their own name", async () => {
    await mount(<RowAttributionNote table="accounts" rowId={2} />);

    expect(cue()?.textContent).toBe(" · Updated 4 days ago by you");
    expect(cue()?.textContent).not.toContain("Nicolas");
  });

  it("renders nothing for an install the roster does not name", async () => {
    await mount(<RowAttributionNote table="accounts" rowId={3} />);

    expect(cue()).toBeNull();
  });

  it("renders nothing for a subject the roster cannot put a name to", async () => {
    // Never an opaque id: the row keeps the metadata it already had.
    await mount(<RowAttributionNote table="accounts" rowId={4} />);

    expect(cue()).toBeNull();
  });

  it("renders nothing for a row nothing is recorded about", async () => {
    await mount(<RowAttributionNote table="accounts" rowId={99} />);

    expect(cue()).toBeNull();
  });

  it("asks nothing and shows nothing in personal view", async () => {
    activeDataset = PERSONAL_DATASET;

    await mount(<RowAttributionNote table="accounts" rowId={1} />);

    expect(cue()).toBeNull();
    expect(
      invokeMock.mock.calls.filter(
        (call) => call[0] === "household_row_attribution"
      )
    ).toEqual([]);
  });

  it("costs one read for a whole list, whatever its length", async () => {
    await mount(
      <>
        <RowAttributionNote table="accounts" rowId={1} />
        <RowAttributionNote table="accounts" rowId={2} />
        <RowAttributionNote table="accounts" rowId={3} />
      </>
    );

    expect(
      invokeMock.mock.calls.filter(
        (call) => call[0] === "household_row_attribution"
      )
    ).toHaveLength(1);
  });

  it("keeps the surface when the attribution read is refused", async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === "household_status") return Promise.resolve(member());
      if (command === "get_active_dataset_id")
        return Promise.resolve(HOUSEHOLD_DATASET);
      return Promise.reject(new Error("no IPC"));
    });

    await mount(<RowAttributionNote table="accounts" rowId={1} />);

    expect(cue()).toBeNull();
  });
});

describe("the age of a change", () => {
  const now = Date.parse("2026-12-02T18:00:00Z");

  it("reads a SQLite timestamp as UTC, not as local time", () => {
    // The bug this pins: `new Date("2026-12-02 17:00:00")` is LOCAL, so a change made an hour ago
    // would read as five hours ago in Montréal.
    expect(relativeChangeAge("2026-12-02 17:00:00", "en", now)).toBe(
      "1 hour ago"
    );
    expect(relativeChangeAge("2026-12-02T17:00:00Z", "en", now)).toBe(
      "1 hour ago"
    );
  });

  it("scales from minutes to months", () => {
    expect(relativeChangeAge("2026-12-02T17:58:00Z", "en", now)).toBe(
      "2 minutes ago"
    );
    expect(relativeChangeAge("2026-12-01T18:00:00Z", "en", now)).toBe(
      "yesterday"
    );
    expect(relativeChangeAge("2026-11-18T18:00:00Z", "en", now)).toBe(
      "2 weeks ago"
    );
    expect(relativeChangeAge("2026-10-02T18:00:00Z", "en", now)).toBe(
      "2 months ago"
    );
  });

  it("answers null for anything it cannot read", () => {
    expect(relativeChangeAge("", "en", now)).toBeNull();
    expect(relativeChangeAge("not a date", "en", now)).toBeNull();
  });
});
