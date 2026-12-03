import { useTranslation } from "react-i18next";
import { ArrowLeftRight, ShieldCheck, TriangleAlert } from "lucide-react";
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
} from "@nixus/shared";
import { isLiabilityAccountType } from "@/lib/accountUtils";
import { useHouseholdPartnerName } from "@/hooks/useShareWithHousehold";
import {
  useMoveReview,
  useMoveToHousehold,
  type MovableKind,
} from "@/hooks/useHouseholdMove";

interface MoveToHouseholdDialogProps {
  kind: MovableKind;
  itemId: number;
  itemName: string;
  householdName: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/**
 * The review dialog of mockup `15-move-review` (FR-29, FR-30, FR-31, UX-DR21).
 *
 * Every number on it is computed in the personal ledger by `household_move_review` — the same
 * function the confirmation re-runs — so what the member approves is what is delivered. Nothing is
 * deleted on confirm: the bundle is queued, the row starts showing `Moving…`, and the originals go
 * only once the household has acknowledged every chunk (HD-8).
 */
export function MoveToHouseholdDialog({
  kind,
  itemId,
  itemName,
  householdName,
  open,
  onOpenChange,
}: MoveToHouseholdDialogProps) {
  const { t } = useTranslation();
  const partner = useHouseholdPartnerName();
  const { data: review, isLoading } = useMoveReview(kind, itemId, open);
  const move = useMoveToHousehold();

  const blocked = (review?.blocked_by_projects ?? []).length > 0;
  const transfers = review?.transfer_partners ?? [];
  const transferCount = transfers.reduce(
    (total, partnerAccount) => total + partnerAccount.transfers,
    0
  );

  const confirm = () => {
    move.mutate(
      { kind, itemId },
      { onSuccess: () => onOpenChange(false) }
    );
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent data-testid="move-to-household-dialog">
        <DialogHeader>
          <DialogTitle>
            {t("household.moveTitle", {
              item: itemName,
              household: householdName,
            })}
          </DialogTitle>
          <DialogDescription>
            {partner
              ? t("household.moveSubtitle", { partner })
              : t("household.moveSubtitleGeneric")}
          </DialogDescription>
        </DialogHeader>

        {isLoading || !review ? (
          <p className="text-sm text-muted-foreground">
            {t("household.moveLoading")}
          </p>
        ) : (
          <div className="space-y-4">
            <div className="flex items-center justify-between rounded-lg border p-3">
              <div>
                <p className="font-medium">{review.name}</p>
                <p className="text-sm text-muted-foreground">
                  {[review.institution, review.item_type, review.currency]
                    .filter(Boolean)
                    .join(" · ")}
                </p>
              </div>
              <Money cents={Math.abs(review.amount_cents)} />
            </div>

            <ul className="grid grid-cols-3 gap-3" data-testid="move-count-tiles">
              {(kind === "asset"
                ? [
                    [review.counts.holdings, t("household.moveTileHoldings")],
                  ]
                : [
                    [
                      review.counts.transactions,
                      t("household.moveTileTransactions"),
                    ],
                    [
                      review.counts.income_entries,
                      t("household.moveTileIncome"),
                    ],
                    [
                      review.counts.recurring_items,
                      t("household.moveTileRecurring"),
                    ],
                  ]
              ).map(([count, label]) => (
                <li key={String(label)} className="rounded-lg border p-3">
                  <p className="text-2xl font-semibold">{count}</p>
                  <p className="text-sm text-muted-foreground">{label}</p>
                </li>
              ))}
            </ul>

            {review.categories.length > 0 && (
              <section>
                <h3 className="mb-2 font-semibold">
                  {t("household.moveCategories")}
                </h3>
                <table className="w-full text-sm" data-testid="move-category-map">
                  <thead className="text-muted-foreground">
                    <tr>
                      <th className="text-left font-normal">
                        {t("household.moveCategoriesYours")}
                      </th>
                      <th className="text-left font-normal">
                        {t("household.moveCategoriesIn", {
                          household: householdName,
                        })}
                      </th>
                      <th className="text-right font-normal">
                        {t("household.moveTileTransactions")}
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {review.categories.map((mapping) => (
                      <tr key={mapping.personal_name} className="border-t">
                        <td className="py-2">{mapping.personal_name}</td>
                        <td className="py-2">
                          <span className="mr-2">{mapping.household_name}</span>
                          <Badge
                            variant={
                              mapping.creates_category ? "brand" : "good"
                            }
                          >
                            {mapping.creates_category
                              ? t("household.moveChipNew", {
                                  household: householdName,
                                })
                              : t("household.moveChipSameName")}
                          </Badge>
                        </td>
                        <td className="py-2 text-right">
                          {mapping.transactions}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </section>
            )}

            <p
              className="flex gap-2 rounded-lg bg-caution-bg p-3 text-sm text-caution-ink"
              data-testid="move-caution"
            >
              <TriangleAlert className="size-4 shrink-0" aria-hidden="true" />
              <span>
                <strong>
                  {t(
                    isLiabilityAccountType(review.item_type)
                      ? "household.moveCautionDebt"
                      : "household.moveCaution",
                    {
                      // ALWAYS the magnitude: 38.4 records that a card balance may be stored with
                      // either sign, so the direction is taken from the item's TYPE (a debt that
                      // leaves raises personal net worth) and never from the number.
                      amount: formatCents(
                        Math.abs(review.amount_cents),
                        review.currency
                      ),
                    }
                  )}
                </strong>{" "}
                {t("household.moveCautionHelp")}
              </span>
            </p>

            {transferCount > 0 && (
              <p className="flex gap-2 text-sm" data-testid="move-transfers-fact">
                <ArrowLeftRight className="size-4 shrink-0" aria-hidden="true" />
                <span>
                  <strong>
                    {t("household.moveTransfers", {
                      count: transferCount,
                      account: transfers[0].account_name,
                    })}
                  </strong>
                  <br />
                  {t("household.moveTransfersHelp", {
                    household: householdName,
                  })}
                </span>
              </p>
            )}

            <p className="flex gap-2 text-sm">
              <ShieldCheck className="size-4 shrink-0" aria-hidden="true" />
              <span>
                <strong>{t("household.moveNothingLost")}</strong>
                <br />
                {t("household.moveNothingLostHelp", {
                  household: householdName,
                })}
              </span>
            </p>

            {blocked && (
              <p className="text-sm text-over-ink" data-testid="move-blocked">
                {t("household.moveBlockedProjects", {
                  projects: review.blocked_by_projects.join(", "),
                })}
              </p>
            )}
          </div>
        )}

        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            {t("common.cancel")}
          </Button>
          <Button
            onClick={confirm}
            disabled={blocked || isLoading || move.isPending}
            data-testid="confirm-move-to-household"
          >
            {t("household.moveConfirm", { household: householdName })}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** The caution banner quotes the figure in words, so it is formatted here rather than by `Money`. */
function formatCents(cents: number, currency: string): string {
  return new Intl.NumberFormat(undefined, {
    style: "currency",
    currency: currency || "CAD",
  }).format(cents / 100);
}
