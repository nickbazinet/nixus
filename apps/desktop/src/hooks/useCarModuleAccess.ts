import { useCapabilityAccess } from "@/hooks/useCapabilityAccess";
import { CAR_MODULE_CAPABILITY } from "@/lib/billing";
import type { CapabilityAccess } from "@/lib/capabilityAccess";

/** The one reader of the Car module capability. */
export const useCarModuleAccess = (): CapabilityAccess => useCapabilityAccess(CAR_MODULE_CAPABILITY);
