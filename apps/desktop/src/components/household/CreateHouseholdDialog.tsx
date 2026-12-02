import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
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
  focusRing,
} from "@nixus/shared";
import { HOUSEHOLD_NAME_MAX_LENGTH, MEMBER_DISPLAY_NAME_MAX_LENGTH } from "@nixus/shared";
import { isHouseholdError, parseAppError } from "@/lib/appError";
import { householdMessageKey } from "@/lib/household";
import { useCreateHousehold } from "@/hooks/useHouseholdAdmin";
import { cn } from "@/lib/utils";

/** The three starting points `commands::household::StartingBudget` parses, in the mockup's order. */
const CHOICES = ["copy_mine", "canadian_starter", "empty"] as const;
type StartingBudgetChoice = (typeof CHOICES)[number];

const CHOICE_KEYS: Record<StartingBudgetChoice, { title: string; body: string }> = {
  copy_mine: {
    title: "household.budgetCopyTitle",
    body: "household.budgetCopyBody",
  },
  canadian_starter: {
    title: "household.budgetStarterTitle",
    body: "household.budgetStarterBody",
  },
  empty: {
    title: "household.budgetEmptyTitle",
    body: "household.budgetEmptyBody",
  },
};

/**
 * Mockup `11-set-create`: name, display name and the starting budget, with the reassurance footer.
 *
 * A `Dialog` rather than this system's usual `SlideOver` for a create flow, deliberately: forming
 * a household is a one-shot commitment with three fields and a consequence worth reading, not an
 * editing surface the member returns to, and the mockup — the binding visual contract — puts it in
 * the middle of the screen. Focus is trapped and returned to the opener by `DialogContent`.
 *
 * `copy_mine` is the DEFAULT, which is FR-3's own default and the one choice that carries the
 * member's targets across (`db::household_seed::copy_budget_structure`): a shared budget that
 * starts from what one of them already runs is the one they can use the same evening.
 *
 * The failure stays INLINE and the dialog stays open: a refused create (no plan, sync off, a name
 * the service would not take) is something the member can act on right here, and a toast would be
 * dismissed while the dialog went on looking untouched.
 */
export function CreateHouseholdDialog({
  open,
  defaultDisplayName,
  onOpenChange,
  onCreated,
}: {
  readonly open: boolean;
  /** Prefilled from the cloud profile's first name; empty when there is none to read. */
  readonly defaultDisplayName: string;
  readonly onOpenChange: (open: boolean) => void;
  readonly onCreated: () => void;
}) {
  const { t } = useTranslation();
  const create = useCreateHousehold();
  const groupLabelId = useId();

  const [name, setName] = useState("");
  const [displayName, setDisplayName] = useState(defaultDisplayName);
  const [choice, setChoice] = useState<StartingBudgetChoice>("copy_mine");
  const [failure, setFailure] = useState<string | null>(null);

  // The prefill arrives after the profile read resolves, and re-keying the dialog on it would
  // discard whatever the member had already typed — so it is adopted only while untouched.
  const [touchedDisplayName, setTouchedDisplayName] = useState(false);
  const effectiveDisplayName = touchedDisplayName ? displayName : defaultDisplayName;

  const pending = create.isPending;
  const canSubmit =
    name.trim().length > 0 && effectiveDisplayName.trim().length > 0 && !pending;

  const submit = () => {
    if (!canSubmit) return;
    setFailure(null);
    create.mutate(
      {
        name: name.trim(),
        displayName: effectiveDisplayName.trim(),
        startingBudget: choice,
      },
      {
        onSuccess: () => {
          onOpenChange(false);
          onCreated();
        },
        onError: (error) => {
          const parsed = parseAppError(error);
          setFailure(
            isHouseholdError(parsed)
              ? t(householdMessageKey(parsed.code))
              : t("household.errorUnavailable")
          );
        },
      }
    );
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next: boolean) => {
        if (pending) return;
        if (!next) setFailure(null);
        onOpenChange(next);
      }}
    >
      <DialogContent
        className="sm:max-w-lg"
        data-testid="household-create-dialog"
      >
        <DialogHeader>
          <DialogTitle>{t("household.createTitle")}</DialogTitle>
          <DialogDescription>{t("household.createSubtitle")}</DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-4">
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="household-name">{t("household.fieldName")}</Label>
            <Input
              id="household-name"
              value={name}
              maxLength={HOUSEHOLD_NAME_MAX_LENGTH}
              placeholder={t("household.fieldNamePlaceholder")}
              onChange={(event) => setName(event.target.value)}
              data-testid="household-name-input"
            />
          </div>

          <div className="flex flex-col gap-1.5">
            <Label htmlFor="household-display-name">
              {t("household.fieldDisplayName")}
            </Label>
            <Input
              id="household-display-name"
              value={effectiveDisplayName}
              maxLength={MEMBER_DISPLAY_NAME_MAX_LENGTH}
              onChange={(event) => {
                setTouchedDisplayName(true);
                setDisplayName(event.target.value);
              }}
              data-testid="household-display-name-input"
            />
            <p className="text-caption text-ink-dim">
              {t("household.displayNameHint")}
            </p>
          </div>

          <div className="flex flex-col gap-2">
            <span id={groupLabelId} className="text-label text-ink">
              {t("household.startingBudget")}
            </span>
            <div
              role="radiogroup"
              aria-labelledby={groupLabelId}
              className="flex flex-col gap-2"
              data-testid="household-starting-budget"
            >
              {CHOICES.map((option) => {
                const checked = option === choice;
                return (
                  <button
                    key={option}
                    type="button"
                    role="radio"
                    aria-checked={checked}
                    onClick={() => setChoice(option)}
                    className={cn(
                      "rounded-lg border px-card-pad py-3 text-left transition-colors",
                      checked
                        ? "border-brand bg-brand-soft"
                        : "border-line hover:border-brand/40",
                      focusRing
                    )}
                    data-testid={`household-budget-${option}`}
                  >
                    <span className="block text-label text-ink">
                      {t(CHOICE_KEYS[option].title)}
                    </span>
                    <span className="mt-0.5 block text-caption text-ink-dim">
                      {t(CHOICE_KEYS[option].body)}
                    </span>
                  </button>
                );
              })}
            </div>
          </div>

          {failure !== null ? (
            <p
              role="status"
              className="text-caption text-caution-ink"
              data-testid="household-create-error"
            >
              {failure}
            </p>
          ) : null}
        </div>

        <DialogFooter className="items-center sm:justify-between">
          <p className="text-caption text-ink-dim sm:max-w-[16rem]">
            {t("household.createReassurance")}
          </p>
          <div className="flex items-center gap-2">
            <Button
              variant="outline"
              disabled={pending}
              onClick={() => onOpenChange(false)}
              data-testid="household-create-cancel"
            >
              {t("household.cancel")}
            </Button>
            <Button
              disabled={!canSubmit}
              onClick={submit}
              data-testid="household-create-submit"
            >
              {t("household.createSubmit")}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
