import type { Dataset } from "@/hooks/useDatasets";
import { DESTINATIONS, type Destination } from "@/lib/navigation";
import type { SyncStatusPayload } from "@/lib/types";

/**
 * What the household view is NOT, and how a member gets back to Today when they ask for it anyway.
 *
 * FR-12: a household ledger answers a narrower set of questions than a personal one. Insights,
 * Retirement, Where to put your money and the Emergency fund are projections of ONE person's
 * career, retirement age and safety net; the Car module is one person's vehicle; Import loads a
 * statement belonging to one person's account and would publish it to the other member. None of
 * them has a household meaning yet, so they are hidden rather than shown refusing.
 *
 * Hiding alone is not the guarantee — a bookmark, the back button, a deep link from a toast or a
 * route the app itself navigated to before the switch all reach a hidden surface with nothing in
 * the way. `isHouseholdHiddenRoute` is what `HouseholdRouteGuard` redirects on.
 */
export const HOUSEHOLD_HIDDEN_ROUTE_PREFIXES = [
  "/insights",
  "/car",
  "/import",
  "/wealth/where-to-put-your-money",
] as const;

/** Where a hidden route lands instead: household Today, which is the Finance landing surface. */
export const HOUSEHOLD_TODAY_PATH = "/";

export function isHouseholdHiddenRoute(pathname: string): boolean {
  return HOUSEHOLD_HIDDEN_ROUTE_PREFIXES.some(
    (prefix) => pathname === prefix || pathname.startsWith(`${prefix}/`)
  );
}

/**
 * The destination strip for a household, derived from the one personal `DESTINATIONS` table rather
 * than restated: a fifth destination is still impossible (rule D8), and a new sub-surface added to
 * Wealth appears in both scopes unless it is named above. Filtering by the SAME predicate the route
 * guard uses is what keeps "hidden in the nav" and "redirected on arrival" from disagreeing.
 */
export function householdDestinations(
  destinations: readonly Destination[] = DESTINATIONS
): Destination[] {
  return destinations
    .filter((destination) => !isHouseholdHiddenRoute(destination.to))
    .map((destination) => ({
      ...destination,
      children: destination.children.filter(
        (child) => !isHouseholdHiddenRoute(child.to)
      ),
    }));
}

/**
 * Whether the household ledger's own sync is running — the green dot of mockup `01-hh-today`.
 *
 * There is exactly one `sync_status` per OPEN dataset, so this can only ever be true while the
 * household dataset is the open one, which is precisely where the mockups put the dot (there is
 * none beside "Our home" on the personal screen).
 *
 * `idle` counts as active and that is the point: idle means joined, up to date and watching, which
 * is the healthy steady state a member wants reassurance about. Every other state is either not
 * linked (`unlinked`, `frozen`), not currently able to sync (`offline`, `clock_skew`,
 * `update_needed`), waiting on an answer (`link_choice_required`, `remote_changed`) or failed
 * (`error`) — a green dot on any of those would claim a running sync that is not running.
 */
export function householdSyncActive(
  payload: SyncStatusPayload | null | undefined,
  householdDatasetId: string | null | undefined
): boolean {
  if (!payload || !householdDatasetId) return false;
  if (payload.dataset_id !== householdDatasetId) return false;
  if (!payload.enabled || payload.paused) return false;
  return payload.state === "idle" || payload.state === "syncing";
}

/** The household kind off the wire: `{"household":{"household_id":"…"}}` (models/mod.rs:1483). */
export function householdIdOfDataset(entry: {
  kind: Dataset["kind"];
}): string | null {
  const kind = entry.kind;
  // Anything that is not the object form (a string kind, or an answer that carries no kind at all)
  // is not a household: a malformed profile read must not take the shell down.
  if (typeof kind !== "object" || kind === null) return null;
  return kind.household?.household_id ?? null;
}

/**
 * Which registry entry is "Me", derived rather than stored.
 *
 * No command answers "which dataset is my personal one", so the registry answers it: the household
 * entry records the member's own `cognito_sub` (`datasets.rs::find_or_create_household_dataset_at`),
 * and the personal profile of that subject is a `cloud-linked` entry carrying the same one — a
 * household needs sync, and sync needs that account to be signed in, so such an entry always
 * exists. Most recently created wins, the deterministic tie-break `datasets::most_recent_for_sub`
 * already uses.
 *
 * `null` rather than a fallback when nothing matches: opening a guessed profile would show one
 * person another person's ledger, which is the one failure this control must not have. The caller
 * renders Me unselectable instead.
 */
export function personalDatasetIdOf(
  entries: readonly Dataset[],
  householdDatasetId: string | null | undefined
): string | null {
  if (!householdDatasetId) return null;

  const household = entries.find((entry) => entry.id === householdDatasetId);
  const subject = household?.cognito_sub ?? null;
  if (!subject) return null;

  const candidates = entries.filter(
    (entry) => entry.kind === "cloud-linked" && entry.cognito_sub === subject
  );
  if (candidates.length === 0) return null;

  return candidates.reduce((newest, entry) =>
    Date.parse(entry.created_at) > Date.parse(newest.created_at) ? entry : newest
  ).id;
}
