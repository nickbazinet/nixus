import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { format, parseISO } from "date-fns";
import { useAccounts } from "@/hooks/useAccounts";
import { useProjectContributions } from "@/hooks/useProjects";
import { useFormatCurrency } from "@/hooks/useFormatCurrency";
import { useRowAuthor, ATTRIBUTED_TABLES } from "@/hooks/useRowAttribution";
import type { ProjectContribution } from "@/lib/types";

interface HouseholdProjectRowsProps {
  projectId: number;
}

/** The newest contribution: the date the member chose, with the row id breaking a same-day tie. */
function latestOf(
  contributions: ProjectContribution[],
): ProjectContribution | null {
  return contributions.reduce<ProjectContribution | null>((latest, row) => {
    if (latest === null) return row;
    if (row.date > latest.date) return row;
    if (row.date === latest.date && row.id > latest.id) return row;
    return latest;
  }, null);
}

/**
 * FR-11 / UX-DR11: the two rows a SHARED savings project adds to its card (mockup `05-hh-projects`)
 * — "Set aside in <joint account>" and "Last added <Name> · $X · <date>".
 *
 * Mounted by `ProjectRow` only in household view, which is what keeps a personal ledger paying for
 * none of it: the contributions read, the accounts read and the attribution query all live in here,
 * so an unmounted component starts no query at all.
 *
 * Both rows are drawn from `project_contributions` and never from the project: a goal's own fields
 * say what is being saved for, and only a contribution knows which joint account holds the money
 * and which member put it there. A project nobody has funded yet renders NOTHING rather than a row
 * with an em dash — "set aside in" has no answer before the first contribution.
 */
export function HouseholdProjectRows({ projectId }: HouseholdProjectRowsProps) {
  const { t } = useTranslation();
  const formatCurrency = useFormatCurrency();
  const { data: contributions = [] } = useProjectContributions(projectId);
  const { data: accounts = [] } = useAccounts();

  const latest = useMemo(() => latestOf(contributions), [contributions]);
  // 36.11's seam: who last changed the row, resolved to a person (never to a computer) and `null`
  // whenever the roster cannot honestly name one.
  const author = useRowAuthor(
    ATTRIBUTED_TABLES.projectContributions,
    latest?.id ?? -1,
  );

  const accountNames = useMemo(() => {
    const ids = new Set(contributions.map((row) => row.account_id));
    return accounts
      .filter((account) => ids.has(account.id))
      .map((account) => account.name);
  }, [accounts, contributions]);

  if (latest === null) return null;

  // One joint account is the normal case and the mockup's; a goal funded from several is named by
  // its count rather than by a list a card has no room for.
  const setAsideIn =
    accountNames.length === 0
      ? null
      : accountNames.length === 1
        ? accountNames[0]
        : t("projects.setAsideInAccounts", { count: accountNames.length });

  // The name is omitted, not guessed, when the change cannot be attributed: the row still says how
  // much was added and when, which is what it said before this story.
  const who =
    author === null
      ? null
      : author.isMe
        ? t("projects.lastAddedYou")
        : author.name;
  const lastAdded = [
    who,
    formatCurrency(latest.amount_cents),
    format(parseISO(latest.date), "MMM d"),
  ]
    .filter((part): part is string => part !== null && part !== "")
    .join(" · ");

  return (
    <>
      {setAsideIn !== null && (
        <div
          className="flex items-center justify-between gap-3 border-t border-line py-3"
          data-testid="project-set-aside-in"
        >
          <dt className="text-caption text-ink-dim">
            {t("projects.setAsideIn")}
          </dt>
          <dd className="text-label font-bold text-ink">{setAsideIn}</dd>
        </div>
      )}
      <div
        className="flex items-center justify-between gap-3 border-t border-line py-3"
        data-testid="project-last-added"
      >
        <dt className="text-caption text-ink-dim">{t("projects.lastAdded")}</dt>
        <dd className="money text-label font-bold text-ink">{lastAdded}</dd>
      </div>
    </>
  );
}
