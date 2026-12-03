import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Copy, EyeOff, RotateCcw, User } from "lucide-react";
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@nixus/shared";
import { isHouseholdError, parseAppError } from "@/lib/appError";
import { householdMessageKey } from "@/lib/household";
import { householdCopyLabel, localIsoDate } from "@/lib/householdFormat";
import { useLeaveHousehold } from "@/hooks/useHouseholdAdmin";

/**
 * Mockup `19-leave`: the four facts of leaving, then `Cancel` and a destructive `Leave household`
 * (FR-38, UX-DR19).
 *
 * The four facts are the whole dialog, in the order the questions get asked: what happens to the
 * data (a private copy, named exactly as the conversion will name it), what the partner loses
 * sight of, what is NOT touched, and how to come back. Leaving is irreversible for the live
 * household, so every one of them has to be readable before the button is pressed.
 *
 * NO typed confirmation (UX-DR19): nothing is destroyed — the member keeps a complete copy and
 * the partner keeps the household — so asking them to type the name would claim a severity this
 * action does not have, and the real protection is that the consequences are stated.
 *
 * The copy's name is COMPUTED here from `lifecycle::copy_label`'s rule rather than fetched: it is
 * a pure function of the household name and today's date, and a dialog that promised a different
 * name from the one that appears in the picker would be worse than one that promised none.
 */
export function LeaveHouseholdDialog({
  open,
  householdName,
  partnerName,
  sharedItemNames,
  onOpenChange,
}: {
  readonly open: boolean;
  readonly householdName: string;
  /** The other member's display name, or `null` while the roster has not arrived. */
  readonly partnerName: string | null;
  /**
   * The member's own currently shared personal items (38.1's flags). Empty while this build
   * cannot enumerate them — the fact is still stated, because the partner loses sight of them
   * either way and that is what the member has to know.
   */
  readonly sharedItemNames: readonly string[];
  readonly onOpenChange: (open: boolean) => void;
}) {
  const { t } = useTranslation();
  const leave = useLeaveHousehold();
  const [failure, setFailure] = useState<string | null>(null);

  const pending = leave.isPending;
  const copyLabel = householdCopyLabel(householdName, localIsoDate());
  const partner = partnerName ?? t("household.leavePartnerFallback");

  const facts = [
    {
      id: "copy",
      icon: Copy,
      title: t("household.leaveFactCopyTitle"),
      body: t("household.leaveFactCopyBody", { copy: copyLabel, name: partner }),
    },
    {
      id: "shared",
      icon: EyeOff,
      title: t("household.leaveFactSharedTitle"),
      body:
        sharedItemNames.length > 0
          ? t("household.leaveFactSharedBody", {
              name: partner,
              items: sharedItemNames.join(", "),
            })
          : t("household.leaveFactSharedBodyUnnamed", { name: partner }),
    },
    {
      id: "personal",
      icon: User,
      title: t("household.leaveFactPersonalTitle"),
      body: t("household.leaveFactPersonalBody"),
    },
    {
      id: "return",
      icon: RotateCcw,
      title: t("household.leaveFactReturnTitle"),
      body: t("household.leaveFactReturnBody", { name: partner }),
    },
  ];

  return (
    <Dialog
      open={open}
      onOpenChange={(next: boolean) => {
        // The conversion closes sync and copies a whole ledger; dismissing the dialog in the
        // middle would leave the member watching a surface that is about to be replaced.
        if (pending) return;
        if (!next) setFailure(null);
        onOpenChange(next);
      }}
    >
      <DialogContent className="sm:max-w-lg" data-testid="household-leave-dialog">
        <DialogHeader>
          <DialogTitle>{t("household.leaveTitle", { household: householdName })}</DialogTitle>
          <DialogDescription>
            {t("household.leaveSubtitle", { name: partner })}
          </DialogDescription>
        </DialogHeader>

        <ul className="flex flex-col divide-y divide-line">
          {facts.map((fact) => (
            <li
              key={fact.id}
              className="flex items-start gap-3 py-3"
              data-testid={`household-leave-fact-${fact.id}`}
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

        {failure !== null ? (
          <p
            role="status"
            className="text-caption text-caution-ink"
            data-testid="household-leave-error"
          >
            {failure}
          </p>
        ) : null}

        <DialogFooter>
          <Button
            variant="outline"
            disabled={pending}
            onClick={() => onOpenChange(false)}
            data-testid="household-leave-cancel"
          >
            {t("household.cancel")}
          </Button>
          {/* `destructive` IS the `--over` family the mockup draws this button in; the token set
            * is the shared Button's, never restated here. */}
          <Button
            variant="destructive"
            disabled={pending}
            onClick={() => {
              setFailure(null);
              leave.mutate(undefined, {
                // Left open on a refusal, with the reason beside the button that was pressed: a
                // toast would be dismissed while the dialog went on looking untouched.
                onError: (error) => {
                  const parsed = parseAppError(error);
                  setFailure(
                    isHouseholdError(parsed)
                      ? t(householdMessageKey(parsed.code))
                      : t("household.errorUnavailable")
                  );
                },
                onSuccess: () => onOpenChange(false),
              });
            }}
            data-testid="household-leave-submit"
          >
            {pending ? t("household.leaving") : t("household.leaveSubmit")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
