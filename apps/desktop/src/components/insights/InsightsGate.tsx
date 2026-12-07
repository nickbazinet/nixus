import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Card, Skeleton } from "@nixus/shared";
import { InsightsLockedPage } from "@/components/insights/InsightsLockedPage";
import { PageHeader } from "@/components/shared/PageHeader";
import { CapabilityGate } from "@/components/billing/CapabilityGate";
import { INSIGHTS_CAPABILITY } from "@/lib/billing";

/**
 * The one gate on the Insights destination (Insights IG-6). It renders the locked page INSTEAD of
 * the children, never on top of them: the data hooks live in the child routes, so a locked
 * profile never mounts them and never reads its Insights data (IG-7).
 */
export function InsightsGate({ children }: { children: ReactNode }) {
  return (
    <CapabilityGate
      capability={INSIGHTS_CAPABILITY}
      skeleton={<InsightsGateSkeleton />}
      fallback={(state) => <InsightsLockedPage state={state} />}
    >
      {children}
    </CapabilityGate>
  );
}

/** Shown while the profile or the plan is still resolving, so no locked page ever flashes. */
function InsightsGateSkeleton() {
  const { t } = useTranslation();

  return (
    <div data-testid="insights-gate-resolving">
      <PageHeader title={t("nav.insights")} period={false} />
      <Card className="p-card-pad">
        <Skeleton rows={6} />
      </Card>
    </div>
  );
}
