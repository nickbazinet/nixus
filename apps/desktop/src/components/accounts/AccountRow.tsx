import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronRight, MoreHorizontal, Pencil, Trash2 } from "lucide-react";
import { toast } from "sonner";
import {
  Badge,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
  IconChip,
  Money,
} from "@nixus/shared";
import { InlineEditMoney } from "@/components/shared/InlineEdit";
import { MetricInfoTooltip } from "@/components/financial-health/MetricInfoTooltip";
import { RowAttributionNote } from "@/components/household/RowAttributionNote";
import { ShareAccountToggle } from "@/components/household/ShareItemToggles";
import { SharedWithHouseholdChip } from "@/components/household/SharedWithHouseholdChip";
import {
  MoveToHouseholdMenuItem,
  MoveToHouseholdRowDialog,
  MovingToHouseholdChip,
} from "@/components/household/MoveItemToHousehold";
import { StockRowDetail } from "@/components/assets/StockRowDetail";
import { useMaskProps } from "@/contexts/ValuesVisibilityContext";
import {
  useUpdateAccountBalance,
  useDeleteAccount,
} from "@/hooks/useAccounts";
import { useAccountEarmarkBreakdown } from "@/hooks/useProjects";
import {
  ACCOUNT_TYPE_ICONS,
  ACCOUNT_TYPE_KEYS,
  isLiabilityAccountType,
} from "@/lib/accountUtils";
import { sumAssetValueCents } from "@/lib/assetUtils";
import type { Account, PassiveAsset } from "@/lib/types";

interface AccountRowProps {
  account: Account;
  onEdit: (account: Account) => void;
  /** The stock holdings linked to this account, already sorted by value. */
  stockAssets?: PassiveAsset[];
}

/** Past a month a typed-in balance is data too old to trust, so it carries the `stale` treatment. */
const STALE_AFTER_DAYS = 30;

/** The indented breakdown lines under an expanded row: what the balance is made of. */
const subRow = "flex items-center gap-2 text-caption text-ink-dim";

const MS_PER_DAY = 86_400_000;

function ageInDays(isoString: string): number | null {
  const updated = new Date(isoString);
  if (Number.isNaN(updated.getTime())) return null;
  return Math.max(0, Math.floor((Date.now() - updated.getTime()) / MS_PER_DAY));
}

// The age is always spelled out beside the status, because a badge reading "Stale" next to an
// unexplained date tells the user something is wrong without telling them what.
function relativeAge(days: number, locale: string): string {
  const relative = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  if (days >= 60) return relative.format(-Math.round(days / 30), "month");
  if (days >= 14) return relative.format(-Math.round(days / 7), "week");
  return relative.format(-days, "day");
}

interface InvokeError {
  type?: string;
  message?: string;
  field?: string;
}

function readError(err: unknown): { type: string; message: string; field?: string } {
  const e = err as InvokeError;
  const message =
    e?.message ?? (typeof err === "string" ? err : JSON.stringify(err, null, 2));
  return {
    type: e?.type ?? "unknown",
    message: message ?? "An unexpected error occurred",
    field: e?.field,
  };
}

export function AccountRow({ account, onEdit, stockAssets = [] }: AccountRowProps) {
  const { t, i18n } = useTranslation();
  const maskProps = useMaskProps();
  const typeLabel = ACCOUNT_TYPE_KEYS[account.account_type]
    ? t(ACCOUNT_TYPE_KEYS[account.account_type])
    : account.account_type;
  const TypeIcon =
    ACCOUNT_TYPE_ICONS[account.account_type] ?? ACCOUNT_TYPE_ICONS.chequing;
  const isLiability = isLiabilityAccountType(account.account_type);

  const days = ageInDays(account.updated_at);
  const isStale = days !== null && days >= STALE_AFTER_DAYS;
  const updatedLabel =
    days === null
      ? null
      : t("accounts.updatedAge", { age: relativeAge(days, i18n.language) });

  const [showDeleteDialog, setShowDeleteDialog] = useState(false);
  // Beside the delete dialog's state, and for the same reason: a dialog owned by the overflow menu
  // is unmounted when the menu closes.
  const [showMoveDialog, setShowMoveDialog] = useState(false);
  const [expanded, setExpanded] = useState(false);

  const updateBalance = useUpdateAccountBalance();
  const deleteAccount = useDeleteAccount();
  const { data: earmarkData } = useAccountEarmarkBreakdown(account.id);

  // Ranked the same way the standalone bar used to: largest earmark first, so the sub-rows read as
  // "biggest commitment first" rather than in arbitrary DB order.
  const segments = useMemo(() => {
    if (!earmarkData || earmarkData.segments.length === 0) return [];
    return [...earmarkData.segments]
      .sort((first, second) => second.earmarked_cents - first.earmarked_cents)
      .map((segment) => ({
        ...segment,
        share:
          earmarkData.balance_cents > 0
            ? (segment.earmarked_cents / earmarkData.balance_cents) * 100
            : 0,
      }));
  }, [earmarkData]);
  const hasEarmarks = segments.length > 0;

  // The holdings' market value sits BESIDE the typed balance rather than inside it: the balance is
  // the account's cash, so the figure the row shows is the two added together. That is also why
  // this total is read-only — only the cash half is a number the user typed.
  const stockValueCents = sumAssetValueCents(stockAssets);
  const hasStocks = stockAssets.length > 0;
  const expandable = hasEarmarks || hasStocks;

  // A liability is entered and shown as a positive amount owed, but the stored sign is whatever the
  // backend already holds — so the user's edit is written back with the original sign preserved
  // rather than silently normalised.
  const storedSignIsNegative = account.balance_cents < 0;
  const displayCents = isLiability
    ? Math.abs(account.balance_cents)
    : account.balance_cents;

  const handleBalanceSave = (cents: number) => {
    const next = isLiability && storedSignIsNegative ? -cents : cents;
    if (next === account.balance_cents) return;
    updateBalance.mutate(
      { id: account.id, balance_cents: next },
      {
        onError: () => {
          toast.error(t("toast.saveFailed"));
        },
      }
    );
  };

  const handleDelete = () => {
    deleteAccount.mutate(account.id, {
      onSuccess: () => {
        toast.success(t("toast.deleteSuccess"));
        setShowDeleteDialog(false);
      },
      onError: (err) => {
        // A backend validation message names the projects still holding this account's money, so it
        // is shown verbatim. A `database` message carries an internal SQLite string and must not be.
        const { type, message } = readError(err);
        if (type === "validation") {
          toast.error(message);
          return;
        }
        toast.error(t("toast.deleteFailed"));
        setShowDeleteDialog(false);
      },
    });
  };

  return (
    <li className="border-b border-line last:border-b-0">
      <div className="flex items-center gap-3 py-3.5" data-testid="account-row">
        {expandable ? (
          <Button
            variant="ghost"
            size="icon-xs"
            className="-ml-1.5 shrink-0"
            onClick={() => setExpanded((current) => !current)}
            aria-expanded={expanded}
            aria-label={
              expanded
                ? t("accounts.collapseBreakdown", { name: account.name })
                : t("accounts.expandBreakdown", { name: account.name })
            }
            data-testid="account-earmark-toggle"
          >
            {expanded ? (
              <ChevronDown className="text-ink-dim" aria-hidden="true" />
            ) : (
              <ChevronRight className="text-ink-dim" aria-hidden="true" />
            )}
          </Button>
        ) : (
          // Reserves the toggle button's footprint so the chip and name line up with expandable
          // rows above and below instead of drifting left when there's nothing to expand.
          <span className="-ml-1.5 size-7 shrink-0" aria-hidden="true" />
        )}
        <IconChip icon={TypeIcon} size="sm" />

        <div className="min-w-0 flex-1">
          <span className="flex min-w-0 items-center gap-2">
            <span className="truncate text-label font-bold text-ink">
              {account.name}
            </span>
            {account.share_with_household && <SharedWithHouseholdChip />}
            <MovingToHouseholdChip kind="account" itemId={account.id} />
          </span>
          <p className="text-caption text-ink-dim">
            {account.institution} · {typeLabel} · {account.currency}
            {updatedLabel && !isStale ? ` · ${updatedLabel}` : null}
            {/* FR-14: in household view the row says WHO made the last change, beside the
              * "when" the personal ledger already shows. Renders nothing anywhere else. */}
            <RowAttributionNote table="accounts" rowId={account.id} />
          </p>
          {hasEarmarks && (
            <p
              className="text-caption text-ink-dim"
              data-testid="account-earmark-summary"
            >
              <Money
                cents={earmarkData?.earmarked_cents ?? 0}
                locale={i18n.language}
                {...maskProps}
              />{" "}
              {t("projects.accountEarmarkSetAsideSuffix")}
            </p>
          )}
          {hasStocks && (
            <p
              className="text-caption text-ink-dim"
              data-testid="account-stock-summary"
            >
              <Money
                cents={stockValueCents}
                locale={i18n.language}
                {...maskProps}
              />{" "}
              {t("accounts.stockValueSuffix", { count: stockAssets.length })}
            </p>
          )}
        </div>

        {isStale && updatedLabel && (
          <span className="inline-flex shrink-0 items-center gap-1.5">
            {/* A ring dot rather than a filled one: amber against crimson is the pair a
             * deuteranopic user cannot separate, and the dot column is the fastest scan path. */}
            <span
              data-slot="status-dot"
              data-status="caution"
              aria-hidden="true"
              className="size-[7px] shrink-0 rounded-full border-[1.5px] border-caution bg-transparent"
            />
            <Badge variant="caution">{updatedLabel}</Badge>
          </span>
        )}

        <div className="money shrink-0 text-right text-label font-bold text-ink">
          {hasStocks ? (
            // Derived, so it is shown the way a stock asset's own value is: read-only. The cash
            // half stays editable on the "Cash" sub-row below.
            <span data-testid="account-total">
              <Money
                cents={displayCents + stockValueCents}
                locale={i18n.language}
                {...maskProps}
              />
            </span>
          ) : (
            <InlineEditMoney
              value={displayCents}
              onSave={handleBalanceSave}
              allowZero
              className="font-bold"
              data-testid="account-balance"
            />
          )}
        </div>

        {/* Delete is demoted into the overflow rather than sitting beside Edit: a destructive
         * action is never a peer of an ordinary one in the same row. */}
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                variant="ghost"
                size="icon-sm"
                className="shrink-0"
                aria-label={t("accounts.rowActions", { name: account.name })}
                data-testid="account-row-menu"
              />
            }
          >
            <MoreHorizontal aria-hidden="true" />
          </DropdownMenuTrigger>
          {/* `w-max`: `DropdownMenuContent` is `w-(--anchor-width)`, and this
           * trigger is an icon button — anchored to it, "Share with household",
           * its helper and "Move to household…" each wrapped one word per line.
           * Sized to content, the household rows set the width (the share row
           * carries the 16rem minimum) and an ordinary Edit/Delete menu stays
           * compact. */}
          <DropdownMenuContent align="end" className="w-max min-w-48">
            <DropdownMenuItem
              onClick={() => onEdit(account)}
              data-testid="edit-account-button"
            >
              <Pencil aria-hidden="true" />
              {t("accounts.editAccount_action")}
            </DropdownMenuItem>
            <ShareAccountToggle
              account={account}
              testId="account-share-toggle"
            />
            <MoveToHouseholdMenuItem
              kind="account"
              itemId={account.id}
              onOpen={() => setShowMoveDialog(true)}
            />
            <DropdownMenuItem
              variant="destructive"
              onClick={() => setShowDeleteDialog(true)}
              data-testid="delete-account-button"
            >
              <Trash2 aria-hidden="true" />
              {t("accounts.deleteAccount_action")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>

      {expanded && (expandable || hasStocks) && (
        <div className="flex flex-col gap-2 pb-4 pl-[52px]">
          {hasStocks && (
            <div className={subRow} data-testid="account-cash-row">
              <span className="min-w-0 flex-1 truncate">
                {t("accounts.cashLabel")}
              </span>
              <InlineEditMoney
                value={displayCents}
                onSave={handleBalanceSave}
                allowZero
                className="text-caption"
                data-testid="account-balance"
              />
            </div>
          )}

          {hasEarmarks && (
            <div className={subRow} data-testid="account-earmark-unallocated-row">
              <span className="min-w-0 flex-1 truncate">
                {t("projects.accountEarmarkUnallocatedLabel")}
              </span>
              <span className="money" data-testid="account-earmark-unallocated-amount">
                <Money
                  cents={earmarkData?.unallocated_cents ?? 0}
                  locale={i18n.language}
                  {...maskProps}
                />
              </span>
            </div>
          )}

          {hasEarmarks &&
            segments.map((segment) => (
              <div
                key={segment.project_id}
                className={subRow}
                data-testid="account-earmark-project-row"
              >
                <span aria-hidden="true">↳</span>
                <span className="min-w-0 flex-1 truncate">
                  {segment.project_name}
                </span>
                <MetricInfoTooltip
                  ariaLabel={t("projects.accountEarmarkShareTooltipLabel", {
                    project: segment.project_name,
                  })}
                  content={t("projects.accountEarmarkShareTooltip", {
                    share: new Intl.NumberFormat(i18n.language, {
                      style: "percent",
                      maximumFractionDigits: 1,
                    }).format(segment.share / 100),
                    account: account.name,
                  })}
                  testId="account-earmark-share-tooltip"
                />
                <span className="money" data-testid="account-earmark-amount">
                  <Money
                    cents={segment.earmarked_cents}
                    locale={i18n.language}
                    {...maskProps}
                  />
                </span>
              </div>
            ))}

          {stockAssets.map((asset) => (
            <div
              key={asset.id}
              className={subRow}
              data-testid="account-stock-row"
            >
              <span aria-hidden="true">↳</span>
              <span className="min-w-0 truncate">{asset.name}</span>
              {asset.stock && <StockRowDetail holding={asset.stock} />}
              <span
                className="money ml-auto"
                data-testid="account-stock-amount"
              >
                <Money
                  cents={asset.value_cents}
                  locale={i18n.language}
                  {...maskProps}
                />
              </span>
            </div>
          ))}
        </div>
      )}

      <Dialog
        open={showDeleteDialog}
        onOpenChange={(open) => {
          if (!open) setShowDeleteDialog(false);
        }}
      >
        <DialogContent data-testid="delete-account-dialog">
          <DialogHeader>
            <DialogTitle>{t("accounts.deleteAccount")}</DialogTitle>
            <DialogDescription>
              {t("accounts.confirmDelete")} {account.name}?{" "}
              {t("accounts.cannotBeUndone")}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setShowDeleteDialog(false)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={handleDelete}
              data-testid="confirm-delete-account-button"
            >
              {t("common.delete")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <MoveToHouseholdRowDialog
        kind="account"
        itemId={account.id}
        itemName={account.name}
        open={showMoveDialog}
        onOpenChange={setShowMoveDialog}
      />
    </li>
  );
}
