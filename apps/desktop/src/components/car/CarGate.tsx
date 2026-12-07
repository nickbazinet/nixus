import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Card, Skeleton } from "@nixus/shared";
import { CarLockedPage } from "@/components/car/CarLockedPage";
import { CapabilityGate } from "@/components/billing/CapabilityGate";
import { PageHeader } from "@/components/shared/PageHeader";
import { CAR_MODULE_CAPABILITY } from "@/lib/billing";

/**
 * The one gate on the Car destination. It renders the locked page INSTEAD of the children, never
 * on top of them: the data hooks live in the child routes, so a locked profile never mounts them
 * and never reads its car data.
 */
export function CarGate({ children }: { children: ReactNode }) {
  return (
    <CapabilityGate
      capability={CAR_MODULE_CAPABILITY}
      skeleton={<CarGateSkeleton />}
      fallback={(state) => <CarLockedPage state={state} />}
    >
      {children}
    </CapabilityGate>
  );
}

/** Shown while the profile or the plan is still resolving, so no locked page ever flashes. */
function CarGateSkeleton() {
  const { t } = useTranslation();

  return (
    <div data-testid="car-gate-resolving">
      <PageHeader title={t("sidebar.car")} period={false} />
      <Card className="p-card-pad">
        <Skeleton rows={6} />
      </Card>
    </div>
  );
}
