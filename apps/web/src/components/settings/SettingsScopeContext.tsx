// Seam for v1 apps/web/src/components/settings/SettingsScopeContext.tsx (goat 916b5ccc1b2): GOAT 2 renders settings for
// its one environment without v1's scope picker, so useOptionalSettingsScope() stays null (handled by settingsLayout),
// while useSettingsScope() returns GOAT 2's single local environment with reactive serverConfig.keybindings for
// KeybindingsSettingsPanel (W6-W4).
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId, ProjectId } from "@goat2/contracts";
import * as Option from "effect/Option";

import { GOAT2_ENVIRONMENT_ID, localMachineLabel } from "../../environment";
import { useWebLocale } from "../../i18n/index.ts";
import { goat2SettingsAtom } from "../../providerPort";
import { usePrimaryEnvironment, type EnvironmentPresentation } from "../../state/environments";
import {
  EMPTY_SERVER_PROVIDERS,
  goat2Platform,
  primaryServerKeybindingsAtom,
  primaryServerKeybindingsConfigPathAtom,
  type Goat2ServerConfig,
} from "../../state/server";
import type { ScopedSettingsEnvironment, ScopedSettingsTarget } from "./scopedSettings";

export interface SettingsScopeSearch {
  project?: string | undefined;
  machine?: string | undefined;
  checkout?: string | undefined;
}

export interface SettingsScopeValue {
  readonly scope: {
    readonly kind: "all" | "environment" | "project" | "checkout" | "unavailable";
    readonly label: string;
    readonly environmentIds: readonly EnvironmentId[];
  };
  readonly search: SettingsScopeSearch;
  readonly groups: ReadonlyArray<{
    readonly projectKey: string;
    readonly displayName: string;
    readonly memberProjects: ReadonlyArray<{ readonly environmentId: EnvironmentId; readonly id: ProjectId }>;
  }>;
  readonly environments: ReadonlyArray<EnvironmentPresentation>;
  readonly environment: EnvironmentPresentation | null;
  readonly connectedEnvironments: ReadonlyArray<ScopedSettingsEnvironment>;
  readonly targets: ReadonlyArray<ScopedSettingsTarget>;
  readonly target: ScopedSettingsTarget | null;
  readonly singleEnvironment: boolean;
  readonly deviceOnly: boolean;
  readonly selectScope: (next: SettingsScopeSearch) => void;
}

const FALLBACK_ENTRY: EnvironmentPresentation["entry"] = {
  target: {
    _tag: "PrimaryConnectionTarget",
    // A getter: this entry is built once at import, before the chosen language loads.
    get label() {
      return localMachineLabel();
    },
  },
  profile: Option.none(),
  enabled: true,
};

const noopSelectScope = (_next: SettingsScopeSearch) => {};

export function useOptionalSettingsScope(): SettingsScopeValue | null {
  return null;
}

export function useSettingsScope(): SettingsScopeValue {
  const locale = useWebLocale();
  const primary = usePrimaryEnvironment();
  const keybindings = useAtomValue(primaryServerKeybindingsAtom);
  const keybindingsConfigPath = useAtomValue(primaryServerKeybindingsConfigPathAtom);
  const settings = useAtomValue(goat2SettingsAtom);

  const serverConfig: Goat2ServerConfig = primary?.serverConfig
    ? { ...primary.serverConfig, keybindings, keybindingsConfigPath }
    : {
        environment: {
          environmentId: GOAT2_ENVIRONMENT_ID,
          label: localMachineLabel(undefined, locale),
          platform: goat2Platform(),
          capabilities: {
            storageUsage: true,
            // GOAT 2 reads free space from host_status but has no storage scan / clean-up command (P5-U2, lane F review).
            storageScan: false,
            modelCatalogRefresh: true,
            projectProviderInstanceOverrides: false,
            providerInstancePreconditions: false,
          },
        },
        keybindings,
        keybindingsConfigPath,
        providers: EMPTY_SERVER_PROVIDERS,
        settings,
      };

  const environment: EnvironmentPresentation = {
    environmentId: primary?.environmentId ?? GOAT2_ENVIRONMENT_ID,
    label: primary?.label ?? localMachineLabel(undefined, locale),
    displayUrl: primary?.displayUrl ?? null,
    relayManaged: primary?.relayManaged ?? false,
    entry: primary?.entry ?? FALLBACK_ENTRY,
    connection: { phase: "connected", error: null, traceId: null },
    serverConfig,
  };

  const scopedEnv: ScopedSettingsEnvironment = {
    environmentId: environment.environmentId,
    label: environment.label,
    connection: { phase: "connected" },
    serverConfig,
  };

  return {
    scope: {
      kind: "environment",
      label: environment.label,
      environmentIds: [environment.environmentId],
    },
    search: {},
    groups: [],
    environments: [environment],
    environment,
    connectedEnvironments: [scopedEnv],
    targets: [],
    target: null,
    singleEnvironment: true,
    deviceOnly: false,
    selectScope: noopSelectScope,
  };
}
