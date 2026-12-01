// Live agent cursor state per thread and target surface.
// Uses @goat2/agent-cursor ordering rules to discard stale snapshots from lower owner
// generations or sequences, and enforces the single-cursor invariant per rendered surface.
import { acceptsCursorState, sameOwner } from "@goat2/agent-cursor";
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { create } from "zustand";
import { useShallow } from "zustand/react/shallow";
import type { HostClient } from "../../../../host/client";

const hostCursorSubscriptions = new WeakMap<
  HostClient,
  { count: number; unsubscribe: () => void }
>();

/**
 * Registers at most one shared subscribeAgentCursor listener per HostClient across app-level
 * hosts and mounted browser cursor overlays, avoiding duplicate frame replay.
 */
export function subscribeHostAgentCursors(client: HostClient): () => void {
  let entry = hostCursorSubscriptions.get(client);
  if (!entry) {
    const unsubscribe = client.subscribeAgentCursor((event) => {
      applyAgentCursorFrame(event.threadId, event.snapshot);
    });
    entry = { count: 0, unsubscribe };
    hostCursorSubscriptions.set(client, entry);
  }
  entry.count += 1;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const current = hostCursorSubscriptions.get(client);
    if (!current) return;
    current.count -= 1;
    if (current.count <= 0) {
      hostCursorSubscriptions.delete(client);
      current.unsubscribe();
    }
  };
}

export interface AgentCursorStoreState {
  /** Latest accepted cursor snapshot per threadId -> targetId. */
  readonly byThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>;
}

const isGone = (snapshot: AgentCursorSnapshot): boolean =>
  snapshot.phase === "hidden" || snapshot.phase === "yielded";

/**
 * Pure cursor snapshot reducer.
 * Drops stale reports with lower generation/sequence and carries forward the last known point
 * when the same owner transitions phase without repeating coordinates.
 */
export function reduceCursor(
  previous: AgentCursorSnapshot | undefined,
  next: AgentCursorSnapshot,
): AgentCursorSnapshot | undefined {
  if (!acceptsCursorState(previous, next)) return previous;
  if (
    previous !== undefined &&
    sameOwner(previous.identity, next.identity) &&
    next.point === undefined &&
    !isGone(next) &&
    previous.point !== undefined
  ) {
    return { ...next, point: previous.point };
  }
  return next;
}

export const useAgentCursorStore = create<AgentCursorStoreState>()(() => ({
  byThreadId: {},
}));

/** Applies one host agent_cursor frame into the store, dropping stale snapshots. */
export function applyAgentCursorFrame(threadId: string, snapshot: AgentCursorSnapshot): boolean {
  const targetId = snapshot.identity.targetId;
  let accepted = false;
  useAgentCursorStore.setState((state) => {
    const threadTargets = state.byThreadId[threadId] ?? {};
    const previous = threadTargets[targetId];
    const next = reduceCursor(previous, snapshot);
    if (next === previous || next === undefined) return state;
    accepted = true;
    return {
      byThreadId: {
        ...state.byThreadId,
        [threadId]: {
          ...threadTargets,
          [targetId]: next,
        },
      },
    };
  });
  return accepted;
}

/** Clears stored cursor snapshots for a thread (e.g. when a thread is closed or reset). */
export function clearThreadAgentCursors(threadId: string): void {
  useAgentCursorStore.setState((state) => {
    if (!(threadId in state.byThreadId)) return state;
    const next = { ...state.byThreadId };
    delete next[threadId];
    return { byThreadId: next };
  });
}

/** Test helper: clears all cursor snapshots. */
export function resetAgentCursorStoreForTests(): void {
  useAgentCursorStore.setState({ byThreadId: {} });
}

export interface TabAgentCursorSelection {
  /** At most one visible cursor snapshot for the surface (single-cursor invariant). */
  readonly snapshot: AgentCursorSnapshot | null;
  /** Distinct active agent owners across targets in this thread (2+ reveals minimal name badge). */
  readonly activeAgentCount: number;
}

function ownerKey(snapshot: AgentCursorSnapshot): string {
  const id = snapshot.identity;
  return `${id.environmentId}\u0000${id.runId}\u0000${id.turnId}`;
}

function visibleOrNull(snapshot: AgentCursorSnapshot | undefined): AgentCursorSnapshot | null {
  if (snapshot === undefined || isGone(snapshot)) return null;
  return snapshot;
}

/**
 * Selects the single authoritative cursor snapshot for a browser tab surface and counts active
 * distinct agent owners on the thread.
 */
export function selectAgentCursorForTab(
  byThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>,
  threadId: string,
  tabId: string | null,
  runtimeTabId: string | null,
): TabAgentCursorSelection {
  const targets = byThreadId[threadId];
  if (!targets) return { snapshot: null, activeAgentCount: 0 };

  const activeOwners = new Set<string>();
  for (const entry of Object.values(targets)) {
    if (!isGone(entry)) activeOwners.add(ownerKey(entry));
  }

  let matched: AgentCursorSnapshot | null = null;
  if (runtimeTabId !== null) {
    matched = visibleOrNull(targets[runtimeTabId]);
  }
  if (matched === null && tabId !== null) {
    matched = visibleOrNull(targets[tabId]);
  }
  if (matched === null && tabId !== null) {
    const suffix = `:${tabId}`;
    for (const [targetId, entry] of Object.entries(targets)) {
      if (targetId.endsWith(suffix)) {
        const candidate = visibleOrNull(entry);
        if (candidate !== null) {
          matched = candidate;
          break;
        }
      }
    }
  }
  return { snapshot: matched, activeAgentCount: activeOwners.size };
}

export function useAgentCursorForTab(
  threadId: string,
  tabId: string | null,
  runtimeTabId: string | null,
): TabAgentCursorSelection {
  return useAgentCursorStore(
    useShallow((state) => selectAgentCursorForTab(state.byThreadId, threadId, tabId, runtimeTabId)),
  );
}

export interface ThreadAgentCursorSummary {
  readonly active: boolean;
  readonly needsYou: boolean;
  readonly phase: AgentCursorSnapshot["phase"] | null;
  readonly label: string | null;
  readonly targetId: string | null;
}

export function selectThreadAgentCursorSummary(
  byThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>,
  threadId: string,
): ThreadAgentCursorSummary {
  const targets = byThreadId[threadId];
  if (!targets) {
    return { active: false, needsYou: false, phase: null, label: null, targetId: null };
  }
  let primary: AgentCursorSnapshot | null = null;
  let anyNeedsYou = false;
  for (const entry of Object.values(targets)) {
    if (isGone(entry)) continue;
    if (entry.needsYou === true) anyNeedsYou = true;
    if (
      primary === null ||
      (entry.needsYou === true && primary.needsYou !== true) ||
      entry.identity.generation > primary.identity.generation ||
      (entry.identity.generation === primary.identity.generation &&
        entry.identity.sequence > primary.identity.sequence)
    ) {
      primary = entry;
    }
  }
  if (primary === null) {
    return { active: false, needsYou: false, phase: null, label: null, targetId: null };
  }
  return {
    active: true,
    needsYou: anyNeedsYou,
    phase: primary.phase,
    label: primary.label ?? null,
    targetId: primary.identity.targetId,
  };
}
