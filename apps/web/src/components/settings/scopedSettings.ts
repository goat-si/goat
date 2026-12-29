// These helpers retain v1's types but resolve every key at environment scope.
import type { EnvironmentId, ProjectId, ServerSettings } from "@goat2/contracts";
import type { EnvironmentConnectionPhase } from "@goat2/client/connection-phase";

export type ProjectSettingSource = "environment" | "project" | "t3.json";
export type ScopedSettingSource = ProjectSettingSource | "mixed";

export interface ScopedSettingsEnvironment {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly connection: { readonly phase: EnvironmentConnectionPhase };
  readonly serverConfig: {
    readonly settings: ServerSettings;
    readonly environment: {
      readonly capabilities: { readonly projectSettingsOverrides?: boolean | undefined; readonly storageUsage?: boolean; readonly storageScan?: boolean };
    };
  } | null;
}

export interface ScopedSettingsTarget {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly projectId: ProjectId | null;
  readonly projectFileName?: string;
  readonly settings: ServerSettings;
  readonly sources: Readonly<Record<string, ProjectSettingSource>>;
}

export interface ProjectOverrideEntry {
  readonly environmentId: EnvironmentId;
  readonly projectId: ProjectId;
}

export function isProjectScopedSettingKey(_key: string): false {
  return false;
}

export function scopedSettingsAreMixed(
  _targets: readonly Pick<ScopedSettingsTarget, "settings">[],
  _keys: readonly (keyof ServerSettings)[],
): boolean {
  return false;
}

export function scopedSettingsSource(
  _targets: readonly Pick<ScopedSettingsTarget, "sources">[],
  _keys: readonly (keyof ServerSettings)[],
): ScopedSettingSource {
  return "environment";
}

export function listProjectOverrides(
  _environments: readonly ScopedSettingsEnvironment[],
  _keys: readonly (keyof ServerSettings)[],
): readonly ProjectOverrideEntry[] {
  return [];
}
