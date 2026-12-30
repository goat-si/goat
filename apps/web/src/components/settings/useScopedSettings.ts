// These hooks use environment settings with no project overrides to clear.
// Updates route client keys to this browser and server keys to the host.
import type { UnifiedSettings } from "@goat2/contracts";
import { useEnvironmentSettings, useUpdateEnvironmentSettings } from "../../hooks/useSettings";
import { GOAT2_ENVIRONMENT_ID } from "../../environment";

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
