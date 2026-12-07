import { describe, expect, it } from "vitest";
import type { ActiveProfile } from "@/hooks/useDatasets";
import {
  CLASSIC_PLAN_LOOKUP_KEY,
  INSIGHTS_CAPABILITY,
  type BillingEntitlement,
} from "@/lib/billing";
import { capabilityAccessOf } from "@/lib/capabilityAccess";
import { insightsAccessOf } from "@/lib/insightsAccess";

const CLOUD: ActiveProfile = {
  dataset_id: "d-cloud",
  kind: "cloud-linked",
  label: "me@example.com",
  is_signed_in: true,
};
const CLASSIC: BillingEntitlement = {
  established: true,
  tier: "classic",
  capabilities: ["car_module", "household_net_worth", "insights", "multi_device_sync"],
};
const FREE: BillingEntitlement = { established: true, tier: "free", capabilities: [] };
const UNESTABLISHED: BillingEntitlement = { established: false, tier: null, capabilities: [] };

describe("the Insights capability and its upsell plan", () => {
  it("is named in the shared union and sells Classic", () => {
    expect(INSIGHTS_CAPABILITY).toBe("insights");
    expect(CLASSIC_PLAN_LOOKUP_KEY).toBe("classic_monthly_cad");
  });
});

describe("insightsAccessOf", () => {
  it("delegates to capabilityAccessOf with the insights capability", () => {
    for (const entitlement of [CLASSIC, FREE, UNESTABLISHED]) {
      for (const resolving of [true, false]) {
        const input = { profile: CLOUD, resolving, sessionLoggedIn: true, entitlement };
        expect(insightsAccessOf(input)).toBe(capabilityAccessOf("insights", input));
      }
    }
    expect(
      insightsAccessOf({ profile: CLOUD, resolving: false, sessionLoggedIn: true, entitlement: CLASSIC }),
    ).toBe("granted");
    expect(
      insightsAccessOf({ profile: CLOUD, resolving: false, sessionLoggedIn: true, entitlement: FREE }),
    ).toBe("upgrade");
  });
});
