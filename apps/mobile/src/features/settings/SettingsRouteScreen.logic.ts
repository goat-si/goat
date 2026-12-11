import type { EnvironmentId } from "@goat2/contracts";

export function resolveAutoSettleReferenceEnvironmentId(
  environments: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly canWriteSettings: boolean | null;
  }>,
): EnvironmentId | null {
  for (const environment of environments) {
    if (environment.canWriteSettings === null) return null;
    if (environment.canWriteSettings) return environment.environmentId;
  }
  return environments[0]?.environmentId ?? null;
}

export function resolveAgentAwarenessPlatformPresentation(platform: string): {
  readonly supported: boolean;
  readonly subtitle: string | undefined;
} {
  return platform === "ios" || platform === "android"
    ? { supported: true, subtitle: undefined }
    : { supported: false, subtitle: "Unavailable on this platform" };
}

export const GOAT2_PEN_CONNECTION_TAG = "Goat2PenConnectionTarget";

export interface SettingsTargetLike {
  readonly entry: {
    readonly target: {
      readonly _tag: string;
    };
  };
}

export interface SettingsSurfaceVisibility {
  /** True when the active settings scope targets GOAT 2 (Pen) hosts only. */
  readonly isGoat2HostMode: boolean;
  /** True when operating in Pen mode (no cloud config or GOAT 2 Pen targets present). */
  readonly isPenMode: boolean;
  /** Dead @clerk/expo Account UI is hidden on GOAT 2 hosts and when cloud config is absent. */
  readonly showAccountRow: boolean;
  /** Native GOAT 2 Account Management & Delete Account row for paired GOAT 2 Pen hosts. */
  readonly showGoat2AccountRow?: boolean;
  /** Notifications stays visible in Pen mode, GOAT 2 host mode, and cloud mode. */
  readonly showNotificationsRow: boolean;
  /** Legacy v1 Hub devices row is hidden on GOAT 2 hosts. */
  readonly showHubDevicesRow: boolean;
  /** Legacy v1 Connect coming-soon row is hidden on GOAT 2 hosts. */
  readonly showGoatConnectComingSoonRow: boolean;
  /** Forbidden phone Server settings (including Provider accounts & v1 host controls) are hidden on GOAT 2 hosts. */
  readonly showServerSettingsSection: boolean;
  /** Legacy v1 Scheduled tasks row is hidden on GOAT 2 hosts. */
  readonly showScheduledTasksRow: boolean;
}

export function isGoat2PenTarget(target: SettingsTargetLike): boolean {
  return target.entry.target._tag === GOAT2_PEN_CONNECTION_TAG;
}

export function resolveSettingsSurfaceVisibility(input: {
  readonly hasCloudConfig: boolean;
  readonly isGoatConnectEnabled: boolean;
  readonly environments: ReadonlyArray<SettingsTargetLike>;
  readonly selectedTargets: ReadonlyArray<SettingsTargetLike>;
}): SettingsSurfaceVisibility {
  const hasGoat2Environment = input.environments.some(isGoat2PenTarget);
  const hasV1Environment = input.environments.some((env) => !isGoat2PenTarget(env));
  const selectedHasGoat2 = input.selectedTargets.some(isGoat2PenTarget);
  const selectedHasV1 = input.selectedTargets.some((env) => !isGoat2PenTarget(env));

  const isGoat2HostMode =
    input.selectedTargets.length > 0
      ? selectedHasGoat2 && !selectedHasV1
      : hasGoat2Environment
        ? !hasV1Environment
        : !input.hasCloudConfig;

  const isPenMode = !input.hasCloudConfig || hasGoat2Environment;

  return {
    isGoat2HostMode,
    isPenMode,
    showAccountRow: input.hasCloudConfig && !isGoat2HostMode,
    showGoat2AccountRow: isGoat2HostMode || hasGoat2Environment,
    showNotificationsRow: true,
    showHubDevicesRow: !isGoat2HostMode,
    showGoatConnectComingSoonRow:
      !input.hasCloudConfig && !input.isGoatConnectEnabled && !isGoat2HostMode,
    showServerSettingsSection: !isGoat2HostMode,
    showScheduledTasksRow: !isGoat2HostMode,
  };
}
