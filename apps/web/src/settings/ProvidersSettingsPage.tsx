import type { UiState } from "../ui-state/uiState.ts";
import { ProvidersContent } from "../providers/ProvidersMode.tsx";

type SetUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => void;

export function ProvidersSettingsMain({ ui, setUi }: { readonly ui: UiState; readonly setUi: SetUi }) {
  return <ProvidersContent ui={ui} setUi={setUi} />;
}
