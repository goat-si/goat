// GOAT 2 runs one local host per app (docs/lanes/PART1.md fixed decisions), so the lifted v1 screens see exactly one
// environment: this machine, whose owner holds every scope.
import { AuthEnvironmentScope, EnvironmentId, type SessionGrantInput } from "@goat/contracts";

export const GOAT2_ENVIRONMENT_ID = EnvironmentId.make("goat2-local");
// The local machine as the platform names it ("This Mac", "This PC", "This computer" on Linux). Unknown platforms keep
// "This Mac", the label GOAT 2 shipped with.
export function localMachineLabel(platform: string = typeof navigator === "undefined" ? "" : navigator.platform): string {
  if (/win/i.test(platform)) return "This PC";
  if (/linux|x11|cros/i.test(platform)) return "This computer";
  return "This Mac";
}
export const GOAT2_ENVIRONMENT_LABEL = localMachineLabel();

export const GOAT2_OWNER_SESSION: SessionGrantInput = {
  authenticated: true,
  scopes: AuthEnvironmentScope.literals,
};
