import { useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { queryKeys } from "@/lib/constants";
import { useHouseholdStatus, useInHouseholdView } from "@/hooks/useHousehold";
import { useHouseholdMe } from "@/hooks/useHouseholdAdmin";
import {
  memberSpendFilterKey,
  parseMemberSpendFilter,
  type MemberSpendFilter,
} from "@/components/budget/memberSpend";

/** One household expense a member added from their own card, as the command answers it. */
export interface MemberAddedExpense {
  expense_id: number;
  member_sub: string;
}

interface MemberAddedSpending {
  member_sub: string | null;
  items: MemberAddedExpense[];
}

/**
 * Who added each member-paid expense of the open household ledger, ready for a row cue (FR-24).
 *
 * `addedBy` holds ONLY the member-added rows: a joint expense is absent, which is the same fact
 * `expenses.from_member_sub IS NULL` states in the database, so a surface asks one question per
 * row instead of joining two lists. `isMine` compares MEMBER SUBS and never installs — 36.11's
 * rule: a member's second computer is still them.
 *
 * `displayName` comes from the roster and may answer `null` (it is a network read that may not
 * have arrived, and a member removed since is no longer in it); the chip then says "From a member"
 * rather than naming the wrong person.
 */
export interface MemberAddedSpendingView {
  addedBy: Map<number, string>;
  mySub: string | null;
  isMine: (memberSub: string) => boolean;
  displayName: (memberSub: string) => string | null;
}

export function useMemberAddedSpending(): MemberAddedSpendingView {
  const { inHousehold } = useInHouseholdView();

  const query = useQuery({
    queryKey: queryKeys.household.memberAddedExpenses,
    queryFn: () =>
      invoke<MemberAddedSpending>("household_member_added_expenses"),
    enabled: inHousehold,
    retry: false,
  });

  // The roster is only worth a round trip once there is a member-added row to name.
  const hasRows = (query.data?.items.length ?? 0) > 0;
  const me = useHouseholdMe({ enabled: inHousehold && hasRows });

  const items = query.data?.items ?? [];
  const mySub = query.data?.member_sub ?? null;
  const members = me.data?.membership?.members ?? [];

  return useMemo(() => {
    const addedBy = new Map<number, string>();
    for (const item of items) addedBy.set(item.expense_id, item.member_sub);
    const names = new Map<string, string>();
    for (const member of members) {
      if (member.display_name.trim() !== "") {
        names.set(member.member_sub, member.display_name);
      }
    }

    return {
      addedBy,
      mySub,
      isMine: (memberSub: string) => mySub != null && memberSub === mySub,
      displayName: (memberSub: string) => names.get(memberSub) ?? null,
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [items, members, mySub]);
}

/**
 * The selected segment, remembered FOR THE SESSION and per household (UX-DR12).
 *
 * `sessionStorage` and not `localStorage` on purpose: "Added by members" is a lens for one
 * month-end review, not a preference — a member who closes the app should come back to the whole
 * picture — while a member who walks from Budget to Transactions and back in the same sitting
 * should find the lens they chose. Keyed per household so two households never share the choice,
 * and any storage failure degrades to `everyone` rather than to an error.
 */
export function useMemberSpendFilter(): [
  MemberSpendFilter,
  (filter: MemberSpendFilter) => void,
] {
  const householdId = useHouseholdStatus().data?.household_id ?? null;
  const key = memberSpendFilterKey(householdId);
  const [filter, setFilter] = useState<MemberSpendFilter>("everyone");

  // Read on mount and whenever the household changes, not in the initialiser: the status is a
  // query, so the first render of the budget happens before the household id is known.
  useEffect(() => {
    try {
      setFilter(parseMemberSpendFilter(sessionStorage.getItem(key)));
    } catch {
      setFilter("everyone");
    }
  }, [key]);

  const choose = (next: MemberSpendFilter) => {
    setFilter(next);
    try {
      sessionStorage.setItem(key, next);
    } catch {
      // sessionStorage unavailable: the choice still holds for this screen.
    }
  };

  return [filter, choose];
}
