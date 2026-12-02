import { useTranslation } from "react-i18next";
import { House } from "lucide-react";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
  Money,
} from "@nixus/shared";
import { useAccounts } from "@/hooks/useAccounts";
import { useAssets } from "@/hooks/useAssets";
import { useCanShareWithHousehold } from "@/hooks/useShareWithHousehold";
import { useMaskProps } from "@/contexts/ValuesVisibilityContext";
import { isLiabilityAccountType } from "@/lib/accountUtils";
import { ASSET_TYPE_KEYS } from "@/lib/assetUtils";

/**
 * FR-17 / UX-DR5: "What you share" on Settings › Household — every personal item the member has
 * turned on, with the value their partner sees.
 *
 * One list rather than three, because the question a member asks here is "what can they see?" and
 * not "how is it classified". A debt is shown as the amount owed, the way it is everywhere else in
 * the product, so the figure here is the same number the member reads on the Accounts page.
 *
 * It reads the OPEN ledger's accounts and assets, so it renders nothing when the household ledger
 * is the open one (`useCanShareWithHousehold`): the list would then describe the shared books
 * rather than the member's own, which is the opposite of what the card claims.
 *
 * Mounted by the Settings › Household page (Story 36.10 owns that route).
 */
export function WhatYouShareCard() {
  const { t, i18n } = useTranslation();
  const maskProps = useMaskProps();
  const canShare = useCanShareWithHousehold();
  const accounts = useAccounts();
  const assets = useAssets();

  if (!canShare) return null;

  const shared = [
    ...(accounts.data ?? [])
      .filter((account) => account.share_with_household)
      .map((account) => ({
        key: `account-${account.id}`,
        name: account.name,
        detail: account.institution,
        cents: isLiabilityAccountType(account.account_type)
          ? Math.abs(account.balance_cents)
          : account.balance_cents,
      })),
    ...(assets.data ?? [])
      .filter((asset) => asset.share_with_household)
      .map((asset) => ({
        key: `asset-${asset.id}`,
        name: asset.name,
        detail: ASSET_TYPE_KEYS[asset.asset_type]
          ? t(ASSET_TYPE_KEYS[asset.asset_type])
          : asset.asset_type,
        cents: asset.value_cents,
      })),
  ];

  return (
    <Card data-testid="what-you-share-card">
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <House aria-hidden="true" className="size-4 text-brand-ink" />
          {t("household.whatYouShareTitle")}
        </CardTitle>
        <CardDescription>{t("household.whatYouShareHelp")}</CardDescription>
      </CardHeader>
      <CardContent>
        {shared.length === 0 ? (
          <p className="text-caption text-ink-dim" data-testid="what-you-share-empty">
            {t("household.whatYouShareEmpty")}
          </p>
        ) : (
          <ul>
            {shared.map((item) => (
              <li
                key={item.key}
                className="flex items-center gap-3 border-b border-line py-2.5 last:border-b-0"
                data-testid="what-you-share-row"
              >
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-label text-ink">
                    {item.name}
                  </span>
                  <span className="block truncate text-caption text-ink-dim">
                    {item.detail}
                  </span>
                </span>
                <span className="money shrink-0 text-label font-bold text-ink">
                  <Money cents={item.cents} locale={i18n.language} {...maskProps} />
                </span>
              </li>
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  );
}
