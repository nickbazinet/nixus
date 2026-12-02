import { useState } from "react";
import { useTranslation } from "react-i18next";
import { House, LogOut, Lock } from "lucide-react";
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
  Label,
} from "@nixus/shared";
import { MEMBER_DISPLAY_NAME_MAX_LENGTH, type Invite } from "@nixus/shared";
import { isHouseholdError, parseAppError } from "@/lib/appError";
import { householdMessageKey } from "@/lib/household";
import { BillingUpgradeAction } from "@/components/billing/BillingUpgradeAction";
import { HouseholdEligibilityChecklist } from "@/components/household/HouseholdEligibilityChecklist";
import {
  useAcceptInvite,
  useDeclineInvite,
  type HouseholdEligibility,
} from "@/hooks/useHouseholdAdmin";

/**
 * Mockup `13-invite-received`'s dialog: the three facts, the name field, and the LIVE eligibility
 * checklist (FR-5, UX-DR17, UX-DR25).
 *
 * The three facts are the whole reason this is a dialog and not a one-click accept. Joining makes
 * a second ledger on this computer, publishes everything the member adds to it, and leaves a
 * private copy behind if they ever leave — and a person who learns any of that afterwards has been
 * surprised by their own money. They are stated in the order the questions get asked: what becomes
 * visible, what does not, and how to get out.
 *
 * The checklist is live and the primary button follows it: an invitee whose plan does not include
 * the capability gets `See plans` INSTEAD of `Join household`, because pressing Join would spend a
 * round trip to be refused `premium_required` and the invitation would look broken rather than the
 * plan looking incomplete. Decline stays available in every state — an invitation nobody wants
 * must always be refusable, whatever the plan says.
 */
export function JoinHouseholdDialog({
  open,
  invite,
  eligibility,
  defaultDisplayName,
  onOpenChange,
  onJoined,
}: {
  readonly open: boolean;
  readonly invite: Invite;
  readonly eligibility: HouseholdEligibility;
  readonly defaultDisplayName: string;
  readonly onOpenChange: (open: boolean) => void;
  readonly onJoined: () => void;
}) {
  const { t } = useTranslation();
  const accept = useAcceptInvite();
  const decline = useDeclineInvite();

  const [displayName, setDisplayName] = useState(defaultDisplayName);
  const [touched, setTouched] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  const name = touched ? displayName : defaultDisplayName;
  const pending = accept.isPending || decline.isPending;
  const canJoin = name.trim().length > 0 && eligibility.eligible && !pending;

  const describe = (error: unknown): string => {
    const parsed = parseAppError(error);
    return isHouseholdError(parsed)
      ? t(householdMessageKey(parsed.code))
      : t("household.errorUnavailable");
  };

  const facts = [
    {
      id: "share",
      icon: House,
      title: t("household.joinFactShareTitle"),
      body: t("household.joinFactShareBody", {
        name: invite.inviter_display_name,
      }),
    },
    {
      id: "private",
      icon: Lock,
      title: t("household.joinFactPrivateTitle"),
      body: t("household.joinFactPrivateBody"),
    },
    {
      id: "leave",
      icon: LogOut,
      title: t("household.joinFactLeaveTitle"),
      body: t("household.joinFactLeaveBody"),
    },
  ];

  return (
    <Dialog
      open={open}
      onOpenChange={(next: boolean) => {
        if (pending) return;
        if (!next) setFailure(null);
        onOpenChange(next);
      }}
    >
      <DialogContent className="sm:max-w-lg" data-testid="household-join-dialog">
        <DialogHeader>
          <DialogTitle>
            {t("household.joinTitle", { household: invite.household_name })}
          </DialogTitle>
          <DialogDescription>
            {t("household.joinSubtitle", {
              inviter: invite.inviter_display_name,
            })}
          </DialogDescription>
        </DialogHeader>

        <ul className="flex flex-col divide-y divide-line">
          {facts.map((fact) => (
            <li
              key={fact.id}
              className="flex items-start gap-3 py-3"
              data-testid={`household-join-fact-${fact.id}`}
            >
              <fact.icon
                aria-hidden="true"
                className="mt-0.5 size-4 shrink-0 text-brand-ink"
              />
              <div className="min-w-0 flex-1">
                <p className="text-label text-ink">{fact.title}</p>
                <p className="mt-0.5 text-caption text-ink-dim">{fact.body}</p>
              </div>
            </li>
          ))}
        </ul>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="household-join-name">
            {t("household.fieldDisplayName")}
          </Label>
          <Input
            id="household-join-name"
            value={name}
            maxLength={MEMBER_DISPLAY_NAME_MAX_LENGTH}
            onChange={(event) => {
              setTouched(true);
              setDisplayName(event.target.value);
            }}
            data-testid="household-join-name-input"
          />
        </div>

        <HouseholdEligibilityChecklist
          eligibility={eligibility}
          showPartnerNote={false}
          compact
          testId="household-join-eligibility"
        />

        {failure !== null ? (
          <p
            role="status"
            className="text-caption text-caution-ink"
            data-testid="household-join-error"
          >
            {failure}
          </p>
        ) : null}

        <DialogFooter>
          <Button
            variant="outline"
            disabled={pending}
            onClick={() => {
              setFailure(null);
              decline.mutate(invite.invite_id, {
                onSuccess: () => onOpenChange(false),
                onError: (error) => setFailure(describe(error)),
              });
            }}
            data-testid="household-join-decline"
          >
            {t("household.decline")}
          </Button>

          {eligibility.plan ? (
            <Button
              disabled={!canJoin}
              onClick={() => {
                if (!canJoin) return;
                setFailure(null);
                accept.mutate(
                  { inviteId: invite.invite_id, displayName: name.trim() },
                  {
                    onSuccess: () => {
                      onOpenChange(false);
                      onJoined();
                    },
                    onError: (error) => setFailure(describe(error)),
                  }
                );
              }}
              data-testid="household-join-submit"
            >
              {t("household.joinSubmit")}
            </Button>
          ) : (
            <BillingUpgradeAction
              labelKey="household.seePlans"
              testId="household-join-see-plans"
            />
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
