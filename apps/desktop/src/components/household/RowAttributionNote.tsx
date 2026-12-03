import { useTranslation } from "react-i18next";
import { relativeChangeAge } from "@/lib/householdAttribution";
import {
  useRowAuthor,
  type AttributedTable,
} from "@/hooks/useRowAttribution";

interface RowAttributionNoteProps {
  table: AttributedTable;
  rowId: number;
  /**
   * Rendered inline inside a metadata line that already has content, so the separator belongs to
   * the cue rather than to the line: a row with no attribution must not leave a dangling " · ".
   */
  separator?: boolean;
  /**
   * Its own caption line rather than an inline fragment, for rows whose metadata line has no room
   * (an asset showing a stock holding, a transaction in a table cell).
   *
   * The element is owned by this component rather than wrapped by the caller for one reason: an
   * unattributed row must add NO element at all, and a caller's wrapper would leave an empty block
   * behind — a line box of dead height on every row of every personal ledger.
   */
  block?: boolean;
  testId?: string;
}

/**
 * FR-14 / UX-DR8: "Updated 2 hours ago by Émilie" — or "by you" — wherever a row's metadata reads.
 *
 * Renders NOTHING outside household view, and nothing for a row whose last change cannot be
 * attributed (a pre-sync row, a computer the roster does not name yet, a roster that has not
 * arrived). That is deliberate and it is the whole privacy and honesty argument of the cue: the
 * fallback is the metadata the row already had, never a guess at a person.
 *
 * One component for all five surfaces (Accounts, Assets, Transactions, Income, Recurring) so the
 * copy, the time granularity and the "is this me" rule cannot differ between them.
 */
export function RowAttributionNote({
  table,
  rowId,
  separator = true,
  block = false,
  testId = "row-attribution",
}: RowAttributionNoteProps) {
  const { t, i18n } = useTranslation();
  const author = useRowAuthor(table, rowId);

  if (!author) return null;

  const age = relativeChangeAge(author.changedAt, i18n.language);
  if (age === null) return null;

  const text = author.isMe
    ? t("household.updatedByYou", { age })
    : t("household.updatedByMember", { age, name: author.name });

  if (block) {
    return (
      <p className="text-caption font-normal text-ink-dim" data-testid={testId}>
        {text}
      </p>
    );
  }

  return (
    <span data-testid={testId}>
      {separator ? " · " : null}
      {text}
    </span>
  );
}
