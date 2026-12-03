import { useState } from "react";
import { useTranslation } from "react-i18next";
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

import { useRemoveMember } from "@/hooks/useHouseholdAdmin";

/**
 * Mockup `14-set-member`'s `Remove <Name>…` confirmation (FR-39).
 *
 * Two facts and only two, because they are the two things the remaining member is deciding
 * about: the person being removed keeps a private copy of everything (so this takes nothing from
 * them), and the household itself survives with the remover in it (so this is not a dissolution).
 * Without the first, removing reads as deleting someone's money.
 */
export function RemoveMemberDialog({
  open,
  householdName,
  memberName,
  memberSub,
  onOpenChange,
}: {
  readonly open: boolean;
  readonly householdName: string;
  readonly memberName: string;
  readonly memberSub: string;
  readonly onOpenChange: (open: boolean) => void;
}) {
  const { t } = useTranslation();
  const remove = useRemoveMember();
  const [failure, setFailure] = useState<string | null>(null);

  const pending = remove.isPending;

  return (
    <Dialog
      open={open}
      onOpenChange={(next: boolean) => {
        if (pending) return;
        if (!next) setFailure(null);
        onOpenChange(next);
      }}
    >
      <DialogContent data-testid="household-remove-dialog">
        <DialogHeader>
          <DialogTitle>{t("household.removeTitle", { name: memberName })}</DialogTitle>
          <DialogDescription>
            {t("household.removeSubtitle", { name: memberName })}
          </DialogDescription>
        </DialogHeader>

        <ul className="flex flex-col divide-y divide-line">
          <li className="py-3" data-testid="household-remove-fact-copy">
            <p className="text-label text-ink">{t("household.removeFactCopyTitle")}</p>
            <p className="mt-0.5 text-caption text-ink-dim">
              {t("household.removeFactCopyBody", { name: memberName })}
            </p>
          </li>
          <li className="py-3" data-testid="household-remove-fact-keep">
            <p className="text-label text-ink">{t("household.removeFactKeepTitle")}</p>
            <p className="mt-0.5 text-caption text-ink-dim">
              {t("household.removeFactKeepBody", { household: householdName })}
            </p>
          </li>
        </ul>

        {failure !== null ? (
          <p
            role="status"
            className="text-caption text-caution-ink"
            data-testid="household-remove-error"
          >
            {failure}
          </p>
        ) : null}

        <DialogFooter>
          <Button
            variant="outline"
            disabled={pending}
            onClick={() => onOpenChange(false)}
            data-testid="household-remove-cancel"
          >
            {t("household.cancel")}
          </Button>
          <Button
            variant="destructive"
            disabled={pending}
            onClick={() => {
              setFailure(null);
              remove.mutate(memberSub, {
                onSuccess: () => onOpenChange(false),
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
            data-testid="household-remove-submit"
          >
            {t("household.removeSubmit", { name: memberName })}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
