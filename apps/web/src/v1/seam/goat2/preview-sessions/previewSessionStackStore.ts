// Adapted from GOAT 1 previewSessionStackStore.ts @916b5ccc1b2: per-thread display and dismissed sessions.
import { create } from "zustand";

type State = {
  shown: Readonly<Record<string, boolean>>;
  narrow: Readonly<Record<string, boolean>>;
  revealed: Readonly<Record<string, boolean>>;
  setNarrow: (thread: string, narrow: boolean) => void;
  hidden: Readonly<Record<string, readonly string[]>>;
  expanded: Readonly<Record<string, string | null>>;
  setShown: (thread: string, shown: boolean) => void;
  dismiss: (thread: string, id: string) => void;
  expand: (thread: string, id: string | null) => void;
};
const key = "goat2:agent-screen-cards:shown";
function loadShown(): Record<string, boolean> {
  try { const raw = sessionStorage.getItem(key); return raw ? JSON.parse(raw) as Record<string, boolean> : {}; } catch { return {}; }
}
export const usePreviewSessionStack = create<State>()((set) => ({
  shown: loadShown(), hidden: {}, expanded: {}, narrow: {}, revealed: {},
  setNarrow: (thread, narrow) => set((state) => state.narrow[thread] === narrow ? state : { narrow: { ...state.narrow, [thread]: narrow }, revealed: { ...state.revealed, [thread]: false } }),
  setShown: (thread, shown) => set((state) => {
    if (!shown && state.narrow[thread] && state.revealed[thread]) return { revealed: { ...state.revealed, [thread]: false } };
    const next = { ...state.shown, [thread]: shown };
    try { sessionStorage.setItem(key, JSON.stringify(next)); } catch { /* Storage is optional. */ }
    return { shown: next, revealed: { ...state.revealed, [thread]: shown && Boolean(state.narrow[thread]) }, hidden: shown ? { ...state.hidden, [thread]: [] } : state.hidden };
  }),
  dismiss: (thread, id) => set((state) => ({ hidden: { ...state.hidden, [thread]: [...(state.hidden[thread] ?? []), id] }, expanded: { ...state.expanded, [thread]: null } })),
  expand: (thread, id) => set((state) => ({ expanded: { ...state.expanded, [thread]: id } })),
}));
