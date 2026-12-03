import { useTranslation } from "react-i18next";
import { Copy } from "lucide-react";
import { Button, Card, CardContent, formatMoney } from "@nixus/shared";
import {
  DUPLICATE_VERDICTS,
  useDuplicateState,
  useResolveDuplicate,
  type DuplicatePrompt,
} from "@/hooks/useHouseholdDuplicates";
import { useHouseholdPartnerName } from "@/hooks/useShareWithHousehold";

/**
 * Mockup `16-duplicate`: the glass callout on household Accounts asking whether an account the
 * partner just moved in is the one this member also tracks personally (FR-33, UX-DR22).
 *
 * It renders NOTHING unless there is a match, which is the common case — the comparison is made
 * in Rust against the candidate list the swap cached from the personal ledger, because one dataset
 * is open at a time and this surface cannot read the personal accounts itself.
 *
 * All three answers are offered on the callout itself and none opens a dialog: the member is
 * looking at both accounts' facts already, and a modal between them and "they're different" would
 * be a modal in the way of a refusal. Nothing is removed here — "Yes" is written down and carried
 * out the next time the member's own ledger is open, as an ordinary captured delete, which is what
 * the 30-day footnote is about.
 */
export function DuplicateAccountCallout() {
  const { t, i18n } = useTranslation();
  const { prompts, blocked } = useDuplicateState();
  const resolve = useResolveDuplicate();
  const partnerName = useHouseholdPartnerName();

  if (prompts.length === 0 && blocked.length === 0) return null;

  const answer = (prompt: DuplicatePrompt, verdict: keyof typeof DUPLICATE_VERDICTS) =>
    resolve.mutate({ prompt, verdict: DUPLICATE_VERDICTS[verdict] });

  return (
    <div className="mb-section-gap flex flex-col gap-grid-gap">
      {prompts.map((prompt) => (
        <Card
          key={`${prompt.household_identity}:${prompt.personal_identity}`}
          tone="glass"
          data-testid="household-duplicate-callout"
        >
          <CardContent className="flex flex-col gap-3 sm:flex-row">
            <span
              aria-hidden="true"
              className="flex size-10 shrink-0 items-center justify-center rounded-full bg-card text-brand-ink"
            >
              <Copy className="size-5" />
            </span>
            <div className="min-w-0 flex-1" role="status">
              <p className="text-label text-ink">{t("household.duplicateTitle")}</p>
              <p className="mt-0.5 text-caption text-ink-dim">
                {t("household.duplicateBody", {
                  // A roster that has not arrived names nobody rather than the wrong person: the
                  // generic form says "a member", which is still true (HD-6 is display-only).
                  name: partnerName ?? t("household.fromAMember"),
                  householdAccount: prompt.household_name,
                  institution: prompt.institution,
                  type: prompt.account_type,
                  personalAccount: prompt.personal_name,
                  personalInstitution: prompt.personal_institution,
                  balance: formatMoney({
                    cents: prompt.personal_balance_cents,
                    currency: prompt.personal_currency,
                    locale: i18n.language,
                  }),
                })}
              </p>
              <div className="mt-3 flex flex-wrap items-center gap-2">
                <Button
                  size="sm"
                  disabled={resolve.isPending}
                  onClick={() => answer(prompt, "yes")}
                  data-testid="household-duplicate-yes"
                >
                  {t("household.duplicateYes")}
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={resolve.isPending}
                  onClick={() => answer(prompt, "no")}
                  data-testid="household-duplicate-no"
                >
                  {t("household.duplicateNo")}
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={resolve.isPending}
                  onClick={() => answer(prompt, "later")}
                  data-testid="household-duplicate-later"
                >
                  {t("household.duplicateLater")}
                </Button>
              </div>
              <p className="mt-2 text-caption text-ink-dim">
                {t("household.duplicateUndoNote")}
              </p>
            </div>
          </CardContent>
        </Card>
      ))}

      {/* A `Yes` whose delete 31-5's project-funding guard refused. The decision is still pending,
        * so clearing those contributions is all the member has to do — but they would never learn
        * why the account is still there if the reason were only in a log (AD-16's direction). */}
      {blocked.map((block) => (
        <Card
          key={`blocked:${block.personal_name}`}
          data-testid="household-duplicate-blocked"
        >
          <CardContent>
            <p className="text-label text-caution-ink">
              {t("household.duplicateBlockedTitle", { name: block.personal_name })}
            </p>
            <p className="mt-0.5 text-caption text-ink-dim">{block.reason}</p>
          </CardContent>
        </Card>
      ))}
    </div>
  );
}
