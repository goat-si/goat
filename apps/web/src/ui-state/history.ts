// Back / forward over GOAT 2's own navigation (lane F). Every change of where the person is (mode, bot, thread, settings
// page and its search) becomes a browser history entry, and going back restores that place exactly, so v1's
// navigationHistory (window.history and the Navigation API; lifted unchanged) drives the title bar's back / forward.
// Starting a thread from the empty "New thread" composer replaces that draft entry (the composer calls
// replaceNextPlace just before it opens the new thread): Back goes to where the person was before, not to an empty
// draft. Any other move, picking an existing thread from the draft included, adds an entry. The worker panel a bot
// shows (panelThreadId) and whether the right panel is open are part of the place; opening or closing the panel only
// updates the current entry (it is not a step of its own).
import type { UiState, UiStore } from "./uiState.ts";

interface Place {
  readonly mode: UiState["mode"];
  readonly botId: string;
  readonly threadId: string | null;
  readonly externalJobId?: string | null;
  readonly cloudSessionRef?: UiState["cloudSessionRef"];
  readonly nativeAgent?: UiState["nativeAgent"];
  readonly panelThreadId: string | null;
  readonly splitThreadId: string | null;
  readonly panelOpen: boolean;
  readonly settingsPath: string | null;
  readonly settingsSearch: Readonly<Record<string, string>>;
}

const placeOf = (s: UiState): Place => ({
  mode: s.mode, botId: s.botId, threadId: s.threadId, externalJobId: s.externalJobId ?? null, cloudSessionRef: s.cloudSessionRef ?? null, nativeAgent: s.nativeAgent ?? null, panelThreadId: s.panelThreadId, splitThreadId: s.splitThreadId ?? null, panelOpen: s.panelOpen, settingsPath: s.settingsPath ?? null, settingsSearch: s.settingsSearch ?? {},
});
const keyOf = (p: Place) => JSON.stringify(p);
const onlyPanelOpenChanged = (from: Place, to: Place) => keyOf({ ...from, panelOpen: to.panelOpen }) === keyOf(to);
const isDraftToStarted = (from: Place, to: Place) =>
  from.mode === "threads" && to.mode === "threads" && from.threadId === null && to.threadId !== null;

let replaceNext = false;
let redirectNext = false;
let currentHistoryIndex = 0;
let maxHistoryIndex = 0;

/** The next change of place replaces the current history entry (a thread just started from the New thread draft). */
export function replaceNextPlace(): void {
  replaceNext = true;
}

/** The next move from one open thread to another replaces the current history entry: an open thread found to run on
 * another machine (RemoteThreadPending's locate_thread answer), so Back never lands on the place that redirects again. */
export function replaceNextThreadRedirect(): void {
  redirectNext = true;
}

const isThreadRedirect = (from: Place, to: Place) =>
  from.mode === "threads" && to.mode === "threads" && from.threadId !== null && to.threadId !== null;

/** True when `window.history.back()` will land on an earlier in-app `goat2Place` entry rather than leaving the app. */
export function canGoBackInUiHistory(): boolean {
  return currentHistoryIndex > 0;
}

/** True when `window.history.forward()` will land on a later in-app `goat2Place` entry. */
export function canGoForwardInUiHistory(): boolean {
  return currentHistoryIndex < maxHistoryIndex;
}

export function bindUiHistory(store: UiStore): () => void {
  let restoring = false;
  // A reload keeps its own entry's place: the store's saved state may come from another tab (shared localStorage),
  // so an entry that already has a place wins; only a new entry is seeded from the store.
  const rawState = window.history.state as { goat2Place?: Place; goat2HistoryIndex?: number } | null;
  const existing = rawState?.goat2Place;
  if (existing) restore(existing);
  let current = placeOf(store.get());
  currentHistoryIndex =
    typeof rawState?.goat2HistoryIndex === "number" && rawState.goat2HistoryIndex >= 0
      ? rawState.goat2HistoryIndex
      : 0;
  maxHistoryIndex = currentHistoryIndex;
  window.history.replaceState(
    { ...(rawState as object | null), goat2Place: current, goat2HistoryIndex: currentHistoryIndex },
    "",
  );
  const unsubscribe = store.subscribe(() => {
    const place = placeOf(store.get());
    if (keyOf(place) === keyOf(current)) return;
    const previous = current;
    current = place;
    const replace = replaceNext;
    replaceNext = false;
    const redirect = redirectNext;
    redirectNext = false;
    if (restoring) return;
    if ((replace && isDraftToStarted(previous, place)) || (redirect && isThreadRedirect(previous, place)) || onlyPanelOpenChanged(previous, place)) {
      window.history.replaceState(
        { goat2Place: place, goat2HistoryIndex: currentHistoryIndex },
        "",
      );
    } else {
      currentHistoryIndex += 1;
      maxHistoryIndex = currentHistoryIndex;
      window.history.pushState(
        { goat2Place: place, goat2HistoryIndex: currentHistoryIndex },
        "",
      );
    }
  });
  function restore(place: Place) {
    restoring = true;
    store.set({
      mode: place.mode, botId: place.botId, threadId: place.threadId, externalJobId: place.externalJobId ?? null, cloudSessionRef: place.cloudSessionRef ?? null, nativeAgent: place.nativeAgent ?? null,
      panelThreadId: place.panelThreadId ?? null, splitThreadId: place.splitThreadId ?? null, ...(place.panelOpen !== undefined ? { panelOpen: place.panelOpen } : {}),
      settingsPath: place.settingsPath ?? undefined, settingsSearch: { ...place.settingsSearch },
    });
    restoring = false;
  }
  const onPop = (event: PopStateEvent) => {
    const state = event.state as { goat2Place?: Place; goat2HistoryIndex?: number } | null;
    const place = state?.goat2Place;
    if (!place) return;
    currentHistoryIndex =
      typeof state?.goat2HistoryIndex === "number" && state.goat2HistoryIndex >= 0
        ? state.goat2HistoryIndex
        : 0;
    if (currentHistoryIndex > maxHistoryIndex) maxHistoryIndex = currentHistoryIndex;
    current = place;
    restore(place);
  };
  window.addEventListener("popstate", onPop);
  return () => {
    unsubscribe();
    window.removeEventListener("popstate", onPop);
  };
}
