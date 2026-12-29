import { cloudSessionPlace, onOpenCloudSession } from "../cloud-agents/openCloudSession.ts";
import { bindUiHistory } from "./history.ts";
import type { UiStore } from "./uiState.ts";
export { withCloudCards } from "../cloud-agents/cloudSidebarCode.ts";
export { placeOfRow } from "./rowPlace.ts";

export function bindUiPlaces(store: UiStore): () => void {
  const stops = [bindUiHistory(store), onOpenCloudSession((ref) => store.set(cloudSessionPlace(ref)))];
  return () => { for (const stop of stops) stop(); };
}
