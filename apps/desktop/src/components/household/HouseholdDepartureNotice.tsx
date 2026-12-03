import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Copy } from "lucide-react";
import { Alert, AlertDescription, AlertTitle, Button } from "@nixus/shared";
import { useHouseholdStatus, useSwitchContext } from "@/hooks/useHousehold";
import { useDismissDeparture } from "@/hooks/useHouseholdAdmin";

/**
 * HD-10's notice: "You're no longer in <household>. We saved a copy as a new profile." with
 * `Open the copy` (FR-39, UX-DR24, mockup `19-leave`'s aftermath).
 *
 * ALWAYS MOUNTED in the shell, not rendered by a surface, and that is the point: the three
 * triggers of a departure (a voluntary leave, `/me` answering `not_member`, `/credentials`
 * answering `not_member`) include one that completes at LAUNCH from 37.2's marker, before any
 * surface has mounted. A notice owned by a page would be lost exactly when it matters most — the
 * member opens the app, their shared ledger is gone, and nothing says where it went.
 *
 * It is driven by `HouseholdStatus.departure`, which is read from the durable marker rather than
 * from an event, so it survives a relaunch and disappears only when the member dismisses it.
 */
export function HouseholdDepartureNotice() {
  const { t } = useTranslation();
  const status = useHouseholdStatus();
  const dismiss = useDismissDeparture();
  // `useSwitchContext` and not `useSelectDataset`: this control lives in the MOUNTED shell, so
  // the picker's full cache `clear()` would orphan every always-mounted observer on the profile
  // that just closed (36.9's recorded bug). The in-place sweep is the one for a hot swap.
  const select = useSwitchContext();

  const departure = status.data?.departure ?? null;
  if (departure === null) return null;

  const pending = dismiss.isPending || select.isPending;

  return (
    <div className="pointer-events-none fixed inset-x-0 bottom-4 z-40 flex justify-center px-page-x">
      <Alert
        variant="info"
        icon={<Copy />}
        className="pointer-events-auto max-w-xl shadow-[0_12px_32px_-16px_rgba(18,18,42,0.45)]"
        role="status"
        data-testid="household-departure-notice"
      >
        <AlertTitle>
          {t("household.departureTitle", { household: departure.household_name })}
        </AlertTitle>
        <AlertDescription>
          {t("household.departureBody", { copy: departure.copy_label })}
        </AlertDescription>
        <div className="mt-3 flex flex-wrap items-center gap-2">
          {/* Opening the copy also dismisses the notice: the member has been shown where their
            * data went, which is the only thing the marker was still being kept for. The order is
            * open-then-forget — a dismissal that landed before a failed switch would leave them
            * with no way back to the copy. */}
          <Button
            size="sm"
            disabled={pending}
            onClick={() =>
              select.mutate(departure.copy_dataset_id, {
                onSuccess: () => dismiss.mutate(undefined),
                onError: () => toast.error(t("household.departureOpenFailed")),
              })
            }
            data-testid="household-departure-open"
          >
            {t("household.departureOpenCopy")}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            disabled={pending}
            onClick={() => dismiss.mutate(undefined)}
            data-testid="household-departure-dismiss"
          >
            {t("household.departureDismiss")}
          </Button>
        </div>
      </Alert>
    </div>
  );
}
