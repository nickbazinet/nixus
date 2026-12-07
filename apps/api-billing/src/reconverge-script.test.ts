import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

import {
  ENTITLEMENT_ATTRIBUTE_NAMES,
  ENTITLEMENT_SORT_KEY as SCRIPT_ENTITLEMENT_SORT_KEY,
  REQUIRED_REGION,
  UUID_PATTERN as SCRIPT_UUID_PATTERN,
  VERSION_ATTRIBUTE as SCRIPT_VERSION_ATTRIBUTE,
  reconverge,
  requireCapability,
  requireRegion,
  requireTable,
  requireTiers,
  type CatalogPlanView,
  type EntitlementTable,
  type PlannedUpdate,
  type WriteOutcome,
} from "../scripts/reconverge-entitlements.ts";
import { ENTITLEMENT_ATTRIBUTES } from "./lib/entitlement.ts";
import { ENTITLEMENT_SORT_KEY, UUID_PATTERN, VERSION_ATTRIBUTE } from "./lib/table.ts";

/*
 * Insights IG-4. The script is driven through `reconverge()` over an in-memory table
 * double; no AWS client is constructed and no network call is possible.
 */

const NOW = new Date("2026-12-03T12:00:00Z");
const SUBS = {
  classic: "b7f1c2d3-7055-4c26-8000-abcdef123401",
  advance: "b7f1c2d3-7055-4c26-8000-abcdef123402",
  override: "b7f1c2d3-7055-4c26-8000-abcdef123403",
  backfill: "b7f1c2d3-7055-4c26-8000-abcdef123404",
  free: "b7f1c2d3-7055-4c26-8000-abcdef123405",
  race: "b7f1c2d3-7055-4c26-8000-abcdef123406",
};

const OLD_CLASSIC = ["household_net_worth", "multi_device_sync"];
const OLD_ADVANCE = ["hosted_ai", "household_net_worth", "multi_device_sync"];

const PLANS: CatalogPlanView[] = [
  { tier: "classic", capabilities: ["car_module", "household_net_worth", "insights", "multi_device_sync"] },
  { tier: "classic", capabilities: ["car_module", "household_net_worth", "insights", "multi_device_sync"] },
  {
    tier: "advance",
    capabilities: ["car_module", "hosted_ai", "household_net_worth", "insights", "multi_device_sync"],
  },
];

const INSIGHTS_ALL = { capability: "insights", tiers: ["classic", "advance"] } as const;
const INSIGHTS_ADVANCE = { capability: "insights", tiers: ["advance"] } as const;

type Item = Record<string, unknown>;

function entitlement(sub: string, fields: Item): Item {
  return {
    pk: `USER#${sub}`,
    sk: "ENTITLEMENT",
    status: "active",
    statement: "NXS1.signed-before",
    statement_exp: 1_800_000_000,
    version: 4,
    ...fields,
  };
}

class MemoryTable implements EntitlementTable {
  readonly items = new Map<string, Item>();
  writes = 0;
  /** A concurrent writer that bumps the version just before our write lands. */
  raceOn: string | null = null;

  constructor(items: Item[]) {
    for (const item of items) this.items.set(item.pk as string, structuredClone(item));
  }

  async *scanEntitlements(): AsyncIterable<Item> {
    for (const item of [...this.items.values()]) yield structuredClone(item);
  }

  async conditionalWrite(update: PlannedUpdate, now: Date): Promise<WriteOutcome> {
    const key = `USER#${update.sub}`;
    const stored = this.items.get(key);
    if (stored === undefined) return "version_mismatch";

    if (this.raceOn === key) stored.version = (stored.version as number) + 1;
    if (stored.version !== update.expectedVersion) return "version_mismatch";

    stored.capabilities = [...update.capabilities];
    if (update.stripeCapabilities !== null) {
      stored.stripe_capabilities = [...update.stripeCapabilities];
    }
    stored.statement = "";
    stored.version = (stored.version as number) + 1;
    stored.updated_at = now.toISOString();
    this.writes += 1;
    return "ok";
  }
}

function seed(): MemoryTable {
  return new MemoryTable([
    entitlement(SUBS.classic, { tier: "classic", capabilities: OLD_CLASSIC, source: "stripe" }),
    entitlement(SUBS.advance, {
      tier: "advance",
      capabilities: OLD_ADVANCE,
      stripe_capabilities: OLD_ADVANCE,
      source: "stripe",
    }),
    entitlement(SUBS.override, {
      tier: "advance",
      capabilities: OLD_ADVANCE,
      stripe_capabilities: OLD_CLASSIC,
      status: "none",
      source: "admin",
      admin_expires_at: 1_900_000_000,
    }),
    entitlement(SUBS.backfill, {
      tier: "advance",
      capabilities: OLD_ADVANCE,
      status: "none",
      source: "admin",
      admin_expires_at: 2_100_000_000,
    }),
    entitlement(SUBS.free, { tier: "free", capabilities: [], status: "none", source: "stripe" }),
  ]);
}

describe("the script's literals are the storage boundary's", () => {
  it("spells the same sort key, version attribute and sub shape", () => {
    expect(SCRIPT_ENTITLEMENT_SORT_KEY).toBe(ENTITLEMENT_SORT_KEY);
    expect(SCRIPT_VERSION_ATTRIBUTE).toBe(VERSION_ATTRIBUTE);
    expect(SCRIPT_UUID_PATTERN.source).toBe(UUID_PATTERN.source);
  });

  it("spells every attribute it writes exactly as lib/entitlement.ts does", () => {
    for (const [name, value] of Object.entries(ENTITLEMENT_ATTRIBUTE_NAMES)) {
      expect(
        ENTITLEMENT_ATTRIBUTES[name as keyof typeof ENTITLEMENT_ATTRIBUTES],
        `attribute ${name}`,
      ).toBe(value);
    }
  });

  it("takes the capability from a required, validated argument", () => {
    expect(requireCapability(["--capability=insights"])).toBe("insights");
    expect(requireCapability(["--capability=hosted_ai"])).toBe("hosted_ai");
    expect(() => requireCapability([])).toThrow(/--capability/);
    expect(() => requireCapability(["--capability="])).toThrow(/--capability/);
    expect(() => requireCapability(["--capability=not_a_thing"])).toThrow(/not a known/);
  });

  it("takes the tiers from a required, validated argument", () => {
    expect(requireTiers(["--tiers=classic,advance"])).toEqual(["classic", "advance"]);
    expect(requireTiers(["--tiers=advance"])).toEqual(["advance"]);
    expect(() => requireTiers([])).toThrow(/--tiers/);
    expect(() => requireTiers(["--tiers=gold"])).toThrow(/unknown tier/);
  });
});

describe("a dry run", () => {
  it("writes nothing and prints the counters", async () => {
    const table = seed();
    const before = structuredClone([...table.items.values()]);

    const summary = await reconverge({ table, plans: PLANS, ...INSIGHTS_ALL, apply: false, now: NOW });

    expect(table.writes).toBe(0);
    expect([...table.items.values()]).toEqual(before);
    expect(summary).toMatchObject({
      scanned: 5,
      paid: 4,
      already_granted: 0,
      would_update: 2,
      admin_would_update: 2,
      skipped_unusable_key: 0,
    });
  });

  it("counts an unusable partition key and leaves it alone", async () => {
    const table = new MemoryTable([{ pk: "USER#not-a-sub", sk: "ENTITLEMENT", tier: "classic" }]);
    const summary = await reconverge({ table, plans: PLANS, ...INSIGHTS_ALL, apply: true, now: NOW });
    expect(summary.skipped_unusable_key).toBe(1);
    expect(table.writes).toBe(0);
  });
});

describe("--apply", () => {
  it("recomputes a stripe Classic and a stripe Advance record from the catalog", async () => {
    const table = seed();
    await reconverge({ table, plans: PLANS, ...INSIGHTS_ALL, apply: true, now: NOW });

    const classic = table.items.get(`USER#${SUBS.classic}`)!;
    expect(classic.capabilities).toEqual(["car_module", "household_net_worth", "insights", "multi_device_sync"]);
    expect(classic.statement).toBe("");
    expect(classic.version).toBe(5);

    const advance = table.items.get(`USER#${SUBS.advance}`)!;
    const advanceNames = ["car_module", "hosted_ai", "household_net_worth", "insights", "multi_device_sync"];
    expect(advance.capabilities).toEqual(advanceNames);
    expect(advance.stripe_capabilities).toEqual(advanceNames);
    expect(advance.statement).toBe("");
  });

  it("adds insights to a live admin override and keeps its expiry", async () => {
    const table = seed();
    await reconverge({ table, plans: PLANS, ...INSIGHTS_ALL, apply: true, now: NOW });

    const override = table.items.get(`USER#${SUBS.override}`)!;
    expect(override.capabilities).toEqual([
      "hosted_ai",
      "household_net_worth",
      "insights",
      "multi_device_sync",
    ]);
    expect(override.stripe_capabilities).toEqual([
      "household_net_worth",
      "insights",
      "multi_device_sync",
    ]);
    expect(override.admin_expires_at).toBe(1_900_000_000);
    expect(override.source).toBe("admin");
    expect(override.statement).toBe("");
    expect(override.version).toBe(5);
  });

  it("adds insights to an Epic G backfill record and keeps its expiry", async () => {
    const table = seed();
    await reconverge({ table, plans: PLANS, ...INSIGHTS_ALL, apply: true, now: NOW });

    const backfill = table.items.get(`USER#${SUBS.backfill}`)!;
    expect(backfill.capabilities).toContain("insights");
    expect(backfill.admin_expires_at).toBe(2_100_000_000);
    expect(backfill).not.toHaveProperty("stripe_capabilities");
  });

  it("leaves a free record untouched", async () => {
    const table = seed();
    const before = structuredClone(table.items.get(`USER#${SUBS.free}`));
    await reconverge({ table, plans: PLANS, ...INSIGHTS_ALL, apply: true, now: NOW });
    expect(table.items.get(`USER#${SUBS.free}`)).toEqual(before);
  });

  it("counts a version race as skipped and does not overwrite the winner", async () => {
    const table = seed();
    table.raceOn = `USER#${SUBS.classic}`;

    const summary = await reconverge({ table, plans: PLANS, ...INSIGHTS_ALL, apply: true, now: NOW });

    expect(summary.skipped_version).toBe(1);
    expect(summary.updated).toBe(1);
    expect(summary.admin_updated).toBe(2);
    expect(table.items.get(`USER#${SUBS.classic}`)!.capabilities).toEqual(OLD_CLASSIC);
  });

  it("is a no-op the second time", async () => {
    const table = seed();
    await reconverge({ table, plans: PLANS, ...INSIGHTS_ALL, apply: true, now: NOW });
    const writesAfterFirst = table.writes;
    const snapshot = structuredClone([...table.items.values()]);

    const second = await reconverge({ table, plans: PLANS, ...INSIGHTS_ALL, apply: true, now: NOW });

    expect(table.writes).toBe(writesAfterFirst);
    expect([...table.items.values()]).toEqual(snapshot);
    expect(second).toMatchObject({ paid: 4, already_granted: 4, updated: 0, admin_updated: 0 });

    const dry = await reconverge({ table, plans: PLANS, ...INSIGHTS_ALL, apply: false, now: NOW });
    expect(dry.would_update + dry.admin_would_update).toBe(0);
  });

  it("refuses to run when the catalog would remove a capability a subscriber holds", async () => {
    const wrongClassic: CatalogPlanView[] = [
      { tier: "classic", capabilities: ["household_net_worth", "insights"] },
      ...PLANS.filter((plan) => plan.tier === "advance"),
    ];
    const table = seed();
    await expect(
      reconverge({ table, plans: wrongClassic, ...INSIGHTS_ALL, apply: true, now: NOW }),
    ).rejects.toThrow(/would remove multi_device_sync/);
    expect(table.writes).toBe(0);
  });

  it("refuses to run while the published catalog lacks the capability", async () => {
    const stale: CatalogPlanView[] = [
      { tier: "classic", capabilities: ["household_net_worth", "multi_device_sync"] },
    ];
    const table = seed();
    await expect(reconverge({ table, plans: stale, ...INSIGHTS_ALL, apply: true, now: NOW })).rejects.toThrow(
      /refusing to --apply/,
    );
    expect(table.writes).toBe(0);
  });
});

describe("an Advance-only run (--tiers=advance)", () => {
  const ADVANCE_ONLY_PLANS: CatalogPlanView[] = [
    { tier: "classic", capabilities: OLD_CLASSIC },
    { tier: "classic", capabilities: OLD_CLASSIC },
    {
      tier: "advance",
      capabilities: ["car_module", "hosted_ai", "household_net_worth", "insights", "multi_device_sync"],
    },
  ];
  const CLASSIC_ADMIN = "b7f1c2d3-7055-4c26-8000-abcdef123407";

  function seedWithClassicAdmin(): MemoryTable {
    const table = seed();
    table.items.set(
      `USER#${CLASSIC_ADMIN}`,
      entitlement(CLASSIC_ADMIN, {
        tier: "classic",
        capabilities: OLD_CLASSIC,
        status: "none",
        source: "admin",
        admin_expires_at: 1_900_000_000,
      }),
    );
    return table;
  }

  it("applies even though the Classic plans do not list the capability", async () => {
    const table = seedWithClassicAdmin();
    const summary = await reconverge({
      table,
      plans: ADVANCE_ONLY_PLANS,
      ...INSIGHTS_ADVANCE,
      apply: true,
      now: NOW,
    });
    expect(summary.updated).toBe(1);
    expect(summary.admin_updated).toBe(2);
    expect(table.items.get(`USER#${SUBS.advance}`)!.capabilities).toContain("insights");
    expect(table.items.get(`USER#${SUBS.override}`)!.capabilities).toContain("insights");
  });

  it("never adds the capability to a Classic record, stripe or admin", async () => {
    const table = seedWithClassicAdmin();
    const classicBefore = structuredClone([
      table.items.get(`USER#${SUBS.classic}`),
      table.items.get(`USER#${CLASSIC_ADMIN}`),
    ]);
    await reconverge({
      table,
      plans: ADVANCE_ONLY_PLANS,
      ...INSIGHTS_ADVANCE,
      apply: true,
      now: NOW,
    });
    expect([
      table.items.get(`USER#${SUBS.classic}`),
      table.items.get(`USER#${CLASSIC_ADMIN}`),
    ]).toEqual(classicBefore);

    const dry = await reconverge({
      table,
      plans: ADVANCE_ONLY_PLANS,
      ...INSIGHTS_ADVANCE,
      apply: false,
      now: NOW,
    });
    expect(dry.would_update + dry.admin_would_update).toBe(0);
  });

  it("still refuses when an Advance plan lacks the capability", async () => {
    const table = seed();
    await expect(
      reconverge({
        table,
        plans: [{ tier: "advance", capabilities: OLD_ADVANCE }],
        ...INSIGHTS_ADVANCE,
        apply: true,
        now: NOW,
      }),
    ).rejects.toThrow(/refusing to --apply/);
    expect(table.writes).toBe(0);
  });
});

describe("the script holds no signing power and runs only with an explicit target", () => {
  const SOURCE = readFileSync(
    resolve(dirname(fileURLToPath(import.meta.url)), "../scripts/reconverge-entitlements.ts"),
    "utf8",
  );
  const IMPORTS = SOURCE.split("\n").filter((line) => /^\s*(import|} from)/.test(line));

  it("imports no KMS client and calls no signing function", () => {
    expect(IMPORTS.join("\n")).not.toMatch(/kms/i);
    expect(SOURCE).not.toMatch(/SignCommand|signStatement|GetPublicKey/);
  });

  it("clears the statement instead of minting one", () => {
    expect(SOURCE).toContain('":empty": ""');
  });

  it("refuses to run without a table name or outside us-east-1", () => {
    expect(() => requireTable([])).toThrow(/--table/);
    expect(requireTable(["--table=nixus-billing-BillingTable-X"])).toBe(
      "nixus-billing-BillingTable-X",
    );

    const saved = { region: process.env.AWS_REGION, fallback: process.env.AWS_DEFAULT_REGION };
    try {
      delete process.env.AWS_REGION;
      delete process.env.AWS_DEFAULT_REGION;
      expect(() => requireRegion()).toThrow(/AWS_REGION is not set/);
      process.env.AWS_REGION = "eu-west-1";
      expect(() => requireRegion()).toThrow(/refusing to run/);
      process.env.AWS_REGION = REQUIRED_REGION;
      expect(requireRegion()).toBe(REQUIRED_REGION);
    } finally {
      if (saved.region === undefined) delete process.env.AWS_REGION;
      else process.env.AWS_REGION = saved.region;
      if (saved.fallback === undefined) delete process.env.AWS_DEFAULT_REGION;
      else process.env.AWS_DEFAULT_REGION = saved.fallback;
    }
  });
});
