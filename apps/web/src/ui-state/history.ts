// Back / forward over GOAT 2's own navigation (lane F). Every change of where the person is (mode, bot, thread, settings
// page) becomes a browser history entry, and going back restores it, so v1's navigationHistory (window.history and the
// Navigation API; lifted unchanged) drives the title bar's back / forward buttons as in v1.
import type { UiState, UiStore } from "./uiState.ts";

type Place = Pick<UiState, "mode" | "botId" | "threadId"> & { readonly settingsPath: string | null };

const placeOf = (s: UiState): Place => ({ mode: s.mode, botId: s.botId, threadId: s.threadId, settingsPath: s.settingsPath ?? null });
const keyOf = (p: Place) => JSON.stringify(p);

export function bindUiHistory(store: UiStore): () => void {
  let current = keyOf(placeOf(store.get()));
  let restoring = false;
  window.history.replaceState({ goat2Place: placeOf(store.get()) }, "");
  const unsubscribe = store.subscribe(() => {
    const place = placeOf(store.get());
    const key = keyOf(place);
    if (key === current) return;
    current = key;
    if (!restoring) window.history.pushState({ goat2Place: place }, "");
  });
  const onPop = (event: PopStateEvent) => {
    const place = (event.state as { goat2Place?: Place } | null)?.goat2Place;
    if (!place) return;
    restoring = true;
    current = keyOf(place);
    store.set({ mode: place.mode, botId: place.botId, threadId: place.threadId, ...(place.settingsPath ? { settingsPath: place.settingsPath } : {}) });
    restoring = false;
  };
  window.addEventListener("popstate", onPop);
  return () => {
    unsubscribe();
    window.removeEventListener("popstate", onPop);
  };
}
