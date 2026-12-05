// Who holds a desktop browser tab, as far as this window can tell. A card shows a browser page only when the window
// has positive evidence that the agent, not a person, drives that tab.
// GOAT 1 @916b5ccc1b2 published a human owner per session (apps/server/src/preview/PreviewSessions.ts:120-143), masked a
// small card on it whether or not the tab was drawn there (apps/web/src/components/preview/sessions/AgentScreenCard.tsx
// :253-259) and refused the agent meanwhile (SessionControl.ts:264-268). GOAT 2's desktop reports only an input
// indicator, "human" until 750 ms after the last click or key (apps/desktop/src/preview/Input.ts:22-23), and its "agent"
// claim never reaches this window (AutomationActions.ts claimTab emits to the host's automation listeners). So:
// - Evidence: a tab is the agent's once this window has accepted an agent_cursor frame for exactly that tab (same
//   thread, target id = this environment's runtime tab id, which names environment, thread and tab:
//   browser/previewRuntimeTabId.ts) that moves or acts, newer than the first frame this window saw for it (a
//   subscription replays the latest snapshot, which may predate a person's hold), while no person's input is recent
//   (the desktop refuses the agent then). A screenshot-only browser card of a thread shows once some tab of that
//   thread has such evidence. "Newer" is the cursor store's own rule (@goat2/agent-cursor acceptsCursorState).
// - Holds: a person's click or key in a hosted tab ("human") holds it, and the thread, until new evidence. The hold
//   reaches this app's other windows at once over a BroadcastChannel (no storage, no quota).
// - Nothing is persisted: a window that loads (a reload, a new window, the first launch) has no evidence and masks
//   every browser card, saying why, until the agent acts again. Fail closed by construction: there is no stored state to
//   lose, fail to write, or read back corrupt.
import { acceptsCursorState } from "@goat2/agent-cursor";
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { create } from "zustand";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

/** The channel this app's windows share holds on. */
export const HOLD_CHANNEL = "goat2:browser-person-hold";

type HoldState = {
  /** runtime tab id -> its thread: a person holds the tab. */
  readonly holds: Readonly<Record<string, string>>;
  /** Tabs and threads this window has seen the agent drive since it loaded (and since the last hold on them). */
  readonly agentTabs: ReadonlySet<string>;
  readonly agentThreads: ReadonlySet<string>;
};

const EMPTY: HoldState = { holds: {}, agentTabs: new Set(), agentThreads: new Set() };
export const usePersonHeldBrowserTabs = create<HoldState>()(() => EMPTY);

/** Per tab, in this window: the newest agent cursor frame seen, and whether a person's input is recent. */
const watches = new Map<string, { baseline: AgentCursorSnapshot | null; typing: boolean }>();

const newer = (next: AgentCursorSnapshot, than: AgentCursorSnapshot) => acceptsCursorState(than, next);

/** The thread a runtime tab id of this environment names, or null for any other target (another machine's tab, a desktop app). */
function localTabThread(runtimeTabId: string): string | null {
  try {
    const parts: unknown = JSON.parse(runtimeTabId);
    if (Array.isArray(parts) && parts.length === 4 && parts[0] === GOAT2_ENVIRONMENT_ID && typeof parts[1] === "string" && typeof parts[3] === "string") return parts[1];
  } catch {
    /* Not a runtime tab id. */
  }
  return null;
}

let channel: BroadcastChannel | null = null;
/**
 * False once this window cannot hear or tell the app's other windows (no BroadcastChannel, construction refused, a send
 * failed): it can no longer know whether a person took a tab elsewhere, so from then on it keeps no evidence and every
 * browser card stays masked (review R2 of f99e90029e7; the authoritative fix is the host-side hold).
 */
let channelOk = true;

function dropEvidence(): void {
  usePersonHeldBrowserTabs.setState((state) => ({ ...state, agentTabs: new Set(), agentThreads: new Set() }));
}

function channelLost(): void {
  channelOk = false;
  dropEvidence();
}

function holdChannel(): BroadcastChannel | null {
  if (!channelOk) return null;
  if (channel !== null) return channel;
  if (typeof BroadcastChannel === "undefined") {
    channelLost();
    return null;
  }
  try {
    channel = new BroadcastChannel(HOLD_CHANNEL);
  } catch {
    channelLost();
    return null;
  }
  // Never keeps a test worker (Node) alive.
  (channel as unknown as { unref?: () => void }).unref?.();
  channel.onmessage = (event: MessageEvent) => {
    const data = event.data as { type?: unknown; runtimeTabId?: unknown; threadId?: unknown } | null;
    if (data?.type === "hold" && typeof data.runtimeTabId === "string" && typeof data.threadId === "string") applyHold(data.threadId, data.runtimeTabId, null);
    // Anything else on the channel is from a newer or broken sender: this window can no longer trust its evidence.
    else dropEvidence();
  };
  channel.onmessageerror = () => dropEvidence();
  return channel;
}

/** Tells the other windows a person took a tab; a send that fails leaves this window unable to vouch for any tab. */
function postHold(message: { readonly type: "hold"; readonly threadId: string; readonly runtimeTabId: string }): void {
  const target = holdChannel();
  if (target === null) return;
  try {
    target.postMessage(message);
  } catch {
    channelLost();
  }
}

// Listen from the start: another window's hold must reach this one before any frame does.
if (typeof window !== "undefined") holdChannel();

/** A person holds this tab: it and its thread lose their evidence until the agent acts there again. */
function applyHold(threadId: string, runtimeTabId: string, shownCursor: AgentCursorSnapshot | null): boolean {
  const watch = watches.get(runtimeTabId);
  if (shownCursor && (!watch?.baseline || newer(shownCursor, watch.baseline))) watches.set(runtimeTabId, { baseline: shownCursor, typing: watch?.typing ?? false });
  const state = usePersonHeldBrowserTabs.getState();
  if (state.holds[runtimeTabId] === threadId && !state.agentTabs.has(runtimeTabId) && !state.agentThreads.has(threadId)) return false;
  const agentTabs = new Set(state.agentTabs);
  agentTabs.delete(runtimeTabId);
  const agentThreads = new Set(state.agentThreads);
  agentThreads.delete(threadId);
  usePersonHeldBrowserTabs.setState({ holds: { ...state.holds, [runtimeTabId]: threadId }, agentTabs, agentThreads });
  return true;
}

/**
 * The desktop's controller report for a hosted tab. "human" starts (or renews) the person's hold, with the agent cursor
 * already shown for that tab as the baseline, and tells the other windows; anything else only says the input went idle.
 */
export function notePersonInput(threadId: string, runtimeTabId: string, controller: string, shownCursor: AgentCursorSnapshot | null): void {
  const watch = watches.get(runtimeTabId);
  if (controller !== "human") {
    if (watch) watch.typing = false;
    return;
  }
  watches.set(runtimeTabId, { baseline: watch?.baseline ?? null, typing: true });
  if (applyHold(threadId, runtimeTabId, shownCursor)) postHold({ type: "hold", threadId, runtimeTabId });
}

/** One agent_cursor frame from the host, as received: evidence for exactly its tab when it is the agent acting anew. */
export function noteAgentCursorFrame(threadId: string, snapshot: AgentCursorSnapshot): void {
  // Without the channel this window cannot know about a hold taken in another window: no evidence, ever.
  if (holdChannel() === null) return;
  const runtimeTabId = snapshot.identity.targetId;
  if (localTabThread(runtimeTabId) !== threadId) return;
  const watch = watches.get(runtimeTabId);
  if (!watch || watch.baseline === null) {
    // The first frame this window sees for the tab may be a replay from before a person's hold.
    watches.set(runtimeTabId, { baseline: snapshot, typing: watch?.typing ?? false });
    return;
  }
  if (!newer(snapshot, watch.baseline)) return;
  watch.baseline = snapshot;
  if (watch.typing || (snapshot.phase !== "moving" && snapshot.phase !== "acting")) return;
  const state = usePersonHeldBrowserTabs.getState();
  if (state.agentTabs.has(runtimeTabId) && state.agentThreads.has(threadId) && !(runtimeTabId in state.holds)) return;
  const holds = { ...state.holds };
  delete holds[runtimeTabId];
  usePersonHeldBrowserTabs.setState({ holds, agentTabs: new Set([...state.agentTabs, runtimeTabId]), agentThreads: new Set([...state.agentThreads, threadId]) });
}

/** These tabs closed: their holds end (their evidence goes with them). */
export function releasePersonHolds(runtimeTabIds: ReadonlyArray<string>): void {
  for (const id of runtimeTabIds) watches.delete(id);
  const state = usePersonHeldBrowserTabs.getState();
  if (!runtimeTabIds.some((id) => id in state.holds || state.agentTabs.has(id))) return;
  const holds = Object.fromEntries(Object.entries(state.holds).filter(([id]) => !runtimeTabIds.includes(id)));
  usePersonHeldBrowserTabs.setState({ ...state, holds, agentTabs: new Set([...state.agentTabs].filter((id) => !runtimeTabIds.includes(id))) });
}

/** Why a browser card is masked: a person holds it, or this window has not seen the agent drive it yet. */
export type HoldReason = "person" | "unknown";

function tabHold(state: HoldState, runtimeTabId: string): HoldReason | null {
  if (runtimeTabId in state.holds) return "person";
  return state.agentTabs.has(runtimeTabId) ? null : "unknown";
}

function threadHold(state: HoldState, threadId: string): HoldReason | null {
  if (Object.values(state.holds).includes(threadId)) return "person";
  return state.agentThreads.has(threadId) ? null : "unknown";
}

/** Why this tab's card is masked, or null when it may show the page. */
export function useTabHold(runtimeTabId: string | null): HoldReason | null {
  return usePersonHeldBrowserTabs((state) => (runtimeTabId === null ? null : tabHold(state, runtimeTabId)));
}

/** Why a browser card of this thread whose tab is not known is masked, or null when it may show its picture. */
export function useThreadHold(threadId: string | undefined): HoldReason | null {
  return usePersonHeldBrowserTabs((state) => (threadId === undefined ? null : threadHold(state, threadId)));
}

/** Tests: what a freshly loaded window starts with (a reload): no holds, no evidence, no baselines. */
export function reloadPersonHoldsForTests(): void {
  watches.clear();
  usePersonHeldBrowserTabs.setState(EMPTY);
}
