// Who holds a desktop browser tab: a person, from their first click or key in it until the agent acts on it again.
// GOAT 1 @916b5ccc1b2 published a human owner per session (apps/server/src/preview/PreviewSessions.ts:120-143), masked a
// small card on it whether or not the tab was drawn there (apps/web/src/components/preview/sessions/AgentScreenCard.tsx
// :253-259) and refused the agent meanwhile (SessionControl.ts:264-268). GOAT 2's desktop reports only an input
// indicator, "human" until 750 ms after the last click or key (apps/desktop/src/preview/Input.ts:22-23), and its "agent"
// claim never reaches this window (AutomationActions.ts claimTab emits to the host's automation listeners). So the hold
// is kept here, fails closed, and survives a reload (written to both localStorage and sessionStorage, so one store
// failing still keeps it; keyed by the runtime tab id, which names the environment, thread and tab:
// browser/previewRuntimeTabId.ts). Holds are never evicted for room. It ends when:
// - the tab is closed, or
// - a newly accepted agent_cursor frame for exactly that tab (same thread, target id = runtime tab id) moves or acts,
//   after the person's input went idle (the desktop refuses the agent while it is "human"). Frames seen while the person
//   types, frames for other tabs, threads or machines, and replays of a frame already seen only advance or leave the
//   baseline; after a reload the first frame for a held tab only sets the baseline.
import { acceptsCursorState } from "@goat2/agent-cursor";
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { create } from "zustand";

const STORAGE_KEY = "goat2:browser-person-hold:v1";

type Holds = Readonly<Record<string, { readonly threadId: string; readonly at: number }>>;

function readHolds(): Holds {
  return { ...readStoredHolds(() => sessionStorage), ...readStoredHolds(() => localStorage) };
}

function readStoredHolds(storage: () => Storage): Holds {
  try {
    const raw = storage().getItem(STORAGE_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : null;
    if (!parsed || typeof parsed !== "object") return {};
    const holds: Record<string, { threadId: string; at: number }> = {};
    for (const [id, value] of Object.entries(parsed as Record<string, unknown>)) {
      const hold = value as { threadId?: unknown; at?: unknown } | null;
      if (hold && typeof hold.threadId === "string" && typeof hold.at === "number") holds[id] = { threadId: hold.threadId, at: hold.at };
    }
    return holds;
  } catch {
    return {};
  }
}

function writeHolds(holds: Holds): void {
  const value = Object.keys(holds).length === 0 ? null : JSON.stringify(holds);
  for (const storage of [() => localStorage, () => sessionStorage]) {
    try {
      if (value === null) storage().removeItem(STORAGE_KEY);
      else storage().setItem(STORAGE_KEY, value);
    } catch {
      /* This store is full or unavailable; the other one still keeps the hold across a reload. */
    }
  }
}

export const usePersonHeldBrowserTabs = create<{ readonly holds: Holds }>()(() => ({ holds: readHolds() }));

/** Per held tab, in this window only: the newest agent cursor frame seen since the hold began, and whether the person's input is recent. */
const watches = new Map<string, { baseline: AgentCursorSnapshot | null; typing: boolean }>();

/** Newer by the cursor store's own ordering (same owner: a higher sequence; another run or turn: after a hidden cursor or at a higher generation), so a replay of a frame already seen never counts. */
const newer = (next: AgentCursorSnapshot, than: AgentCursorSnapshot) => acceptsCursorState(than, next);

/**
 * The desktop's controller report for a hosted tab. "human" starts (or renews) the person's hold, with the agent cursor
 * already shown for that tab as the baseline; anything else only says the person's input went idle.
 */
export function notePersonInput(threadId: string, runtimeTabId: string, controller: string, shownCursor: AgentCursorSnapshot | null): void {
  if (controller !== "human") {
    const watch = watches.get(runtimeTabId);
    if (watch) watch.typing = false;
    return;
  }
  const watch = watches.get(runtimeTabId);
  const shown = shownCursor;
  if (watch) {
    watch.typing = true;
    if (shown && (watch.baseline === null || newer(shown, watch.baseline))) watch.baseline = shown;
  } else {
    watches.set(runtimeTabId, { baseline: shown, typing: true });
  }
  const { holds } = usePersonHeldBrowserTabs.getState();
  if (holds[runtimeTabId]?.threadId === threadId) return;
  const next = { ...holds, [runtimeTabId]: { threadId, at: Date.now() } };
  usePersonHeldBrowserTabs.setState({ holds: next });
  writeHolds(next);
}

/** One agent_cursor frame from the host, as received. Releases the hold of exactly its tab when it is the agent acting again. */
export function noteAgentCursorFrame(threadId: string, snapshot: AgentCursorSnapshot): void {
  const runtimeTabId = snapshot.identity.targetId;
  const hold = usePersonHeldBrowserTabs.getState().holds[runtimeTabId];
  if (!hold || hold.threadId !== threadId) return;
  const mark = snapshot;
  const watch = watches.get(runtimeTabId);
  if (!watch || watch.baseline === null) {
    // Nothing seen for this tab since the hold began here (a reload, or no cursor yet): this frame may predate the hold.
    watches.set(runtimeTabId, { baseline: mark, typing: watch?.typing ?? false });
    return;
  }
  if (!newer(mark, watch.baseline)) return;
  watch.baseline = mark;
  if (watch.typing || (snapshot.phase !== "moving" && snapshot.phase !== "acting")) return;
  releasePersonHolds([runtimeTabId]);
}

/** Ends the holds of these tabs (closed, or the agent acting again). */
export function releasePersonHolds(runtimeTabIds: ReadonlyArray<string>): void {
  for (const id of runtimeTabIds) watches.delete(id);
  const { holds } = usePersonHeldBrowserTabs.getState();
  if (!runtimeTabIds.some((id) => id in holds)) return;
  const next = Object.fromEntries(Object.entries(holds).filter(([id]) => !runtimeTabIds.includes(id)));
  usePersonHeldBrowserTabs.setState({ holds: next });
  writeHolds(next);
}

/** Whether a person holds this tab. */
export function usePersonHoldsTab(runtimeTabId: string | null): boolean {
  return usePersonHeldBrowserTabs((state) => runtimeTabId !== null && runtimeTabId in state.holds);
}

/** Whether a person holds any browser tab of this thread (for a browser card whose tab is not known). */
export function usePersonHoldsThreadTab(threadId: string | undefined): boolean {
  return usePersonHeldBrowserTabs((state) => threadId !== undefined && Object.values(state.holds).some((hold) => hold.threadId === threadId));
}

/** Tests: what a fresh window (a reload) starts with: the stored holds and no baselines. */
export function reloadPersonHoldsForTests(): void {
  watches.clear();
  usePersonHeldBrowserTabs.setState({ holds: readHolds() });
}
