import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { Effect, Stream } from "effect";
import type { HostFrame } from "./frames.ts";
import { decodeRemoteMachineThreadId, wireThread } from "./remoteThreadIdentity.ts";
import type { Goat2Wire } from "./threadMethod.ts";

type OwnerFrame = Extract<HostFrame, { type: "browser_tab_owner" }>;

export interface BrowserOwnersState {
  readonly ready: boolean;
  readonly epoch: string | null;
  readonly machine: string;
  readonly tabs: Readonly<Record<string, OwnerFrame>>;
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

/** This is a separate thread subscription; remote routes remain masked until they relay owners. */
export function subscribeBrowserOwners(wire: Goat2Wire, input: { readonly threadId: string }) {
  return Stream.unwrap(wire.hello.pipe(Effect.map((hello) => {
    const initial = emptyBrowserOwners(hello.label);
    if (decodeRemoteMachineThreadId(input.threadId)) return Stream.succeed(initial);
    return wire.subscribe({ type: "subscribe_thread", ...wireThread(input.threadId, wire), after: null, compactWindow: true }).pipe(
      Stream.filter((frame) => frame.type === "error"
        ? frame.code === "owner_stream_lagged"
        : "threadId" in frame && frame.threadId === input.threadId && (frame.type === "thread_reset" || frame.type === "browser_tab_owner" || frame.type === "browser_tab_owners_caught_up" || frame.type === "agent_cursor")),
      Stream.scan(() => initial, applyBrowserOwnerFrame),
      Stream.catch(() => Stream.succeed(initial)),
    );
  })));
}
