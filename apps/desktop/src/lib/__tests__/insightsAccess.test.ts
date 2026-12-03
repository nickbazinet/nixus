import { describe, expect, it } from "vitest";
import type { BillingCapability } from "@nixus/shared";
import type { ActiveProfile } from "@/hooks/useDatasets";
import { CLASSIC_PLAN_LOOKUP_KEY, INSIGHTS_CAPABILITY, type BillingEntitlement } from "@/lib/billing";
import { insightsAccessOf } from "@/lib/insightsAccess";

const LOCAL: ActiveProfile = { dataset_id: "d-local", kind: "local", label: "Me", is_signed_in: false };
const CLOUD: ActiveProfile = {
  dataset_id: "d-cloud",
  kind: "cloud-linked",
  label: "me@example.com",
  is_signed_in: true,
};
const CLOUD_SIGNED_OUT: ActiveProfile = { ...CLOUD, is_signed_in: false };

function entitlement(capabilities: BillingCapability[], established = true): BillingEntitlement {
  return { established, tier: established ? "x" : null, capabilities };
}

const UNESTABLISHED = entitlement([], false);
const CLASSIC = entitlement(["household_net_worth", "insights", "multi_device_sync"]);
const ADVANCE = entitlement(["hosted_ai", "household_net_worth", "insights", "multi_device_sync"]);
const FREE = entitlement([]);

function access(
  profile: ActiveProfile | undefined,
  ent: BillingEntitlement,
  options: { resolving?: boolean; sessionLoggedIn?: boolean } = {},
) {
  return insightsAccessOf({
    profile,
    resolving: options.resolving ?? false,
    sessionLoggedIn: options.sessionLoggedIn ?? true,
    entitlement: ent,
  });
}

describe("the Insights capability and its upsell plan", () => {
  it("is named in the shared union and sells Classic", () => {
    expect(INSIGHTS_CAPABILITY).toBe("insights");
    expect(CLASSIC_PLAN_LOOKUP_KEY).toBe("classic_monthly_cad");
  });
});

describe("insightsAccessOf (IG-5)", () => {
  it("is resolving while anything loads, whatever the entitlement says", () => {
    for (const ent of [UNESTABLISHED, FREE, CLASSIC, ADVANCE]) {
      for (const profile of [undefined, LOCAL, CLOUD, CLOUD_SIGNED_OUT]) {
        expect(access(profile, ent, { resolving: true })).toBe("resolving");
      }
    }
  });

  it("grants a Classic-shaped and an Advance-shaped entitlement", () => {
    expect(access(CLOUD, CLASSIC)).toBe("granted");
    expect(access(CLOUD, ADVANCE)).toBe("granted");
  });

  it("sends a local profile to create or sign in to an account", () => {
    expect(access(LOCAL, UNESTABLISHED, { sessionLoggedIn: false })).toBe("local_profile");
    expect(access(LOCAL, FREE, { sessionLoggedIn: false })).toBe("local_profile");
  });

  it("asks a signed-out cloud profile to sign in", () => {
    expect(access(CLOUD_SIGNED_OUT, UNESTABLISHED, { sessionLoggedIn: false })).toBe("signed_out");
  });

  it("treats a cloud profile whose session is not LoggedIn as signed out", () => {
    expect(access(CLOUD, UNESTABLISHED, { sessionLoggedIn: false })).toBe("signed_out");
  });

  it("sells only to a verified account that lacks the capability", () => {
    expect(access(CLOUD, FREE)).toBe("upgrade");
  });

  it("treats a hosted_ai-only grant as upgrade, because Insights is its own capability", () => {
    expect(access(CLOUD, entitlement(["hosted_ai"]))).toBe("upgrade");
  });

  it("calls a signed-in account whose plan is not established unverified", () => {
    expect(access(CLOUD, UNESTABLISHED)).toBe("unverified");
  });

  it("never yields upgrade for an unestablished entitlement, for every profile kind", () => {
    for (const profile of [undefined, LOCAL, CLOUD, CLOUD_SIGNED_OUT]) {
      for (const sessionLoggedIn of [true, false]) {
        expect(access(profile, UNESTABLISHED, { sessionLoggedIn })).not.toBe("upgrade");
      }
    }
  });
});
