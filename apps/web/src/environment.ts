// GOAT 2 runs one local host per app (docs/lanes/PART1.md fixed decisions), so the lifted v1 screens see exactly one
// environment: this machine, whose owner holds every scope.
import { AuthEnvironmentScope, EnvironmentId, type SessionGrantInput } from "@goat2/contracts";
import { getWebLocale, webT, type WebLocale } from "./i18n/index.ts";
import { describedMachineKind, machineKind, machineVars } from "./i18n/machine.ts";

export const GOAT2_ENVIRONMENT_ID = EnvironmentId.make("goat2-local");
// The local machine as its platform names it ("This Mac", "This PC", "This computer"; i18n/machine.ts): the desktop
// bridge's platform (the computer running this app and its host), else the browser's. Unknown platforms use "This computer".
// It reads the active language's catalog ("이 Mac", "Dieser PC"), so callers ask for it when they render.
export function localMachineLabel(platform?: string, locale: WebLocale = getWebLocale()): string {
  const kind = platform === undefined ? describedMachineKind() : machineKind(platform);
  return webT("thread.environment.thisMachine", machineVars(locale, kind), locale);
}

export const GOAT2_OWNER_SESSION: SessionGrantInput = {
  authenticated: true,
  scopes: AuthEnvironmentScope.literals,
};
