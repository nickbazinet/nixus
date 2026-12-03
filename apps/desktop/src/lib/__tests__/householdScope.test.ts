import { describe, expect, it } from "vitest";
import type { Dataset } from "@/hooks/useDatasets";
import {
  HOUSEHOLD_HIDDEN_ROUTE_PREFIXES,
  householdDestinations,
  householdIdOfDataset,
  householdSyncActive,
  isHouseholdHiddenRoute,
  personalDatasetIdOf,
} from "@/lib/householdScope";
import { DESTINATIONS } from "@/lib/navigation";
import type { SyncStatusPayload } from "@/lib/types";

function entry(over: Partial<Dataset> & Pick<Dataset, "id">): Dataset {
  return {
    label: "Entry",
    kind: "local",
    cognito_sub: null,
    linked_from: null,
    household_copy: false,
    is_default: false,
    created_at: "2026-01-01T00:00:00+00:00",
    ...over,
  };
}

function status(over: Partial<SyncStatusPayload> = {}): SyncStatusPayload {
  return {
    state: "idle",
    dataset_id: "hh-ds",
    enabled: true,
    paused: false,
    last_sync_ms: 1,
    error_code: null,
    recoverable: false,
    prompt: null,
    ...over,
  };
}

describe("household route scope (FR-12)", () => {
  it.each([
    "/insights",
    "/insights/retirement",
    "/insights/trends",
    "/car",
    "/car/garage",
    "/import",
    "/wealth/where-to-put-your-money",
  ])("hides and redirects %s", (pathname) => {
    expect(isHouseholdHiddenRoute(pathname)).toBe(true);
  });

  it.each([
    "/",
    "/spending/budget",
    "/wealth/accounts",
    // FR-11: shared savings projects are a household surface, so the scope may not hide them.
    "/wealth/projects",
    "/wealth/net-worth",
    "/settings",
  ])(
    "leaves %s reachable",
    (pathname) => {
      expect(isHouseholdHiddenRoute(pathname)).toBe(false);
    }
  );

  it("never hides a prefix of the surface it would redirect to", () => {
    // `/` is household Today; a prefix list containing it would redirect every route to itself.
    expect(HOUSEHOLD_HIDDEN_ROUTE_PREFIXES).not.toContain("/");
  });

  it("drops Insights, Where to put your money and Retirement from the destination strip", () => {
    const destinations = householdDestinations();

    expect(destinations.map((d) => d.to)).toEqual(["/", "/spending", "/wealth"]);

    const wealth = destinations.find((d) => d.to === "/wealth");
    expect(wealth?.children.map((c) => c.to)).toEqual([
      "/wealth/accounts",
      "/wealth/projects",
      "/wealth/assets",
      "/wealth/net-worth",
    ]);
  });

  it("derives the household strip from the personal one rather than restating it", () => {
    // A sub-surface added to Spending must appear in both scopes without anyone editing a second
    // table, which is the whole reason this is a filter and not a list.
    const spending = householdDestinations().find((d) => d.to === "/spending");
    const personalSpending = DESTINATIONS.find((d) => d.to === "/spending");
    expect(spending?.children).toEqual(personalSpending?.children);
  });
});

describe("householdSyncActive (the green dot)", () => {
  it("shows while the household dataset's own sync is idle or syncing", () => {
    expect(householdSyncActive(status({ state: "idle" }), "hh-ds")).toBe(true);
    expect(householdSyncActive(status({ state: "syncing" }), "hh-ds")).toBe(true);
  });

  it.each(["unlinked", "offline", "frozen", "error", "clock_skew", "remote_changed"] as const)(
    "stays dark for %s",
    (state) => {
      expect(householdSyncActive(status({ state }), "hh-ds")).toBe(false);
    }
  );

  it("never claims another dataset's sync as the household's", () => {
    // The status describes whichever dataset is OPEN, so a personal sync running while the member
    // is on the personal side must not light the household option.
    expect(householdSyncActive(status({ dataset_id: "cloud-1" }), "hh-ds")).toBe(false);
  });

  it("stays dark while sync is off or paused, and with nothing read yet", () => {
    expect(householdSyncActive(status({ enabled: false }), "hh-ds")).toBe(false);
    expect(householdSyncActive(status({ paused: true }), "hh-ds")).toBe(false);
    expect(householdSyncActive(undefined, "hh-ds")).toBe(false);
    expect(householdSyncActive(status(), null)).toBe(false);
  });
});

describe("personalDatasetIdOf", () => {
  const household = entry({
    id: "hh-ds",
    kind: { household: { household_id: "hh-1" } },
    cognito_sub: "sub-1",
  });

  it("answers the member's own cloud-linked profile", () => {
    const id = personalDatasetIdOf(
      [
        household,
        entry({ id: "cloud-1", kind: "cloud-linked", cognito_sub: "sub-1" }),
        entry({ id: "local-1" }),
      ],
      "hh-ds"
    );

    expect(id).toBe("cloud-1");
  });

  it("never answers another account's profile", () => {
    const id = personalDatasetIdOf(
      [household, entry({ id: "cloud-2", kind: "cloud-linked", cognito_sub: "sub-2" })],
      "hh-ds"
    );

    expect(id).toBeNull();
  });

  it("takes the most recently created profile of that account", () => {
    const id = personalDatasetIdOf(
      [
        household,
        entry({
          id: "cloud-old",
          kind: "cloud-linked",
          cognito_sub: "sub-1",
          created_at: "2026-01-01T00:00:00+00:00",
        }),
        entry({
          id: "cloud-new",
          kind: "cloud-linked",
          cognito_sub: "sub-1",
          created_at: "2026-06-01T00:00:00+00:00",
        }),
      ],
      "hh-ds"
    );

    expect(id).toBe("cloud-new");
  });

  it("refuses to guess when there is no household entry or no subject", () => {
    expect(personalDatasetIdOf([], "hh-ds")).toBeNull();
    expect(personalDatasetIdOf([entry({ id: "hh-ds" })], "hh-ds")).toBeNull();
    expect(personalDatasetIdOf([household], null)).toBeNull();
  });
});

describe("householdIdOfDataset", () => {
  it("reads the tagged variant and nothing else", () => {
    expect(
      householdIdOfDataset(entry({ id: "a", kind: { household: { household_id: "hh-1" } } }))
    ).toBe("hh-1");
    expect(householdIdOfDataset(entry({ id: "b", kind: "local" }))).toBeNull();
    expect(householdIdOfDataset(entry({ id: "c", kind: "cloud-linked" }))).toBeNull();
  });
});
