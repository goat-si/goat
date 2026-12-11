import type { EnvironmentId } from "@goat2/contracts";
import { splitEnvironmentSections } from "../connection/environmentSections";
import { selectHubEnvironmentId } from "../connection/connectHubIntent";

// FE-COLOR-RESTRAINT-01: keep machine rows neutral instead of assigning an 8-hue rainbow palette.
const NEUTRAL_ENVIRONMENT_TINT = "accent-foreground-muted" as const;

export function mobileEnvironmentHueKey(
  environments: readonly {
    readonly environmentId: EnvironmentId;
    readonly isRelayManaged: boolean;
  }[],
  storedHubId: EnvironmentId | null,
): string {
  const { localEnvironments } = splitEnvironmentSections({
    connectedEnvironments: environments,
    cloudEnvironments: null,
  });
  const hub = selectHubEnvironmentId(localEnvironments, storedHubId);
  return JSON.stringify([environments.map((environment) => environment.environmentId).sort(), hub]);
}

export function mobileEnvironmentHuesFromKey(key: string) {
  const [environmentIds, hub] = JSON.parse(key) as [string[], string | null];
  return new Map<string, typeof NEUTRAL_ENVIRONMENT_TINT>(
    environmentIds
      .filter((id) => id !== hub)
      .map((id) => [id, NEUTRAL_ENVIRONMENT_TINT] as const),
  );
}

export function assignMobileEnvironmentHues(
  environments: readonly {
    readonly environmentId: EnvironmentId;
    readonly isRelayManaged: boolean;
  }[],
  storedHubId: EnvironmentId | null,
) {
  return mobileEnvironmentHuesFromKey(mobileEnvironmentHueKey(environments, storedHubId));
}
