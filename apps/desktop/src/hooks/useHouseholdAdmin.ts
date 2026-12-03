import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import type { HouseholdMe } from "@nixus/shared";
import { queryKeys } from "@/lib/constants";
import {
  isHouseholdMember,
  useHouseholdStatus,
  type HouseholdStatus,
} from "@/hooks/useHousehold";

/**
 * Settings › Household and the invite-received callout, in hooks (36.10).
 *
 * Every mutation here invalidates `queryKeys.household.all` and nothing narrower: the five facts
 * these surfaces read — the cached status, the roster, the caller's pending invites, the
 * invitations this computer sent and which dataset is open — all move together when a membership
 * changes, and a narrower invalidation is how a renamed household keeps its old name in the
 * switcher.
 */

/** One invitation this computer sent, from `household::sent_invites`. */
export interface SentInvite {
  invite_id: string;
  household_id: string;
  email: string;
  /** RFC 3339 UTC. */
  expires_at: string;
}

/**
 * The roster and this person's own pending invitations, from `GET /v1/household/me`.
 *
 * `enabled` is the caller's, because this is the one household read that costs a round trip: the
 * settings surface asks for it, and Today asks only while the person is in no household (an
 * invitation cannot be addressed to a member — 36.4 resolves `pending_invites` only when the
 * membership is null).
 *
 * `retry: false` and no error surface above it for the same reason `useHouseholdStatus` has none:
 * a rejection means no IPC or no service, and NFR-8 says neither may break the surface. The
 * caller renders what the cached status already told it.
 */
export function useHouseholdMe({
  enabled,
  pollMs,
}: {
  enabled: boolean;
  /** Re-ask on this interval: an invitation nobody emails about must still find its invitee. */
  pollMs?: number;
}) {
  return useQuery({
    queryKey: queryKeys.household.me,
    queryFn: () => invoke<HouseholdMe>("household_me"),
    enabled,
    retry: false,
    staleTime: 30_000,
    refetchInterval: enabled && pollMs !== undefined ? pollMs : false,
  });
}

/** The still-live invitations this computer sent (a local read, so it is cheap and offline). */
export function useSentInvites({ enabled }: { enabled: boolean }) {
  return useQuery({
    queryKey: queryKeys.household.sentInvites,
    queryFn: () => invoke<SentInvite[]>("household_sent_invites"),
    enabled,
    retry: false,
  });
}

function useHouseholdMutation<TVariables, TData>(
  mutationFn: (variables: TVariables) => Promise<TData>
) {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn,
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.household.all });
      // The switcher appears the moment a membership exists, and it reads which dataset is open.
      void queryClient.invalidateQueries({ queryKey: queryKeys.datasets });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.activeDatasetId,
      });
    },
  });
}

export interface CreateHouseholdInput {
  name: string;
  displayName: string;
  /** `copy_mine`, `canadian_starter` or `empty` — the backend parses the spelling. */
  startingBudget: string;
}

export function useCreateHousehold() {
  return useHouseholdMutation((input: CreateHouseholdInput) =>
    invoke<HouseholdStatus>("household_create", {
      name: input.name,
      display_name: input.displayName,
      starting_budget: input.startingBudget,
    })
  );
}

export function useRenameHousehold() {
  return useHouseholdMutation((name: string) =>
    invoke<HouseholdStatus>("household_rename", { name })
  );
}

/**
 * Invites one address, then remembers it locally so the pending row survives a relaunch.
 *
 * Two calls and not one, because the address is the part the service may not keep: `Invite.email`
 * is always `null` on the wire (NFR-5) and no route lists the inviting household's invitations, so
 * the row can only be rendered from what this computer recorded at the moment it asked. The
 * invitation is what matters and it is created FIRST — a failed local record leaves a live
 * invitation the invitee can still accept, while the reverse would show a row for an invitation
 * that was never sent.
 */
export function useInvitePartner() {
  return useHouseholdMutation(async (email: string) => {
    const invite = await invoke<{ invite_id: string; expires_at: string }>(
      "household_invite",
      { email }
    );

    return invoke<SentInvite[]>("household_remember_invite", {
      invite_id: invite.invite_id,
      email,
      expires_at: invite.expires_at,
    });
  });
}

/** Withdraws an invitation, then drops the local row it was rendered from. */
export function useRevokeInvite() {
  return useHouseholdMutation(async (inviteId: string) => {
    await invoke<HouseholdStatus>("household_revoke_invite", {
      invite_id: inviteId,
    });

    return invoke<SentInvite[]>("household_forget_invite", {
      invite_id: inviteId,
    });
  });
}

export function useAcceptInvite() {
  return useHouseholdMutation(
    (input: { inviteId: string; displayName: string }) =>
      invoke<HouseholdStatus>("household_accept", {
        invite_id: input.inviteId,
        display_name: input.displayName,
      })
  );
}

export function useDeclineInvite() {
  return useHouseholdMutation((inviteId: string) =>
    invoke<HouseholdStatus>("household_decline", { invite_id: inviteId })
  );
}

/**
 * FR-1's checklist, in the ORDER the member can act on it and with the two facts named
 * separately.
 *
 * `plan` and `sync` are deliberately not collapsed into one boolean: the page has to say WHICH
 * one is missing, and `Turn on sync` stays disabled while the plan is missing because turning sync
 * on would not make a household possible — which is the only honest reason to disable a control
 * the member could otherwise click.
 */
export interface HouseholdEligibility {
  readonly plan: boolean;
  readonly sync: boolean;
  readonly eligible: boolean;
}

export function eligibilityOf(
  status: HouseholdStatus | null | undefined
): HouseholdEligibility {
  const plan = status?.eligible === true;
  const sync = status?.sync_ready === true;

  return { plan, sync, eligible: plan && sync };
}

/** What Settings › Household branches on, in one hook so the page derives nothing itself. */
export function useHouseholdSettings() {
  // `eligible` and `sync_ready` are readings of the signed-in account, its entitlement and the
  // open dataset's sync state, none of which emits `household:status` (a sign-in, a plan change
  // or turning sync on). A status read before any of them would otherwise be served forever, so
  // the page that reports them re-reads on every visit.
  const statusQuery = useHouseholdStatus({ refetchOnMount: "always" });
  const status = statusQuery.data ?? null;
  const member = isHouseholdMember(status);

  const me = useHouseholdMe({ enabled: true });
  const sent = useSentInvites({ enabled: member });

  return {
    loading: statusQuery.isPending,
    status,
    member,
    eligibility: eligibilityOf(status),
    me: me.data ?? null,
    sentInvites: sent.data ?? [],
  };
}

/**
 * FR-38: leaving. The command does the whole of HD-10 behind it (close sync, copy the household
 * into a private profile, register it, activate it, delete the original), so the only thing the
 * surface owns is the confirmation that preceded it and the refusal that may come back.
 *
 * `useHouseholdMutation` is what makes the departure notice appear: the status it invalidates is
 * the one carrying 37.2's marker, and `datasets` / `activeDatasetId` are what the copy arrives in.
 */
export function useLeaveHousehold() {
  return useHouseholdMutation(() =>
    invoke<HouseholdStatus>("household_leave")
  );
}

/**
 * FR-39: removing the other member. Nothing local is converted — the remaining member keeps the
 * household, and the departed member's copy is made on THEIR computer (37.2's decision).
 */
export function useRemoveMember() {
  return useHouseholdMutation((memberSub: string) =>
    invoke<HouseholdStatus>("household_remove_member", { member_sub: memberSub })
  );
}

/** Forgets 37.2's departure marker, once the member has read the notice. */
export function useDismissDeparture() {
  return useHouseholdMutation(() =>
    invoke<HouseholdStatus>("household_dismiss_departure")
  );
}
