import type { Page } from "@playwright/test";
import { grantCapabilities } from "./capabilities";

export type InsightsGrant = "classic" | "advance";

const CAPABILITIES: Record<InsightsGrant, string[]> = {
  classic: ["car_module", "household_net_worth", "insights", "multi_device_sync"],
  advance: ["car_module", "hosted_ai", "household_net_worth", "insights", "multi_device_sync"],
};

/**
 * Makes an Insights route render its content: `grantCapabilities` with a Classic (or Advance)
 * capability list that carries `insights`. Call it for every spec that opens `/insights/*`.
 */
export async function grantInsights(
  page: Page,
  options: { grant?: InsightsGrant; standalone?: boolean } = {},
): Promise<void> {
  const { grant = "classic", standalone = false } = options;
  await grantCapabilities(page, { capabilities: CAPABILITIES[grant], tier: "classic", standalone });
}
