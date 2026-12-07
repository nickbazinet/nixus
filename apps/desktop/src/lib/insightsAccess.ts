import { INSIGHTS_CAPABILITY } from "@/lib/billing";
import { capabilityAccessOf, type CapabilityAccess } from "@/lib/capabilityAccess";

export type InsightsAccess = CapabilityAccess;

export const insightsAccessOf = (input: Parameters<typeof capabilityAccessOf>[1]): InsightsAccess =>
  capabilityAccessOf(INSIGHTS_CAPABILITY, input);
