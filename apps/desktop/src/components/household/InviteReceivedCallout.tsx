import { useState } from "react";
import { useTranslation } from "react-i18next";
import { House } from "lucide-react";
import { Button, Card, CardContent } from "@nixus/shared";
import { isHouseholdError, parseAppError } from "@/lib/appError";
import { householdMessageKey } from "@/lib/household";
import { useHouseholdStatus } from "@/hooks/useHousehold";
import {
  eligibilityOf,
  useDeclineInvite,
  useHouseholdMe,
} from "@/hooks/useHouseholdAdmin";
import { useActiveProfile } from "@/hooks/useDatasets";
import { useUserProfile } from "@/hooks/useProfile";
import { deriveProfileSource } from "@/lib/profileSource";
import { JoinHouseholdDialog } from "@/components/household/JoinHouseholdDialog";

/**
 * Mockup `13-invite-received`: the glass callout on Today that tells an invitee an invitation is
 * waiting for them (FR-5, UX-DR17).
 *
 * On Today and not in Settings, because an invitation is time-limited (seven days) and nothing
 * sends an email: a person who never opens Settings would simply never learn. The glass tone is
 * the surface's one speaking voice, which is where this belongs — it is the single thing worth
 * doing next for whoever sees it.
 *
 * It renders NOTHING in every other case, and the read it depends on is gated the same way the
 * service gates it: `GET /me` resolves `pending_invites` only for a person with no membership
 * (36.4), so a member costs no round trip here at all.
 *
 * Decline from the callout is immediate and deliberate: the member has read who invited them and
 * to what, and making them open a dialog to say no would be a modal in the way of a refusal.
 */
export function InviteReceivedCallout() {
  const { t } = useTranslation();
  const status = useHouseholdStatus().data ?? null;
  const notAMember = status !== null && status.household_id === null;

  const me = useHouseholdMe({ enabled: notAMember });
  const decline = useDeclineInvite();

  const activeProfile = useActiveProfile();
  const source = deriveProfileSource(activeProfile.data);

  const [reviewing, setReviewing] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  // `?.` on both: a mock or an older build can answer `null`, and an always-mounted Today card
  // must degrade to "no invitation" rather than take the surface down with it.
  const invite = me.data?.pending_invites?.[0] ?? null;

  // Gated on the INVITATION, not on membership: the name only prefills the join dialog, and this
  // card is mounted on every Today, so asking before there is an invitation would make the
  // account menu's own surface read a profile document it never shows (D11).
  const profile = useUserProfile(invite !== null ? source.source_key : null);

  if (!notAMember || invite === null) return null;

  return (
    <>
      <Card tone="glass" data-testid="household-invite-callout">
        <CardContent className="flex flex-col gap-3 sm:flex-row sm:items-center">
          <span
            aria-hidden="true"
            className="flex size-10 shrink-0 items-center justify-center rounded-full bg-card text-brand-ink"
          >
            <House className="size-5" />
          </span>
          <div className="min-w-0 flex-1" role="status">
            <p className="text-label text-ink">
              {t("household.inviteReceivedTitle", {
                name: invite.inviter_display_name,
                household: invite.household_name,
              })}
            </p>
            <p className="mt-0.5 text-caption text-ink-dim">
              {t("household.inviteReceivedBody")}
            </p>
            {failure !== null ? (
              <p
                className="mt-1 text-caption text-caution-ink"
                data-testid="household-invite-callout-error"
              >
                {failure}
              </p>
            ) : null}
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <Button
              onClick={() => setReviewing(true)}
              data-testid="household-review-invite"
            >
              {t("household.reviewInvite")}
            </Button>
            <Button
              variant="outline"
              disabled={decline.isPending}
              onClick={() => {
                setFailure(null);
                decline.mutate(invite.invite_id, {
                  onError: (error) => {
                    const parsed = parseAppError(error);
                    setFailure(
                      isHouseholdError(parsed)
                        ? t(householdMessageKey(parsed.code))
                        : t("household.errorUnavailable")
                    );
                  },
                });
              }}
              data-testid="household-decline-invite"
            >
              {t("household.decline")}
            </Button>
          </div>
        </CardContent>
      </Card>

      {reviewing ? (
        <JoinHouseholdDialog
          open={reviewing}
          invite={invite}
          eligibility={eligibilityOf(status)}
          defaultDisplayName={profile.data?.first_name ?? ""}
          onOpenChange={setReviewing}
          onJoined={() => setReviewing(false)}
        />
      ) : null}
    </>
  );
}
