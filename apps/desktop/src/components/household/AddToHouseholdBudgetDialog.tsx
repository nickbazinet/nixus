import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Badge,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Money,
  Select,
  SelectContent,
  SelectGroup,
  SelectGroupLabel,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@nixus/shared";
import { CreditCard, Eye, RefreshCw, ShoppingCart, WifiOff } from "lucide-react";
import {
  matchHouseholdCategory,
  useHouseholdCategories,
  type HouseholdCategory,
} from "@/hooks/useHouseholdBudget";
import type { Expense } from "@/lib/types";

interface AddToHouseholdBudgetDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** One expense from a row menu, or several from the multi-select bulk action. */
  expenses: Expense[];
  /** The personal category name of the single expense, for the `Same name` pre-selection. */
  personalCategoryName?: string;
  /** The account the expense was paid from, for the summary card's second line. */
  accountName?: string;
  householdName: string;
  partnerName?: string;
  memberName?: string;
  pending: boolean;
  onConfirm: (category: HouseholdCategory) => void;
}

/**
 * Mockup `09-p-transactions`'s dialog (FR-24, UX-DR20).
 *
 * Four parts, in the mockup's order: the summary card, the household category picker with its
 * `Same name` chip, the three facts, and the offline note. The three facts are not decoration —
 * they are the three things a member cannot see from the row they clicked: who sees what, that no
 * household account moves, and that the copy stays linked to this expense.
 *
 * The picker reads the LAST-KNOWN household categories (`useHouseholdCategories`), because the
 * personal ledger is the open one here and the household's own budget is not readable. A computer
 * that has never opened the shared ledger therefore has no list, and the dialog says so rather
 * than offering an empty control.
 */
export function AddToHouseholdBudgetDialog({
  open,
  onOpenChange,
  expenses,
  personalCategoryName,
  accountName,
  householdName,
  partnerName,
  memberName,
  pending,
  onConfirm,
}: AddToHouseholdBudgetDialogProps) {
  const { t, i18n } = useTranslation();
  const { data: categories = [] } = useHouseholdCategories();
  const [chosen, setChosen] = useState<string>("");

  const matched = useMemo(
    () => matchHouseholdCategory(categories, personalCategoryName),
    [categories, personalCategoryName]
  );

  // Pre-selected by the case-insensitive name match, re-run when the dialog opens for another
  // expense: a selection left over from the previous row would be the one mistake this control
  // must not make.
  useEffect(() => {
    if (!open) return;
    setChosen(matched?.name ?? categories[0]?.name ?? "");
  }, [open, matched, categories]);

  const selected = categories.find((category) => category.name === chosen);
  const isSameName = matched != null && matched.name === chosen;
  const totalCents = expenses.reduce(
    (sum, expense) => sum + expense.amount_cents,
    0
  );
  const single = expenses.length === 1 ? expenses[0] : undefined;

  const groups = useMemo(() => {
    const byGroup = new Map<string, HouseholdCategory[]>();
    for (const category of categories) {
      const existing = byGroup.get(category.group_name) ?? [];
      existing.push(category);
      byGroup.set(category.group_name, existing);
    }
    return [...byGroup.entries()];
  }, [categories]);

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent data-testid="add-to-household-dialog">
        <DialogHeader>
          <DialogTitle>{t("household.assignTitle")}</DialogTitle>
          <DialogDescription>
            {t("household.assignSubtitle", { household: householdName })}
          </DialogDescription>
        </DialogHeader>

        <div
          className="flex items-center gap-3 rounded-lg bg-page px-4 py-3"
          data-testid="add-to-household-summary"
        >
          <ShoppingCart className="icon-gradient size-4 shrink-0" aria-hidden="true" />
          <div className="min-w-0 flex-1">
            <p className="truncate font-bold text-ink">
              {single
                ? single.merchant
                : t("household.assignManyMerchants", { count: expenses.length })}
            </p>
            <p className="truncate text-caption text-ink-dim">
              {[single?.date, accountName, personalCategoryName]
                .filter(Boolean)
                .join(" · ")}
            </p>
          </div>
          <Money cents={totalCents} locale={i18n.language} />
        </div>

        <div className="space-y-1.5">
          <span className="text-caption font-bold text-ink">
            {t("household.assignCategoryLabel")}
          </span>
          {categories.length === 0 ? (
            <p className="text-caption text-ink-dim" data-testid="no-household-categories">
              {t("household.assignNoCategories", { household: householdName })}
            </p>
          ) : (
            <Select
              value={chosen}
              onValueChange={(value) => setChosen(value ?? "")}
              items={categories.map((category) => ({
                value: category.name,
                label: `${category.group_name} → ${category.name}`,
              }))}
            >
              <SelectTrigger
                aria-label={t("household.assignCategoryLabel")}
                data-testid="household-category-select"
              >
                {/* Mockup `09-p-transactions` puts the chip INSIDE the control, beside the value:
                  * it is a statement about the selected category ("the household has one by this
                  * name"), and above the control it read as a claim about the whole field — and
                  * stopped being true the moment the member picked something else. */}
                <span className="flex min-w-0 flex-1 items-center justify-between gap-2">
                  <SelectValue className="truncate" />
                  {isSameName && (
                    <Badge variant="good" data-testid="same-name-chip">
                      {t("household.assignSameName")}
                    </Badge>
                  )}
                </span>
              </SelectTrigger>
              <SelectContent>
                {groups.map(([groupName, groupCategories]) => (
                  <SelectGroup key={groupName}>
                    <SelectGroupLabel>{groupName}</SelectGroupLabel>
                    {groupCategories.map((category) => (
                      <SelectItem key={category.name} value={category.name}>
                        {category.name}
                      </SelectItem>
                    ))}
                  </SelectGroup>
                ))}
              </SelectContent>
            </Select>
          )}
        </div>

        <ul className="space-y-3">
          <Fact
            icon={<Eye className="icon-gradient size-4 shrink-0" aria-hidden="true" />}
            title={t("household.assignFactSeenTitle", {
              partner: partnerName ?? householdName,
              name: memberName ?? t("household.assignFactSeenFallbackName"),
            })}
            body={t("household.assignFactSeenBody")}
          />
          <Fact
            icon={<CreditCard className="icon-gradient size-4 shrink-0" aria-hidden="true" />}
            title={t("household.assignFactNoAccountTitle")}
            body={t("household.assignFactNoAccountBody")}
          />
          <Fact
            icon={<RefreshCw className="icon-gradient size-4 shrink-0" aria-hidden="true" />}
            title={t("household.assignFactLinkedTitle")}
            body={t("household.assignFactLinkedBody")}
          />
        </ul>

        {/* Mockup `09-p-transactions` seats the offline note and the two buttons on ONE line
          * inside the panel. `DialogFooter`'s default is a full-bleed chrome bar pulled past the
          * panel's padding with negative margins, which on this dialog (the only one here with
          * copy of its own at the bottom) hangs the bar over the rounded corner and leaves the
          * note stranded above it. Flattened rather than re-implemented so the dialog keeps the
          * footer's own stacking and button order. */}
        <DialogFooter className="mx-0 mb-0 items-center gap-3 rounded-none border-t-0 bg-transparent p-0 sm:justify-between">
          <p className="flex min-w-0 items-start gap-2 text-caption text-ink-dim">
            <WifiOff className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
            {t("household.assignOfflineNote")}
          </p>
          <div className="flex shrink-0 flex-col-reverse gap-2 sm:flex-row">
            <Button variant="outline" onClick={() => onOpenChange(false)}>
              {t("common.cancel")}
            </Button>
            <Button
              disabled={!selected || pending}
              onClick={() => selected && onConfirm(selected)}
              data-testid="confirm-add-to-household"
            >
              {t("household.assignConfirm")}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function Fact({
  icon,
  title,
  body,
}: {
  icon: React.ReactNode;
  title: string;
  body: string;
}) {
  return (
    <li className="flex items-start gap-3">
      {icon}
      <div className="min-w-0">
        <p className="font-bold text-ink">{title}</p>
        <p className="text-caption text-ink-dim">{body}</p>
      </div>
    </li>
  );
}
