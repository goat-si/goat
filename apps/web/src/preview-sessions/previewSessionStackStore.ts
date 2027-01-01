// Adapted from GOAT 1 previewSessionStackStore.ts @916b5ccc1b2: per-thread display, pins, and dismissed sessions.
import { create } from "zustand";
import type { PreviewCard } from "./PreviewSessionStack.tsx";

type State = {
  shown: Readonly<Record<string, boolean>>;
  hidden: Readonly<Record<string, readonly string[]>>;
  /** Hidden cards that faded by themselves after their surface ended; one comes back when its surface is live again. */
  faded: Readonly<Record<string, readonly string[]>>;
  expanded: Readonly<Record<string, string | null>>;
  pinned: Readonly<Record<string, Readonly<Record<string, PreviewCard>>>>;
  narrow: boolean;
  /** Threads whose main well shows Stage Mode (P15-4): the transcript at 38%, the live surface at 62%. */
  stage: Readonly<Record<string, true>>;
  /** Threads that have a live surface the stage can show, as the thread header last saw them (palette entry). */
  stageAvailable: Readonly<Record<string, true>>;
  setShown: (thread: string, shown: boolean) => void;
  setNarrow: (narrow: boolean) => void;
  dismiss: (thread: string, id: string) => void;
  fade: (thread: string, id: string) => void;
  revive: (thread: string, ids: readonly string[]) => void;
  expand: (thread: string, id: string | null) => void;
  togglePin: (thread: string, card: PreviewCard) => void;
  unpin: (thread: string, id: string) => void;
  syncPinned: (thread: string, cards: readonly PreviewCard[]) => void;
  setStage: (thread: string, open: boolean) => void;
  setStageAvailable: (thread: string, available: boolean) => void;
};
const key = "goat2:agent-screen-cards:shown";
function loadShown(): Record<string, boolean> {
  try { const raw = sessionStorage.getItem(key); return raw ? JSON.parse(raw) as Record<string, boolean> : {}; } catch { return {}; }
}

export function isPreviewStackShown(
  state: Pick<State, "shown" | "narrow">,
  thread?: string,
): boolean {
  if (thread) {
    const pref = state.shown[thread];
    if (pref === false) return false;
    if (pref === true) return true;
  }
  return !state.narrow;
}

function withFlag(flags: Readonly<Record<string, true>>, thread: string, on: boolean): Readonly<Record<string, true>> {
  if (on === (flags[thread] === true)) return flags;
  if (on) return { ...flags, [thread]: true };
  const next = { ...flags };
  delete next[thread];
  return next;
}

export const usePreviewSessionStack = create<State>()((set, get) => ({
  shown: loadShown(),
  hidden: {},
  faded: {},
  expanded: {},
  pinned: {},
  narrow: false,
  stage: {},
  stageAvailable: {},
  setShown: (thread, shown) => set((state) => {
    const next = { ...state.shown, [thread]: shown };
    try { sessionStorage.setItem(key, JSON.stringify(next)); } catch { /* Storage is optional. */ }
    return {
      shown: next,
      ...(shown ? { hidden: { ...state.hidden, [thread]: [] }, faded: { ...state.faded, [thread]: [] } } : {}),
    };
  }),
  setNarrow: (narrow) => set((state) => (state.narrow === narrow ? state : { narrow })),
  dismiss: (thread, id) => set((state) => {
    const threadPinned = state.pinned[thread];
    let nextPinned = state.pinned;
    if (threadPinned && id in threadPinned) {
      const copy = { ...threadPinned };
      delete copy[id];
      nextPinned = { ...state.pinned, [thread]: copy };
    }
    return {
      hidden: { ...state.hidden, [thread]: [...new Set([...(state.hidden[thread] ?? []), id])] },
      expanded: { ...state.expanded, [thread]: state.expanded[thread] === id ? null : state.expanded[thread] ?? null },
      pinned: nextPinned,
    };
  }),
  fade: (thread, id) => {
    get().dismiss(thread, id);
    set((state) => ({ faded: { ...state.faded, [thread]: [...new Set([...(state.faded[thread] ?? []), id])] } }));
  },
  revive: (thread, ids) => set((state) => {
    const back = new Set((state.faded[thread] ?? []).filter((id) => ids.includes(id)));
    if (back.size === 0) return state;
    const without = (list: readonly string[] | undefined) => (list ?? []).filter((id) => !back.has(id));
    return {
      hidden: { ...state.hidden, [thread]: without(state.hidden[thread]) },
      faded: { ...state.faded, [thread]: without(state.faded[thread]) },
    };
  }),
  expand: (thread, id) => set((state) => ({ expanded: { ...state.expanded, [thread]: id } })),
  togglePin: (thread, card) => set((state) => {
    const current = state.pinned[thread] ?? {};
    const nextThread = { ...current };
    if (card.id in nextThread) {
      delete nextThread[card.id];
    } else {
      nextThread[card.id] = card;
    }
    return { pinned: { ...state.pinned, [thread]: nextThread } };
  }),
  unpin: (thread, id) => set((state) => {
    const current = state.pinned[thread];
    if (!current || !(id in current)) return state;
    const nextThread = { ...current };
    delete nextThread[id];
    return { pinned: { ...state.pinned, [thread]: nextThread } };
  }),
  syncPinned: (thread, cards) => set((state) => {
    const current = state.pinned[thread] ?? {};
    const nextThread: Record<string, PreviewCard> = { ...current };
    let expanded = state.expanded[thread] ?? null;
    let hidden = state.hidden[thread] ?? [];
    let faded = state.faded[thread] ?? [];
    let changed = false;
    for (const card of cards) {
      const replaced = card.priorId;
      if (replaced !== undefined && faded.includes(replaced)) {
        // The person did not close it, so the new id may come back the way the old one could.
        const renamed = (ids: readonly string[]) => [...new Set(ids.map((id) => (id === replaced ? card.id : id)))];
        hidden = renamed(hidden);
        faded = renamed(faded);
        changed = true;
      } else if (replaced !== undefined && hidden.includes(replaced) && !hidden.includes(card.id)) { hidden = [...hidden, card.id]; changed = true; }
      if (replaced !== undefined && expanded === replaced) { expanded = card.id; changed = true; }
      if (replaced !== undefined && replaced in nextThread) delete nextThread[replaced];
      else if (!(card.id in current) || JSON.stringify(current[card.id]) === JSON.stringify(card)) continue;
      nextThread[card.id] = card;
      changed = true;
    }
    if (!changed) return state;
    return { pinned: { ...state.pinned, [thread]: nextThread }, expanded: { ...state.expanded, [thread]: expanded }, hidden: { ...state.hidden, [thread]: hidden }, faded: { ...state.faded, [thread]: faded } };
  }),
  setStage: (thread, open) => set((state) => {
    const stage = withFlag(state.stage, thread, open);
    return stage === state.stage ? state : { stage };
  }),
  setStageAvailable: (thread, available) => set((state) => {
    const stageAvailable = withFlag(state.stageAvailable, thread, available);
    return stageAvailable === state.stageAvailable ? state : { stageAvailable };
  }),
}));
