/**
 * Reconverge existing entitlement records onto a capability (first used for Insights, IG-4).
 *
 * Adding a capability to a tier in Stripe only reaches a subscriber on their next
 * webhook event, which for a yearly plan can be a year away. This script gives every
 * EXISTING paid record the new capability once, so no subscriber is locked out of a
 * feature their plan includes (NFR-1).
 *
 * - `source = stripe`: `capabilities` (and `stripe_capabilities`, when present) are
 *   recomputed from the CURRENT public catalog (`GET /plans`), which the authority
 *   itself derives with `deriveProductGrant`. This script never re-implements that
 *   derivation, and it needs no Stripe credential: the catalog is read from the
 *   deployed API.
 * - `source = admin` (a live override or an Epic G backfill record): the target
 *   capability is added to the existing grant when it already is a paid set. The
 *   override expiry is never touched.
 * - Every write clears `statement` to `""` and bumps `version`, conditional on the
 *   previous `version`. The read path re-signs a statement-less record
 *   (`needsRefresh`), exactly as for the entitlement backfill, so this script holds no
 *   KMS grant and signs nothing.
 *
 * Run (Node 24+ strips the types natively), dry run by default:
 *
 *   AWS_PROFILE=temp AWS_REGION=us-east-1 \
 *     node --experimental-strip-types apps/api-billing/scripts/reconverge-entitlements.ts \
 *       --capability=<name> --tiers=<tier,tier> \
 *       --table=<BillingTableName> --plans-endpoint=<ApiEndpoint>
 *
 *   `--capability` (a name in the closed union) and `--tiers` (`classic,advance` or `advance`)
 *   are both required. Only records of those tiers may gain the capability.
 *
 *   Add --apply to write. `--apply` refuses to run unless every published plan of those tiers
 *   lists the capability: otherwise a Stripe-sourced record would be recomputed WITHOUT it.
 *
 * The table name is an explicit argument, read back from the deployed stack output
 * `BillingTableName` by the operator, never baked in.
 */

import { DynamoDBClient } from "@aws-sdk/client-dynamodb";
import {
  DynamoDBDocumentClient,
  ScanCommand,
  UpdateCommand,
} from "@aws-sdk/lib-dynamodb";

// Imported by path, not through the `@nixus/shared` barrel: that barrel re-exports the React
// UI surface, which cannot load in a plain Node process running this script.
import {
  isBillingCapability,
  toBillingCapabilities,
  type BillingCapability,
} from "../../../packages/shared/src/types/billing.ts";

/* -------------------------------------------------------------------------- */
/* Constants (parity with src/lib/table.ts and src/lib/entitlement.ts is pinned by test) */
/* -------------------------------------------------------------------------- */

export const REQUIRED_REGION = "us-east-1";

/** The paid tiers a run may be scoped to. */
export const PAID_TIERS = ["classic", "advance"] as const;

export const USER_PARTITION_KEY_PREFIX = "USER#";
export const ENTITLEMENT_SORT_KEY = "ENTITLEMENT";
export const VERSION_ATTRIBUTE = "version";

export const ENTITLEMENT_ATTRIBUTE_NAMES = {
  tier: "tier",
  capabilities: "capabilities",
  source: "source",
  statement: "statement",
  updatedAt: "updated_at",
  adminExpiresAt: "admin_expires_at",
  stripeCapabilities: "stripe_capabilities",
} as const;

/** The 8-4-4-4-12 hex shape only, as in `src/lib/table.ts`. */
export const UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/* -------------------------------------------------------------------------- */
/* Pure classification                                                         */
/* -------------------------------------------------------------------------- */

/** The slice of a published plan this script reads (`GET /plans`). */
export interface CatalogPlanView {
  readonly tier: string;
  readonly capabilities: readonly string[];
}

/** tier -> the capability set that tier currently publishes. */
export type CatalogByTier = ReadonlyMap<string, readonly BillingCapability[]>;

export function catalogByTier(plans: readonly CatalogPlanView[]): CatalogByTier {
  const grouped = new Map<string, string[]>();
  for (const plan of plans) {
    grouped.set(plan.tier, [...(grouped.get(plan.tier) ?? []), ...plan.capabilities]);
  }
  return new Map(
    [...grouped].map(([tier, names]) => [tier, toBillingCapabilities(names)]),
  );
}

/** Every published plan of the target tiers lists the capability: the precondition of `--apply`. */
export function catalogListsTarget(
  plans: readonly CatalogPlanView[],
  capability: BillingCapability,
  tiers: readonly string[],
): boolean {
  const scoped = plans.filter((plan) => tiers.includes(plan.tier));
  return scoped.length > 0 && scoped.every((plan) => plan.capabilities.includes(capability));
}

export function subFromUserPartitionKey(pk: unknown): string | null {
  if (typeof pk !== "string" || !pk.startsWith(USER_PARTITION_KEY_PREFIX)) return null;
  const sub = pk.slice(USER_PARTITION_KEY_PREFIX.length);
  return UUID_PATTERN.test(sub) ? sub : null;
}

export type Source = "stripe" | "admin" | "other";

/** Same reading as `readSource` in `src/lib/entitlement.ts`: absent or malformed is stripe. */
export function sourceOf(item: Record<string, unknown>): Source {
  const value = item[ENTITLEMENT_ATTRIBUTE_NAMES.source];
  if (value === "admin") return "admin";
  if (value === "app_store" || value === "play") return "other";
  return "stripe";
}

function capabilitiesOf(value: unknown): readonly BillingCapability[] {
  return toBillingCapabilities(value);
}

export interface PlannedUpdate {
  readonly sub: string;
  readonly source: "stripe" | "admin";
  readonly expectedVersion: number | null;
  readonly capabilities: readonly BillingCapability[];
  readonly stripeCapabilities: readonly BillingCapability[] | null;
}

export type Classification =
  | { readonly kind: "unusable_key" }
  | { readonly kind: "not_paid" }
  | { readonly kind: "out_of_scope" }
  | { readonly kind: "other_source" }
  | { readonly kind: "already_granted" }
  | { readonly kind: "update"; readonly update: PlannedUpdate };

/**
 * Decides what one stored ENTITLEMENT item needs. Operations may read `tier` (a gate
 * may not): a stripe-sourced record is only paid when its tier is one the catalog
 * currently publishes.
 */
export function classify(
  item: Record<string, unknown>,
  catalog: CatalogByTier,
  capability: BillingCapability,
  tiers: readonly string[],
): Classification {
  const sub = subFromUserPartitionKey(item.pk);
  if (sub === null) return { kind: "unusable_key" };

  const source = sourceOf(item);
  if (source === "other") return { kind: "other_source" };

  const tier = item[ENTITLEMENT_ATTRIBUTE_NAMES.tier];
  const stored = capabilitiesOf(item[ENTITLEMENT_ATTRIBUTE_NAMES.capabilities]);
  const inScope = typeof tier === "string" && tiers.includes(tier);
  const storedStripe = item[ENTITLEMENT_ATTRIBUTE_NAMES.stripeCapabilities];
  const rawVersion = item[VERSION_ATTRIBUTE];
  const expectedVersion =
    typeof rawVersion === "number" && Number.isInteger(rawVersion) ? rawVersion : null;

  if (source === "stripe") {
    const published = typeof tier === "string" ? catalog.get(tier) : undefined;
    if (published === undefined || published.length === 0) return { kind: "not_paid" };
    if (!inScope) return { kind: "out_of_scope" };

    const stripeCapabilities =
      storedStripe === undefined ? null : capabilitiesOf(storedStripe);
    const upToDate =
      sameSet(stored, published) &&
      (stripeCapabilities === null || sameSet(stripeCapabilities, published));
    if (upToDate) return { kind: "already_granted" };

    return {
      kind: "update",
      update: {
        sub,
        source,
        expectedVersion,
        capabilities: published,
        stripeCapabilities: stripeCapabilities === null ? null : published,
      },
    };
  }

  // source = admin: only a record that already grants a paid capability set gains it.
  if (stored.length === 0) return { kind: "not_paid" };
  if (!inScope) return { kind: "out_of_scope" };

  const storedAdminStripe =
    storedStripe === undefined ? null : capabilitiesOf(storedStripe);
  const needsPrimary = !stored.includes(capability);
  const needsStripe =
    storedAdminStripe !== null &&
    storedAdminStripe.length > 0 &&
    !storedAdminStripe.includes(capability);
  if (!needsPrimary && !needsStripe) return { kind: "already_granted" };

  return {
    kind: "update",
    update: {
      sub,
      source,
      expectedVersion,
      capabilities: toBillingCapabilities([...stored, capability]),
      stripeCapabilities:
        storedAdminStripe !== null && storedAdminStripe.length > 0
          ? toBillingCapabilities([...storedAdminStripe, capability])
          : null,
    },
  };
}

function sameSet(
  left: readonly BillingCapability[],
  right: readonly BillingCapability[],
): boolean {
  return left.length === right.length && left.every((name, index) => name === right[index]);
}

/* -------------------------------------------------------------------------- */
/* Counters                                                                    */
/* -------------------------------------------------------------------------- */

export interface ReconvergeSummary {
  scanned: number;
  paid: number;
  already_granted: number;
  would_update: number;
  admin_would_update: number;
  skipped_unusable_key: number;
  skipped_other_source: number;
  updated: number;
  admin_updated: number;
  skipped_version: number;
  failed: number;
}

export function emptySummary(): ReconvergeSummary {
  return {
    scanned: 0,
    paid: 0,
    already_granted: 0,
    would_update: 0,
    admin_would_update: 0,
    skipped_unusable_key: 0,
    skipped_other_source: 0,
    updated: 0,
    admin_updated: 0,
    skipped_version: 0,
    failed: 0,
  };
}

export function formatSummary(summary: ReconvergeSummary): string {
  return [
    "",
    "Summary",
    ...Object.entries(summary).map(([name, count]) => `  ${name.padEnd(22)}${count}`),
    "",
  ].join("\n");
}

/* -------------------------------------------------------------------------- */
/* The run, over an injectable table                                           */
/* -------------------------------------------------------------------------- */

export type WriteOutcome = "ok" | "version_mismatch";

/** The only two table operations the run needs. Real in `main()`, in-memory in tests. */
export interface EntitlementTable {
  scanEntitlements(): AsyncIterable<Record<string, unknown>>;
  /** Sets capabilities (+ stripe_capabilities), clears `statement`, bumps `version`. */
  conditionalWrite(update: PlannedUpdate, now: Date): Promise<WriteOutcome>;
}

export async function reconverge(args: {
  readonly table: EntitlementTable;
  readonly plans: readonly CatalogPlanView[];
  readonly capability: BillingCapability;
  readonly tiers: readonly string[];
  readonly apply: boolean;
  readonly now: Date;
  readonly log?: (line: string) => void;
}): Promise<ReconvergeSummary> {
  const { table, plans, capability, tiers, apply, now } = args;
  const log = args.log ?? (() => undefined);
  const catalog = catalogByTier(plans);
  const summary = emptySummary();

  if (apply && !catalogListsTarget(plans, capability, tiers)) {
    throw new Error(
      `refusing to --apply: the published catalog does not list ${capability} on every ${tiers.join("/")} plan, so stripe-sourced records would be recomputed without it`,
    );
  }

  if (apply) {
    // A reconverge adds a capability. A catalog that would also TAKE ONE AWAY (a Product edited
    // wrongly in Stripe) is a different decision, and one a live subscriber pays for.
    for await (const item of table.scanEntitlements()) {
      const verdict = classify(item, catalog, capability, tiers);
      if (verdict.kind !== "update") continue;
      const current = capabilitiesOf(item[ENTITLEMENT_ATTRIBUTE_NAMES.capabilities]);
      const removed = current.filter((name) => !verdict.update.capabilities.includes(name));
      if (removed.length > 0) {
        throw new Error(
          `refusing to --apply: the published catalog would remove ${removed.join(",")} from ${verdict.update.sub}. Fix the Stripe Product metadata first`,
        );
      }
    }
  }

  for await (const item of table.scanEntitlements()) {
    summary.scanned += 1;
    const verdict = classify(item, catalog, capability, tiers);

    if (verdict.kind === "unusable_key") {
      summary.skipped_unusable_key += 1;
      log(`[note]   SKIPPED, unusable partition key: ${JSON.stringify(item.pk)}`);
      continue;
    }
    if (verdict.kind === "other_source") {
      summary.skipped_other_source += 1;
      continue;
    }
    if (verdict.kind === "not_paid" || verdict.kind === "out_of_scope") continue;

    summary.paid += 1;
    if (verdict.kind === "already_granted") {
      summary.already_granted += 1;
      continue;
    }

    const { update } = verdict;
    if (!apply) {
      if (update.source === "admin") summary.admin_would_update += 1;
      else summary.would_update += 1;
      log(
        `[dry-run] ${update.source} ${update.sub}: capabilities -> ${update.capabilities.join(",")}`,
      );
      continue;
    }

    try {
      const outcome = await table.conditionalWrite(update, now);
      if (outcome === "version_mismatch") {
        summary.skipped_version += 1;
        log(`[note]   SKIPPED ${update.sub}: the record changed since it was read`);
      } else {
        if (update.source === "admin") summary.admin_updated += 1;
        else summary.updated += 1;
        log(`[applied] ${update.source} ${update.sub}`);
      }
    } catch (error) {
      summary.failed += 1;
      // Never the error object wholesale: a DynamoDB error echoes the item (AD-14).
      log(
        `[note]   FAILED ${update.sub}: ${error instanceof Error ? error.name : "unknown error"}`,
      );
    }
  }

  return summary;
}

/* -------------------------------------------------------------------------- */
/* AWS plumbing                                                                */
/* -------------------------------------------------------------------------- */

export function argValue(argv: readonly string[], name: string): string | undefined {
  const prefix = `--${name}=`;
  const found = argv.find((entry) => entry.startsWith(prefix));
  const value = found?.slice(prefix.length);
  return value === undefined || value.length === 0 ? undefined : value;
}

export function requireCapability(argv: readonly string[]): BillingCapability {
  const value = argValue(argv, "capability");
  if (value === undefined) {
    throw new Error("--capability=<name> is required (a name in BILLING_CAPABILITIES)");
  }
  if (!isBillingCapability(value)) {
    throw new Error(`--capability=${value} is not a known billing capability`);
  }
  return value;
}

export function requireTiers(argv: readonly string[]): readonly string[] {
  const value = argValue(argv, "tiers");
  if (value === undefined) {
    throw new Error("--tiers=<tier,tier> is required (for example classic,advance, or advance)");
  }
  const tiers = [...new Set(value.split(",").map((tier) => tier.trim()))];
  const unknown = tiers.filter((tier) => !(PAID_TIERS as readonly string[]).includes(tier));
  if (unknown.length > 0) {
    throw new Error(`--tiers has unknown tier(s) ${unknown.join(",")}; use ${PAID_TIERS.join(",")}`);
  }
  return tiers;
}

export function requireRegion(): string {
  const region = process.env.AWS_REGION ?? process.env.AWS_DEFAULT_REGION;
  if (!region) throw new Error("AWS_REGION is not set");
  if (region !== REQUIRED_REGION) {
    throw new Error(`refusing to run: the stack lives in ${REQUIRED_REGION}, not ${region}`);
  }
  return region;
}

export function requireTable(argv: readonly string[]): string {
  const tableName = argValue(argv, "table");
  if (tableName === undefined) {
    throw new Error(
      "--table=<BillingTableName> is required (read it from the nixus-billing stack output)",
    );
  }
  return tableName;
}

export function dynamoTable(
  documents: DynamoDBDocumentClient,
  tableName: string,
): EntitlementTable {
  return {
    async *scanEntitlements() {
      let startKey: Record<string, unknown> | undefined;
      do {
        const page = await documents.send(
          new ScanCommand({
            TableName: tableName,
            FilterExpression: "#sk = :entitlement",
            ExpressionAttributeNames: { "#sk": "sk" },
            ExpressionAttributeValues: { ":entitlement": ENTITLEMENT_SORT_KEY },
            ExclusiveStartKey: startKey,
          }),
        );
        for (const item of page.Items ?? []) yield item;
        startKey = page.LastEvaluatedKey;
      } while (startKey !== undefined);
    },

    async conditionalWrite(update, now) {
      const names: Record<string, string> = {
        "#caps": ENTITLEMENT_ATTRIBUTE_NAMES.capabilities,
        "#statement": ENTITLEMENT_ATTRIBUTE_NAMES.statement,
        "#version": VERSION_ATTRIBUTE,
        "#updated": ENTITLEMENT_ATTRIBUTE_NAMES.updatedAt,
      };
      const values: Record<string, unknown> = {
        ":caps": [...update.capabilities],
        ":empty": "",
        ":one": 1,
        ":now": now.toISOString(),
      };
      const sets = [
        "#caps = :caps",
        "#statement = :empty",
        "#version = if_not_exists(#version, :zero) + :one",
        "#updated = :now",
      ];
      values[":zero"] = 0;

      if (update.stripeCapabilities !== null) {
        names["#stripeCaps"] = ENTITLEMENT_ATTRIBUTE_NAMES.stripeCapabilities;
        values[":stripeCaps"] = [...update.stripeCapabilities];
        sets.push("#stripeCaps = :stripeCaps");
      }

      let condition = "attribute_exists(pk) AND attribute_not_exists(#version)";
      if (update.expectedVersion !== null) {
        condition = "attribute_exists(pk) AND #version = :expected";
        values[":expected"] = update.expectedVersion;
      }

      try {
        await documents.send(
          new UpdateCommand({
            TableName: tableName,
            Key: {
              pk: `${USER_PARTITION_KEY_PREFIX}${update.sub}`,
              sk: ENTITLEMENT_SORT_KEY,
            },
            UpdateExpression: `SET ${sets.join(", ")}`,
            ConditionExpression: condition,
            ExpressionAttributeNames: names,
            ExpressionAttributeValues: values,
          }),
        );
        return "ok";
      } catch (error) {
        if (error instanceof Error && error.name === "ConditionalCheckFailedException") {
          return "version_mismatch";
        }
        throw error;
      }
    },
  };
}

async function fetchPlans(endpoint: string): Promise<CatalogPlanView[]> {
  const response = await fetch(`${endpoint.replace(/\/+$/, "")}/plans`);
  if (!response.ok) throw new Error(`GET /plans answered ${response.status}`);
  const body = (await response.json()) as { plans?: CatalogPlanView[] };
  if (!Array.isArray(body.plans)) throw new Error("GET /plans returned no plans array");
  return body.plans;
}

async function main(): Promise<void> {
  const region = requireRegion();
  const capability = requireCapability(process.argv);
  const tiers = requireTiers(process.argv);
  const tableName = requireTable(process.argv);
  const endpoint = argValue(process.argv, "plans-endpoint") ?? process.env.BILLING_API_ENDPOINT;
  if (endpoint === undefined) {
    throw new Error("--plans-endpoint=<ApiEndpoint> (or BILLING_API_ENDPOINT) is required");
  }
  const apply = process.argv.includes("--apply");

  const documents = DynamoDBDocumentClient.from(new DynamoDBClient({ region }), {
    marshallOptions: { removeUndefinedValues: true },
  });
  const plans = await fetchPlans(endpoint);

  process.stdout.write(
    [
      `Entitlement reconverge - region=${region} ${apply ? "APPLY" : "DRY RUN (pass --apply to write)"}`,
      `  table       ${tableName}`,
      `  target      ${capability} on ${tiers.join(",")}`,
      `  catalog     ${plans.map((plan) => `${plan.tier}:${[...plan.capabilities].sort().join("+")}`).join(" ")}`,
      "",
    ].join("\n"),
  );

  const summary = await reconverge({
    table: dynamoTable(documents, tableName),
    plans,
    capability,
    tiers,
    apply,
    now: new Date(),
    log: (line) => process.stdout.write(`${line}\n`),
  });

  process.stdout.write(formatSummary(summary));
  if (summary.failed > 0) process.exitCode = 1;
}

/* The module is imported by src/reconverge-script.test.ts for its pure functions;
 * only a direct `node` run executes the AWS path. */
if (process.argv[1]?.endsWith("reconverge-entitlements.ts") === true) {
  main().catch((error: unknown) => {
    process.stderr.write(
      `reconverge-entitlements failed: ${error instanceof Error ? error.message : "unknown error"}\n`,
    );
    process.exitCode = 1;
  });
}
