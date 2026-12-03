import { useTranslation } from "react-i18next";
import { Check, Eye, X } from "lucide-react";
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle,
} from "@nixus/shared";
import {
  useCanShareWithHousehold,
  useSharedItemCount,
} from "@/hooks/useShareWithHousehold";

/**
 * "What <Name> can see" on Settings › Household (UX-DR19, mockup `14-set-member`).
 *
 * The companion of `WhatYouShareCard`: that one lists the items, this one states the BOUNDARY, and
 * the pair is the whole informed-consent claim of FR-17. Three lines, two of them affirmative and
 * one a refusal, because the question a member asks here has two halves — what does the household
 * show them, and what of mine stays mine — and a card that only answered the first would read as
 * reassurance without content.
 *
 * The ✗ line is a single sentence rather than one row per excluded thing: it is a CLOSED claim
 * (nothing of the personal ledger beyond the shared items' five fields crosses, HD-8), and a list
 * of examples would invite the reading that anything unlisted does cross.
 *
 * Rendered only where the member's own ledger is open (`useCanShareWithHousehold`), exactly like
 * the list beside it: in household view the flags on screen are not the member's own.
 */
export function WhatMemberCanSeeCard({
  householdName,
  memberName,
}: {
  readonly householdName: string;
  /** The other member, or `null` when the roster cannot name them (alone, or not yet loaded). */
  readonly memberName: string | null;
}) {
  const { t } = useTranslation();
  const canShare = useCanShareWithHousehold();
  const sharedItemCount = useSharedItemCount();

  if (!canShare) return null;

  const sharesSomething = sharedItemCount !== null && sharedItemCount > 0;

  const rows: { key: string; allowed: boolean; text: string }[] = [
    {
      key: "household",
      allowed: true,
      text: t("household.canSeeEverything", { household: householdName }),
    },
    {
      key: "shared",
      // A member who shares nothing has nothing of their own on the other side, so the row turns
      // into a refusal: a ✓ beside "you share no personal items" would claim the opposite of
      // what it says. 0 also has no plural sentence that reads well ("the 0 items you share").
      allowed: sharesSomething,
      text: sharesSomething
        ? t("household.canSeeShared", { count: sharedItemCount })
        : t("household.canSeeSharedNone"),
    },
    {
      key: "never",
      allowed: false,
      text: t("household.canSeeNever"),
    },
  ];

  return (
    <Card data-testid="what-member-can-see-card">
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Eye aria-hidden="true" className="size-4 text-brand-ink" />
          {memberName
            ? t("household.canSeeTitle", { name: memberName })
            : t("household.canSeeTitleGeneric")}
        </CardTitle>
      </CardHeader>
      <CardContent>
        <ul>
          {rows.map((row) => (
            <li
              key={row.key}
              className="flex items-start gap-3 border-b border-line py-3 last:border-b-0"
              data-testid="what-member-can-see-row"
              data-allowed={row.allowed ? "true" : "false"}
            >
              {/* The glyph is reinforcement, never the only carrier: `role="img"` with a spoken
                * name is what keeps "can" and "cannot" legible to a screen reader, where a bare
                * decorative tick would leave the two kinds of row identical. */}
              {row.allowed ? (
                <Check
                  className="mt-0.5 size-4 shrink-0 text-good-ink"
                  role="img"
                  aria-label={t("household.canSeeYes")}
                />
              ) : (
                <X
                  className="mt-0.5 size-4 shrink-0 text-over-ink"
                  role="img"
                  aria-label={t("household.canSeeNo")}
                />
              )}
              <span className="min-w-0 text-body text-ink">{row.text}</span>
            </li>
          ))}
        </ul>
      </CardContent>
    </Card>
  );
}
