import { useTranslation } from "react-i18next";
import { Link, useRouterState } from "@tanstack/react-router";
import { Car, LayoutDashboard } from "lucide-react";
import { SegmentedNav, SegmentedNavItem } from "@nixus/shared";
import { DESTINATIONS, isDestinationActive } from "@/lib/navigation";
import { householdDestinations } from "@/lib/householdScope";
import { useInHouseholdView } from "@/hooks/useHousehold";
import { useAgents } from "@/lib/agents";

const carNavItems = [
  { to: "/car", labelKey: "nav.carDashboard", icon: LayoutDashboard },
  { to: "/car/garage", labelKey: "nav.maintenanceGarage", icon: Car },
] as const;

// Four destinations, never more, as underlined tabs; sub-surfaces sit beneath as soft pills. Both
// levels are the shared SegmentedNav, so the strip looks and scrolls the same as Car, AI and Settings.
function FinanceNav() {
  const { t } = useTranslation();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const { inHousehold } = useInHouseholdView();

  // FR-12: the household strip is the personal one minus what has no household meaning. Derived
  // from the same table and the same predicate the route guard redirects on, so a hidden
  // destination can never still be reachable through its own tab.
  const destinations = inHousehold ? householdDestinations() : DESTINATIONS;
  const active = destinations.find((d) => isDestinationActive(d, pathname));
  const subSurfaces = active?.children ?? [];

  return (
    <div className="mb-section-gap flex shrink-0 flex-col gap-4">
      <SegmentedNav aria-label={t("nav.financeNav")}>
        {destinations.map((destination) => (
          <SegmentedNavItem
            key={destination.to}
            // Router-derived `activeProps` cannot express this: the link points at the first
            // sub-surface, so it would read as inactive on every sibling sub-surface while the
            // underline says otherwise. `active` drives aria-current, so the active destination
            // is not sighted-only.
            active={isDestinationActive(destination, pathname)}
            // Deep-link straight to the first sub-surface so the destination index redirect never
            // has to run, which would otherwise show a frame of the wrong surface.
            render={<Link to={destination.children[0]?.to ?? destination.to} />}
          >
            {t(destination.labelKey)}
          </SegmentedNavItem>
        ))}
      </SegmentedNav>

      {subSurfaces.length > 0 && (
        <SegmentedNav
          variant="pills"
          aria-label={t(`${active?.labelKey ?? "nav.financeNav"}`)}
        >
          {subSurfaces.map((sub) => (
            <SegmentedNavItem
              key={sub.to}
              active={pathname === sub.to || pathname.startsWith(`${sub.to}/`)}
              render={<Link to={sub.to} />}
            >
              {t(sub.labelKey)}
            </SegmentedNavItem>
          ))}
        </SegmentedNav>
      )}
    </div>
  );
}

export function DestinationNav() {
  const { t } = useTranslation();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const { agents } = useAgents();

  // Car and AI each sit inside a single rail module with a handful of sub-surfaces, which is the
  // segmented sub-nav case. Finance is the only module with destinations.
  if (pathname.startsWith("/car")) {
    return (
      <SegmentedNav aria-label={t("nav.carNav")} className="mb-section-gap shrink-0">
        {carNavItems.map((item) => (
          <SegmentedNavItem
            key={item.to}
            className="gap-2"
            active={
              item.to === "/car"
                ? pathname === "/car" || pathname === "/car/"
                : pathname === item.to || pathname.startsWith(`${item.to}/`)
            }
            render={<Link to={item.to} activeOptions={{ exact: item.to === "/car" }} />}
          >
            <item.icon className="icon-gradient size-4 shrink-0" aria-hidden="true" />
            {t(item.labelKey)}
          </SegmentedNavItem>
        ))}
      </SegmentedNav>
    );
  }

  // Settings owns its own section sub-nav, so it gets no destination strip. The explicit null is
  // load-bearing: the fallthrough is FinanceNav, which would paint Finance tabs over Settings.
  if (pathname.startsWith("/settings")) {
    return null;
  }

  // Home is its own rail module with no sub-surfaces; the same fallthrough rule applies.
  if (pathname === "/home" || pathname.startsWith("/home/")) {
    return null;
  }

  // The onboarding wizard and the account profile are not Finance surfaces: Finance pills above
  // them would claim a destination the user is not in.
  if (pathname.startsWith("/onboarding") || pathname.startsWith("/profile")) {
    return null;
  }

  if (pathname.startsWith("/ai")) {
    return (
      <SegmentedNav aria-label={t("nav.aiNav")} className="mb-section-gap shrink-0">
        {agents.map((agent) => (
          <SegmentedNavItem
            key={agent.id}
            className="gap-2"
            active={pathname === `/ai/${agent.id}`}
            render={<Link to="/ai/$agentId" params={{ agentId: agent.id }} />}
          >
            <agent.icon className="icon-gradient size-4 shrink-0" aria-hidden="true" />
            {t(agent.nameKey)}
          </SegmentedNavItem>
        ))}
      </SegmentedNav>
    );
  }

  return <FinanceNav />;
}
