// Seam for v1 apps/web/src/components/settings/useScopedSettings.ts (goat 916b5ccc1b2): GOAT 2 has one environment and
// no project overrides (seam scopedSettings.ts), so the scope is always this Mac: reads merge its server settings with
// this browser's client settings (v1 useScopedSettings.ts:86-91), writes split client keys from server keys
// (seam useUpdateEnvironmentSettings), and there is nothing to clear.
import type { UnifiedSettings } from "@goat/contracts";
import { useEnvironmentSettings, useUpdateEnvironmentSettings } from "../../hooks/useSettings";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment";

export function useScopedSettings<T = UnifiedSettings>(selector?: (settings: UnifiedSettings) => T): T {
  return useEnvironmentSettings(GOAT2_ENVIRONMENT_ID, selector);
}

/** v1 useUpdateScopedSettings (useScopedSettings.ts:162-172) for GOAT 2's single scope. */
export function useUpdateScopedSettings() {
  return useUpdateEnvironmentSettings(GOAT2_ENVIRONMENT_ID);
}

export function useClearScopedSettings() {
  return (_keys: readonly string[]) => {};
}

export function useClearProjectOverrides() {
  return (_entries: readonly unknown[], _keys: readonly string[]) => {};
}
