import { useHouseholdStatus, isHouseholdMember, useInHouseholdView } from "@/hooks/useHousehold";
import { useHouseholdMe } from "@/hooks/useHouseholdAdmin";
import { useAccounts } from "@/hooks/useAccounts";
import { useAssets } from "@/hooks/useAssets";

/**
 * FR-17 / UX-DR5: who may see a "Share with household" control, and whose name the helper says.
 *
 * Two conditions, both necessary. The person has to BE a member — a non-member never sees the
 * control at all, not a disabled one (the switcher's own rule, FR-35) — and the ledger on screen
 * has to be their PERSONAL one: the flag belongs to the member's own item, and the household view
 * holds no row it could be set on. `grace` counts as a member: their household ledger is read-only
 * (HD-9) but their own accounts are not, so they may still change their mind about what they show.
 *
 * It registers no listener and starts no fetch the always-mounted switcher has not already
 * started, so every row on the Accounts page can ask it without adding IPC.
 */
export function useCanShareWithHousehold(): boolean {
  const status = useHouseholdStatus().data ?? null;
  const { inHousehold } = useInHouseholdView();

  return isHouseholdMember(status) && !inHousehold;
}

/**
 * The partner's display name for the helper line, or `null` when this computer cannot name them.
 *
 * `household_me` is the only source of the roster and it costs a round trip, so it is fetched ONLY
 * for a member and only from a mounted control — the toggle lives inside a row menu and an edit
 * form, both of which mount on open, so a member who never opens either pays nothing. The 30 s
 * `staleTime` of that query means a member opening ten row menus in a row asks once.
 *
 * `null` is a first-class answer and the copy has wording for it (`shareHelperGeneric`): the
 * roster is a network read that may not have arrived, the partner may not have accepted yet, and a
 * `removed` tombstone is not a person who can see anything. Naming the wrong person on a privacy
 * control would be worse than naming nobody.
 */
export function useHouseholdPartnerName(): string | null {
  const status = useHouseholdStatus().data ?? null;
  const member = isHouseholdMember(status);
  const me = useHouseholdMe({ enabled: member });

  const membership = me.data?.membership ?? null;
  if (!membership) return null;

  const partner = membership.members.find(
    (candidate) =>
      candidate.member_sub !== membership.member_sub &&
      candidate.status !== "removed"
  );

  return partner?.display_name ?? null;
}

/**
 * How many personal items this member currently shares — the N of mockup `14-set-member`'s
 * "shares N items" and of the privacy card's "the N items you share".
 *
 * `null`, never 0, when the answer is not this computer's to give: in household view the open
 * ledger's rows are the household's own, so counting `share_with_household` there would report the
 * household's flags as the member's choices. The two reads are the ones every Wealth surface
 * already caches, so a member on Settings pays no extra IPC for the count.
 */
export function useSharedItemCount(): number | null {
  const canShare = useCanShareWithHousehold();
  const accounts = useAccounts();
  const assets = useAssets();

  if (!canShare) return null;

  return (
    (accounts.data ?? []).filter((account) => account.share_with_household).length +
    (assets.data ?? []).filter((asset) => asset.share_with_household).length
  );
}
