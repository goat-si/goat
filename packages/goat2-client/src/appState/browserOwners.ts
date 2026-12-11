// Browser tab owners and agent cursors of one thread, folded from its subscribe_thread frames: the state the phone's
// preview and live-view status read. The session's subscription is subscribeBrowserOwners in @goat2/client-runtime
// (goat2/browserOwners.ts).
import type { AgentCursorSnapshot, HostFrame } from "@goat2/contracts-rs";

export type BrowserOwnerFrame = Extract<HostFrame, { type: "browser_tab_owner" }>;

export interface BrowserOwnersState {
  readonly ready: boolean;
  readonly epoch: string | null;
  readonly machine: string;
  readonly tabs: Readonly<Record<string, BrowserOwnerFrame>>;
  readonly cursors: Readonly<Record<string, AgentCursorSnapshot>>;
}

export function emptyBrowserOwners(machine = ""): BrowserOwnersState {
  return { ready: false, epoch: null, machine, tabs: {}, cursors: {} };
}

/** A replay fence and disconnect discard every owner; missing epochs never establish ownership. */
export function applyBrowserOwnerFrame(state: BrowserOwnersState, frame: HostFrame): BrowserOwnersState {
  if (frame.type === "thread_reset" || (frame.type === "error" && frame.code === "owner_stream_lagged")) {
    return emptyBrowserOwners(state.machine);
  }
  if (frame.type === "browser_tab_owners_caught_up") {
    if (!frame.ownerEpoch || (state.epoch !== null && state.epoch !== frame.ownerEpoch)) return emptyBrowserOwners(state.machine);
    return { ...state, ready: true, epoch: frame.ownerEpoch };
  }
  if (frame.type === "browser_tab_owner") {
    const old = state.tabs[frame.tabId];
    if (old && old.sequence >= frame.sequence) return state;
    const tabs = { ...state.tabs };
    const cursors = { ...state.cursors };
    if (frame.closed) delete tabs[frame.tabId];
    else tabs[frame.tabId] = frame;
    if (frame.closed || frame.owner !== "agent" || (old && old.generation !== frame.generation)) delete cursors[frame.tabId];
    return { ...state, tabs, cursors };
  }
  if (frame.type === "agent_cursor") {
    const { snapshot } = frame;
    // Desktop tab owners and cursors both use the same runtime tab id. Do not match a
    // suffix or a guessed prefix: another environment can have the same short tab id.
    const tabId = snapshot.identity.targetId;
    if (state.tabs[tabId] && state.tabs[tabId]?.owner !== "agent") return state;
    const old = state.cursors[tabId];
    if (old && (old.identity.generation > snapshot.identity.generation || (old.identity.generation === snapshot.identity.generation && old.identity.sequence >= snapshot.identity.sequence))) return state;
    return { ...state, cursors: { ...state.cursors, [tabId]: snapshot } };
  }
  return state;
}
