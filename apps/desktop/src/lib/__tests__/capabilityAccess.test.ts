import { describe, expect, it } from "vitest";
import type { BillingCapability } from "@nixus/shared";
import type { ActiveProfile } from "@/hooks/useDatasets";
import { type BillingEntitlement } from "@/lib/billing";
import { capabilityAccessOf } from "@/lib/capabilityAccess";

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
const FREE = entitlement([]);

const CAPABILITIES: BillingCapability[] = ["insights", "hosted_ai", "car_module"];

describe.each(CAPABILITIES)("capabilityAccessOf(%s)", (capability) => {
  const other: BillingCapability = capability === "hosted_ai" ? "insights" : "hosted_ai";
  const HOLDER = entitlement([capability, "household_net_worth", "multi_device_sync"]);
  const OTHER_ONLY = entitlement([other]);

  function access(
    profile: ActiveProfile | null | undefined,
    ent: BillingEntitlement,
    options: { resolving?: boolean; sessionLoggedIn?: boolean } = {},
  ) {
    return capabilityAccessOf(capability, {
      profile,
      resolving: options.resolving ?? false,
      sessionLoggedIn: options.sessionLoggedIn ?? true,
      entitlement: ent,
    });
  }

  it("is resolving while anything loads, whatever the entitlement says", () => {
    for (const ent of [UNESTABLISHED, FREE, HOLDER, OTHER_ONLY]) {
      for (const profile of [undefined, LOCAL, CLOUD, CLOUD_SIGNED_OUT]) {
        expect(access(profile, ent, { resolving: true })).toBe("resolving");
      }
    }
  });

  it("treats a null profile like one that has not loaded, and never throws", () => {
    expect(access(null, FREE)).toBe("upgrade");
    expect(access(null, HOLDER)).toBe("granted");
  });

  it("grants an entitlement that carries the capability", () => {
    expect(access(CLOUD, HOLDER)).toBe("granted");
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

  it("treats another capability's grant as upgrade, because each capability is its own", () => {
    expect(access(CLOUD, OTHER_ONLY)).toBe("upgrade");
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
