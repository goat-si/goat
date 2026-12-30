import type { ServerProviderEntry } from "./wire.ts";

/** The fields every provider instance write repeats, so changing one setting keeps the rest. */
export function baseWireInstance(e: ServerProviderEntry) {
  return {
    instanceId: e.instanceId,
    driver: e.driver,
    enabled: e.enabled,
    ...(e.displayName ? { displayName: e.displayName } : {}),
    ...(e.acpAgentId ? { acpAgentId: e.acpAgentId } : {}),
  };
}
