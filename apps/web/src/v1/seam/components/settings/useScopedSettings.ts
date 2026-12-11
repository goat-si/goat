// Seam for v1 apps/web/src/components/settings/useScopedSettings.ts (goat 916b5ccc1b2): with no project overrides
// (seam scopedSettings.ts) there is nothing to clear.
// P5-N: useScopedSettings / useUpdateScopedSettings for the lifted NotificationSettings row: GOAT 2's one environment is
// the only scope (v1 :86-91 and :162-172 merge and write the scope's targets), so they read the merged settings of that
// environment and write through the seam's useUpdateEnvironmentSettings (client keys to this browser, server keys to the
// host), as v1's device-only client keys do.
import type { UnifiedSettings } from "@goat2/contracts";
import { useEnvironmentSettings, useUpdateEnvironmentSettings } from "../../hooks/useSettings";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment";

export function useScopedSettings<T = UnifiedSettings>(selector?: (settings: UnifiedSettings) => T): T {
  return useEnvironmentSettings(GOAT2_ENVIRONMENT_ID, selector);
}

export function useUpdateScopedSettings() {
  return useUpdateEnvironmentSettings(GOAT2_ENVIRONMENT_ID);
}

export function useClearScopedSettings() {
  return (_keys: readonly string[]) => {};
}

export function useClearProjectOverrides() {
  return (_entries: readonly unknown[], _keys: readonly string[]) => {};
}
