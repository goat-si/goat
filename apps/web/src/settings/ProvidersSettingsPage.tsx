// Settings > Providers (Agents group): preserves the left-right side-by-side master-detail workspace
// (provider list on the left, active provider detail / catalog / first-run immediately editable on the right)
// while sharing the unified 4-group Settings sidebar, RemoteProvidersScope, and ?scopeMachine= preservation.
import type { UiState } from "../ui-state/uiState.ts";
import { ProvidersContent } from "../providers/ProvidersMode.tsx";

type SetUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => void;

export function ProvidersSettingsMain({ ui, setUi }: { readonly ui: UiState; readonly setUi: SetUi }) {
  return <ProvidersContent ui={ui} setUi={setUi} />;
}
