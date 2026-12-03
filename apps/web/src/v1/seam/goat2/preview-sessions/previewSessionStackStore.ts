// Adapted from GOAT 1 previewSessionStackStore.ts @916b5ccc1b2: per-thread display and dismissed sessions.
import { create } from "zustand";

type State = {
  shown: Readonly<Record<string, boolean>>;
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
  shown: loadShown(), hidden: {}, expanded: {},
  setShown: (thread, shown) => set((state) => {
    const next = { ...state.shown, [thread]: shown };
    try { sessionStorage.setItem(key, JSON.stringify(next)); } catch { /* Storage is optional. */ }
    return { shown: next, hidden: shown ? { ...state.hidden, [thread]: [] } : state.hidden };
  }),
  dismiss: (thread, id) => set((state) => ({ hidden: { ...state.hidden, [thread]: [...new Set([...(state.hidden[thread] ?? []), id])] }, expanded: { ...state.expanded, [thread]: null } })),
  expand: (thread, id) => set((state) => ({ expanded: { ...state.expanded, [thread]: id } })),
}));
