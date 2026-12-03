import { useQuery } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { queryKeys } from "@/lib/constants";
import { useInHouseholdView, isHouseholdMember, useHouseholdStatus } from "@/hooks/useHousehold";
import { useHouseholdMe } from "@/hooks/useHouseholdAdmin";

/**
 * The money tables a row cue is drawn for (FR-11's surfaces), spelled the way the DATABASE spells
 * them: the command joins on `table_name`, and a second naming convention between here and
 * `commands::household_ledger::ATTRIBUTED_TABLES` would be a place for the two to disagree.
 */
export const ATTRIBUTED_TABLES = {
  accounts: "accounts",
  assets: "passive_assets",
  expenses: "expenses",
  incomeEntries: "income_entries",
  incomeSources: "income_sources",
  recurringExpenses: "recurring_expense_templates",
  recurringIncome: "recurring_income_templates",
  recurringTransfers: "recurring_transfer_templates",
  /** Story 40.2: a shared savings project's "Last added <Name> · $X · <date>" row (FR-11). */
  projectContributions: "project_contributions",
} as const;

export type AttributedTable =
  (typeof ATTRIBUTED_TABLES)[keyof typeof ATTRIBUTED_TABLES];

/** `db::sync_roster::RowAttribution`, snake_case off the wire. */
export interface RowAttribution {
  row_id: number;
  /** `null` when the roster names no member for the install that wrote the latest field. */
  member_sub: string | null;
  changed_at: string;
}

/** What one row's cue says, already resolved to a person. */
export interface RowAuthor {
  /** The member's display name, or `null` when it is this member themselves. */
  name: string | null;
  isMe: boolean;
  changedAt: string;
}

/**
 * FR-14: who last changed each row of one money table, as a lookup by local row id.
 *
 * ONE query per table and not per row. The command answers the whole table in a single read of the
 * dataset's own sync bookkeeping, so a list of thirty accounts costs one IPC call; a per-row hook
 * would cost thirty, and every one of them would re-resolve the same roster.
 *
 * Only in household view. In a personal dataset the answer is empty by construction (nothing
 * records a roster attribution in account scope), so this is not a correctness guard — it is the
 * difference between one wasted IPC call per money surface and none.
 *
 * A rejection degrades to "no attribution": the cue is an addition to a row that already renders
 * its own metadata, and a surface must not lose its accounts because a display hint failed.
 */
export function useRowAuthors(
  table: AttributedTable
): Map<number, RowAuthor> {
  const { inHousehold } = useInHouseholdView();
  const status = useHouseholdStatus().data ?? null;
  const member = isHouseholdMember(status);

  const attribution = useQuery({
    queryKey: queryKeys.household.rowAttribution(table),
    queryFn: () =>
      invoke<RowAttribution[]>("household_row_attribution", { table }),
    enabled: inHousehold,
    retry: false,
  });

  // The roster is the only source of a member's NAME, and it costs a round trip — so it is asked
  // for only once the attribution has actually named a subject this surface has to render.
  const me = useHouseholdMe({
    enabled: inHousehold && member && (attribution.data?.length ?? 0) > 0,
  });
  const membership = me.data?.membership ?? null;

  const authors = new Map<number, RowAuthor>();
  if (!inHousehold || !attribution.data) return authors;

  for (const row of attribution.data) {
    if (!row.member_sub) continue;

    const isMe = membership !== null && row.member_sub === membership.member_sub;
    const named = membership?.members.find(
      (candidate) => candidate.member_sub === row.member_sub
    );
    // A subject the roster cannot name yet is skipped rather than shown as an opaque id: the row
    // keeps the metadata it already had, which is the existing "no attribution" rendering.
    if (!isMe && !named?.display_name) continue;

    authors.set(row.row_id, {
      name: isMe ? null : (named?.display_name ?? null),
      isMe,
      changedAt: row.changed_at,
    });
  }

  return authors;
}

/**
 * One row's cue, or `null` when nothing is known about who last changed it.
 *
 * The row-level API, so a list needs no prop threading: every row asks, and the underlying table
 * query is shared through react-query's cache, so the whole list still costs one IPC call.
 */
export function useRowAuthor(
  table: AttributedTable,
  rowId: number
): RowAuthor | null {
  return useRowAuthors(table).get(rowId) ?? null;
}
