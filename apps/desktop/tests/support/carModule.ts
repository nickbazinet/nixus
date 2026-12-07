import type { Page } from "@playwright/test";
import { grantCapabilities } from "./capabilities";

export type CarModuleGrant = "classic" | "advance";

const CAPABILITIES: Record<CarModuleGrant, string[]> = {
  classic: ["car_module", "household_net_worth", "insights", "multi_device_sync"],
  advance: ["car_module", "hosted_ai", "household_net_worth", "insights", "multi_device_sync"],
};

/**
 * Makes the Car module render its content: `grantCapabilities` with a Classic (or Advance)
 * capability list that carries `car_module`. Call it for every spec that opens `/car/*`, the car
 * agent, or Home surfaces that read the garage.
 */
export async function grantCarModule(
  page: Page,
  options: { grant?: CarModuleGrant; standalone?: boolean } = {},
): Promise<void> {
  const { grant = "classic", standalone = false } = options;
  await grantCapabilities(page, { capabilities: CAPABILITIES[grant], tier: grant, standalone });
}
