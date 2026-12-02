import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ShareWithHouseholdToggle } from "@/components/household/ShareWithHouseholdToggle";
import {
  useCanShareWithHousehold,
  useHouseholdPartnerName,
} from "@/hooks/useShareWithHousehold";
import { useSetAccountShared } from "@/hooks/useAccounts";
import { useSetAssetShared } from "@/hooks/useAssets";
import type { Account, PassiveAsset } from "@/lib/types";

/**
 * FR-17: the toggle bound to one account — the row menu's and the edit form's single call site.
 *
 * The membership check lives HERE rather than at each mount point, so "a non-member never sees it"
 * cannot be forgotten by the next surface that wants the control. A liability needs no variant of
 * its own: a debt IS an account type, so this is the control for mockup `08-p-accounts`' Cash,
 * Investments and Debts sections alike.
 */
export function ShareAccountToggle({
  account,
  testId,
}: {
  account: Account;
  testId?: string;
}) {
  const { t } = useTranslation();
  const canShare = useCanShareWithHousehold();
  const partnerName = useHouseholdPartnerName();
  const setShared = useSetAccountShared();

  if (!canShare) return null;

  return (
    <ShareWithHouseholdToggle
      shared={account.share_with_household}
      partnerName={partnerName}
      disabled={setShared.isPending}
      testId={testId}
      onChange={(next) =>
        setShared.mutate(
          { id: account.id, share_with_household: next },
          { onError: () => toast.error(t("toast.saveFailed")) }
        )
      }
    />
  );
}

/** FR-17: the same control for one asset (mockup `08-p-accounts`' "What you own" twin). */
export function ShareAssetToggle({
  asset,
  testId,
}: {
  asset: PassiveAsset;
  testId?: string;
}) {
  const { t } = useTranslation();
  const canShare = useCanShareWithHousehold();
  const partnerName = useHouseholdPartnerName();
  const setShared = useSetAssetShared();

  if (!canShare) return null;

  return (
    <ShareWithHouseholdToggle
      shared={asset.share_with_household}
      partnerName={partnerName}
      disabled={setShared.isPending}
      testId={testId}
      onChange={(next) =>
        setShared.mutate(
          { id: asset.id, share_with_household: next },
          { onError: () => toast.error(t("toast.saveFailed")) }
        )
      }
    />
  );
}
