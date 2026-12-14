import { localBotCommandsAllowed } from "./mobilePoolOwner";
import type { EnvironmentId } from "@goat2/contracts";

import { appAtomRegistry } from "../../state/atom-registry";
import { environmentPresentations, useEnvironmentPresentation } from "../../state/presentation";

/** Whether a bot's computer is connected now; bot writes are offered only then. */
export function useGoatBotComputerConnected(environmentId: EnvironmentId | null): boolean {
  const connected = useEnvironmentPresentation(environmentId).presentation?.connection.phase === "connected";
  return connected && environmentId !== null && localBotCommandsAllowed(environmentId);
}

/** The same, read when a write runs: a menu opened before a disconnect still sends nothing. */
export function goatBotComputerConnectedNow(environmentId: EnvironmentId): boolean {
  return (
    localBotCommandsAllowed(environmentId) &&
    appAtomRegistry.get(environmentPresentations.presentationAtom(environmentId))?.connection
      .phase === "connected"
  );
}
