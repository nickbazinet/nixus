import { createFileRoute, Outlet } from "@tanstack/react-router";
import { InsightsGate } from "@/components/insights/InsightsGate";

export const Route = createFileRoute("/insights")({
  component: InsightsLayout,
});

function InsightsLayout() {
  return (
    <InsightsGate>
      <Outlet />
    </InsightsGate>
  );
}
