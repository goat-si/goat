// GOAT 2 runs one local host per app (docs/lanes/PART1.md fixed decisions), so the lifted v1 screens see exactly one
// environment: this machine, whose owner holds every scope.
import { AuthEnvironmentScope, EnvironmentId, type SessionGrantInput } from "@goat2/contracts";
import { describedMachineKind, machineKind } from "../../../i18n/machine.ts";

export const GOAT2_ENVIRONMENT_ID = EnvironmentId.make("goat2-local");
// The local machine as its platform names it ("This Mac", "This PC", "This computer"; i18n/machine.ts): the desktop
// bridge's platform (the computer running this app and its host), else the browser's. Unknown platforms use "This computer".
export function localMachineLabel(platform?: string): string {
  const kind = platform === undefined ? describedMachineKind() : machineKind(platform);
  return kind === "mac" ? "This Mac" : kind === "windows" ? "This PC" : "This computer";
}
export const GOAT2_ENVIRONMENT_LABEL = localMachineLabel();

export const GOAT2_OWNER_SESSION: SessionGrantInput = {
  authenticated: true,
  scopes: AuthEnvironmentScope.literals,
};
