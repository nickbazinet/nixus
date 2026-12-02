import { useEffect } from "react";
import { useNavigate, useRouterState } from "@tanstack/react-router";
import { useInHouseholdView } from "@/hooks/useHousehold";
import {
  HOUSEHOLD_TODAY_PATH,
  isHouseholdHiddenRoute,
} from "@/lib/householdScope";

/**
 * FR-12's second half: in household view a surface that has no household meaning is not merely
 * hidden, it is unreachable.
 *
 * Hiding the nav entry is not the guarantee — a bookmark, the back button, a link inside copy, or
 * simply being ON `/insights/retirement` at the moment of the switch all arrive there with nothing
 * in the way — so the member is sent to household Today instead.
 *
 * `replace`, so the back button does not bounce between the hidden route and Today, and a
 * component rather than a `beforeLoad` guard because the answer is already in the cache the
 * always-mounted switcher keeps current: a router guard would have to `invoke("household_status")`
 * on every navigation to learn something this process already knows.
 */
export function HouseholdRouteGuard() {
  const navigate = useNavigate();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const { inHousehold } = useInHouseholdView();

  useEffect(() => {
    if (!inHousehold) return;
    if (!isHouseholdHiddenRoute(pathname)) return;
    void navigate({ to: HOUSEHOLD_TODAY_PATH, replace: true });
  }, [inHousehold, navigate, pathname]);

  return null;
}
