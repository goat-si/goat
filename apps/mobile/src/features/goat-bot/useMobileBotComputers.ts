import type { EnvironmentId } from "@goat2/contracts";

import { useFleetMachines } from "../fleet/useFleetMachines";
import { useEnvironments } from "../../state/environments";
import { mobileBotComputerRows, type MobileBotComputerRow } from "./mobileBotComputerRows";

/**
 * The computers the bot's home can show: those saved on this phone, read from their own
 * connection, and the fleet members a connected computer reports. Null until this phone's saved
 * list has loaded, so a list still loading never reads as no computers.
 */
export function useMobileBotComputers(
  homeId: EnvironmentId | null,
): ReadonlyArray<MobileBotComputerRow> | null {
  const { isReady, environments } = useEnvironments();
  const fleet = useFleetMachines();
  if (!isReady) return null;
  return mobileBotComputerRows({
    saved: environments.map((entry) => ({
      environmentId: entry.environmentId,
      label:
        entry.serverConfig?.environment.label?.trim() || entry.label.trim() || entry.environmentId,
      phase: entry.connection.phase,
    })),
    fleet,
    homeId,
  });
}
