// Back / forward over GOAT 2's own navigation (lane F). Every change of where the person is (mode, bot, thread, settings
// page and its search) becomes a browser history entry, and going back restores that place exactly, so v1's
// navigationHistory (window.history and the Navigation API; lifted unchanged) drives the title bar's back / forward.
// Starting a thread from the empty "New thread" composer replaces that draft entry: Back goes to where the person was
// before, not to an empty draft.
import type { UiState, UiStore } from "./uiState.ts";

interface Place {
  readonly mode: UiState["mode"];
  readonly botId: string;
  readonly threadId: string | null;
  readonly settingsPath: string | null;
  readonly settingsSearch: Readonly<Record<string, string>>;
}

const placeOf = (s: UiState): Place => ({
  mode: s.mode, botId: s.botId, threadId: s.threadId, settingsPath: s.settingsPath ?? null, settingsSearch: s.settingsSearch ?? {},
});
const keyOf = (p: Place) => JSON.stringify(p);
const isDraftToStarted = (from: Place, to: Place) =>
  from.mode === "threads" && to.mode === "threads" && from.threadId === null && to.threadId !== null;

export function bindUiHistory(store: UiStore): () => void {
  let current = placeOf(store.get());
  let restoring = false;
  window.history.replaceState({ goat2Place: current }, "");
  const unsubscribe = store.subscribe(() => {
    const place = placeOf(store.get());
    if (keyOf(place) === keyOf(current)) return;
    const previous = current;
    current = place;
    if (restoring) return;
    if (isDraftToStarted(previous, place)) window.history.replaceState({ goat2Place: place }, "");
    else window.history.pushState({ goat2Place: place }, "");
  });
  const onPop = (event: PopStateEvent) => {
    const place = (event.state as { goat2Place?: Place } | null)?.goat2Place;
    if (!place) return;
    restoring = true;
    current = place;
    store.set({
      mode: place.mode, botId: place.botId, threadId: place.threadId,
      settingsPath: place.settingsPath ?? undefined, settingsSearch: { ...place.settingsSearch },
    });
    restoring = false;
  };
  window.addEventListener("popstate", onPop);
  return () => {
    unsubscribe();
    window.removeEventListener("popstate", onPop);
  };
}
