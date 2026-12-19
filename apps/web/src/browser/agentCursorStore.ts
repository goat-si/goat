// Live agent cursor state per thread and target surface.
// Uses @goat2/agent-cursor ordering rules to discard stale snapshots from lower owner
// generations or sequences, enforces the single-cursor invariant per rendered surface,
// and maintains coordinate-free per-thread summaries so UI chrome never re-renders at 60fps.
import { acceptsCursorState, sameOwner } from "@goat2/agent-cursor";
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { create } from "zustand";
import { useShallow } from "zustand/react/shallow";
import {
  extractBrowserTabIdFromCursorTargetId,
  extractPhoneDeviceIdFromCursorTargetId,
  isBrowserTabCursorTargetId,
  isPhoneCursorTargetId,
} from "../host/agentCursor";
import type { HostClient } from "../host/client";

const hostCursorSubscriptions = new WeakMap<
  HostClient,
  { count: number; unsubscribe: () => void }
>();

/**
 * Registers at most one shared subscribeAgentCursor listener per HostClient across app-level
 * hosts and mounted browser cursor overlays, avoiding duplicate frame replay and clearing
 * cached cursors cleanly whenever the host connection closes.
 */
export function subscribeHostAgentCursors(client: HostClient): () => void {
  if (typeof client.subscribeAgentCursor !== "function") return () => undefined;
  let entry = hostCursorSubscriptions.get(client);
  if (!entry) {
    const unsubscribeFrames = client.subscribeAgentCursor((event) => {
      applyAgentCursorFrame(event.threadId, event.snapshot);
    });
    const unsubscribeReset = client.subscribeAgentCursorReset?.((threadId) => {
      if (threadId === null) clearAllAgentCursors();
      else clearThreadAgentCursors(threadId);
    });
    const unsubscribe = () => {
      unsubscribeFrames();
      unsubscribeReset?.();
    };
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

export interface ThreadAgentCursorSummary {
  readonly active: boolean;
  readonly needsYou: boolean;
  readonly phase: AgentCursorSnapshot["phase"] | null;
  readonly label: string | null;
  readonly targetId: string | null;
  readonly environmentId: string | null;
}

export const EMPTY_THREAD_AGENT_CURSOR_SUMMARY: ThreadAgentCursorSummary = Object.freeze({
  active: false,
  needsYou: false,
  phase: null,
  label: null,
  targetId: null,
  environmentId: null,
});

export interface AgentCursorStoreState {
  /** Latest accepted cursor snapshot per threadId -> targetId. */
  readonly byThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>;
  /** Coordinate-free active cursor summary per threadId; referentially stable across pointer moves. */
  readonly summariesByThreadId: Readonly<Record<string, ThreadAgentCursorSummary>>;
}

const isGone = (snapshot: AgentCursorSnapshot): boolean =>
  snapshot.phase === "hidden" || snapshot.phase === "yielded";

function sameThreadCursorSummary(
  left: ThreadAgentCursorSummary | undefined,
  right: ThreadAgentCursorSummary | undefined,
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  return (
    left.active === right.active &&
    left.needsYou === right.needsYou &&
    left.phase === right.phase &&
    left.label === right.label &&
    left.targetId === right.targetId &&
    left.environmentId === right.environmentId
  );
}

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
  summariesByThreadId: {},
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
    const nextByThreadId = {
      ...state.byThreadId,
      [threadId]: {
        ...threadTargets,
        [targetId]: next,
      },
    };
    const nextSummary = selectThreadAgentCursorSummary(nextByThreadId, threadId);
    const prevSummary = state.summariesByThreadId[threadId];
    let summariesByThreadId = state.summariesByThreadId;
    if (!nextSummary.active) {
      if (prevSummary !== undefined) {
        const nextSummaries = { ...state.summariesByThreadId };
        delete nextSummaries[threadId];
        summariesByThreadId = nextSummaries;
      }
    } else if (!sameThreadCursorSummary(prevSummary, nextSummary)) {
      summariesByThreadId = {
        ...state.summariesByThreadId,
        [threadId]: nextSummary,
      };
    }
    return {
      byThreadId: nextByThreadId,
      summariesByThreadId,
    };
  });
  return accepted;
}

/** Clears stored cursor snapshots for a thread (e.g. when a thread is closed or reset). */
export function clearThreadAgentCursors(threadId: string): void {
  useAgentCursorStore.setState((state) => {
    const inByThread = threadId in state.byThreadId;
    const inSummaries = threadId in state.summariesByThreadId;
    if (!inByThread && !inSummaries) return state;
    const nextByThreadId = inByThread ? { ...state.byThreadId } : state.byThreadId;
    if (inByThread) delete (nextByThreadId as Record<string, unknown>)[threadId];
    const nextSummaries = inSummaries ? { ...state.summariesByThreadId } : state.summariesByThreadId;
    if (inSummaries) delete (nextSummaries as Record<string, unknown>)[threadId];
    return { byThreadId: nextByThreadId, summariesByThreadId: nextSummaries };
  });
}

/** Clears all stored cursor snapshots (e.g. when the host WebSocket disconnects). */
export function clearAllAgentCursors(): void {
  useAgentCursorStore.setState((state) => {
    if (
      Object.keys(state.byThreadId).length === 0 &&
      Object.keys(state.summariesByThreadId).length === 0
    ) {
      return state;
    }
    return { byThreadId: {}, summariesByThreadId: {} };
  });
}

/** Test helper: clears all cursor snapshots. */
export function resetAgentCursorStoreForTests(): void {
  useAgentCursorStore.setState({ byThreadId: {}, summariesByThreadId: {} });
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
 * The host's tab cursor target id is the desktop's runtime tab id (goat2-host-screen tabs.rs tab_cursor_ref), which names
 * the environment, thread and tab (browser/previewRuntimeTabId.ts). With a runtime id only that exact target matches: a
 * bare tab id or a ":tabId" suffix could be another environment's or machine's tab of the same thread.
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
  } else if (tabId !== null) {
    matched = visibleOrNull(targets[tabId]);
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

/** An app window's cursor target: neither a browser tab nor a phone/device target. */
export function isDesktopAppCursorTargetId(targetId: string): boolean {
  return (
    !targetId.trimStart().startsWith("[") &&
    !isBrowserTabCursorTargetId(targetId) &&
    !isPhoneCursorTargetId(targetId)
  );
}

/**
 * Selects the single authoritative visible cursor snapshot for a live browser mirroring view
 * (`PreviewSessionPicture` browser live frames or `RemoteBrowserLiveView`).
 * Matches exact `runtimeTabId` first, then any browser target whose extracted tab id equals `tabId`,
 * or when `tabId` is null (watching the thread's active tab) chooses the primary visible browser
 * target by `needsYou`, then highest `(generation, sequence)`.
 */
export function selectBrowserCardAgentCursor(
  byThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>,
  threadId: string,
  tabId: string | null,
  runtimeTabId: string | null = null,
): TabAgentCursorSelection {
  const targets = byThreadId[threadId];
  if (!targets) return { snapshot: null, activeAgentCount: 0 };

  const activeOwners = new Set<string>();
  let exactBest: AgentCursorSnapshot | null = null;
  let tabBest: AgentCursorSnapshot | null = null;
  let unscopedBest: AgentCursorSnapshot | null = null;
  const pickBetter = (
    current: AgentCursorSnapshot | null,
    candidate: AgentCursorSnapshot,
  ): AgentCursorSnapshot => {
    const waiting = candidate.needsYou === true;
    const bestWaiting = current?.needsYou === true;
    if (
      current === null ||
      (waiting && !bestWaiting) ||
      (waiting === bestWaiting &&
        (candidate.identity.generation > current.identity.generation ||
          (candidate.identity.generation === current.identity.generation &&
            candidate.identity.sequence > current.identity.sequence)))
    ) {
      return candidate;
    }
    return current;
  };

  for (const entry of Object.values(targets)) {
    if (isGone(entry)) continue;
    const targetId = entry.identity.targetId;
    const isExactRuntime = runtimeTabId !== null && targetId === runtimeTabId;
    const isExactTab = tabId !== null && targetId === tabId;
    const isBrowserTarget = isBrowserTabCursorTargetId(targetId);
    if (!isExactRuntime && !isExactTab && !isBrowserTarget) continue;
    activeOwners.add(ownerKey(entry));
    if (isExactRuntime) {
      exactBest = pickBetter(exactBest, entry);
      continue;
    }
    if (
      tabId !== null &&
      (isExactTab || extractBrowserTabIdFromCursorTargetId(targetId) === tabId)
    ) {
      tabBest = pickBetter(tabBest, entry);
      continue;
    }
    if (runtimeTabId === null && tabId === null && isBrowserTarget) {
      unscopedBest = pickBetter(unscopedBest, entry);
    }
  }

  const best = exactBest ?? tabBest ?? unscopedBest;
  return { snapshot: best, activeAgentCount: activeOwners.size };
}

export function useBrowserCardAgentCursor(
  threadId: string,
  tabId: string | null,
  runtimeTabId: string | null = null,
): TabAgentCursorSelection {
  return useAgentCursorStore(
    useShallow((state) => selectBrowserCardAgentCursor(state.byThreadId, threadId, tabId, runtimeTabId)),
  );
}

/**
 * Selects the single authoritative visible cursor snapshot for a live phone mirroring card.
 * Strictly requires a phone target (`phone:<deviceId>`) whose normalized device ID matches
 * `deviceId` (case-insensitive for iOS UDIDs), never matching desktop or browser targets.
 */
export function selectDeviceAgentCursor(
  byThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>,
  threadId: string,
  deviceId: string | null,
): TabAgentCursorSelection {
  const normalizedDeviceId = deviceId?.trim().toLowerCase() ?? "";
  if (normalizedDeviceId.length === 0) return { snapshot: null, activeAgentCount: 0 };
  const targets = byThreadId[threadId];
  if (!targets) return { snapshot: null, activeAgentCount: 0 };

  const activeOwners = new Set<string>();
  let best: AgentCursorSnapshot | null = null;
  for (const entry of Object.values(targets)) {
    if (isGone(entry)) continue;
    const targetId = entry.identity.targetId;
    if (!isPhoneCursorTargetId(targetId)) continue;
    const extracted = extractPhoneDeviceIdFromCursorTargetId(targetId)?.trim().toLowerCase() ?? "";
    if (extracted !== normalizedDeviceId) continue;
    activeOwners.add(ownerKey(entry));
    const waiting = entry.needsYou === true;
    const bestWaiting = best?.needsYou === true;
    if (
      best === null ||
      (waiting && !bestWaiting) ||
      (waiting === bestWaiting &&
        (entry.identity.generation > best.identity.generation ||
          (entry.identity.generation === best.identity.generation &&
            entry.identity.sequence > best.identity.sequence)))
    ) {
      best = entry;
    }
  }
  return { snapshot: best, activeAgentCount: activeOwners.size };
}

export function useDeviceCardAgentCursor(
  threadId: string,
  deviceId: string | null,
): TabAgentCursorSelection {
  return useAgentCursorStore(
    useShallow((state) => selectDeviceAgentCursor(state.byThreadId, threadId, deviceId)),
  );
}

/**
 * The thread's one visible app cursor of the card's run for its app picture card (GOAT 1 PreviewSessionThumbnail.tsx
 * :190-205 drew the session's cursor unless hidden or yielded): the one that needs you first, then the newest owner
 * generation and sequence. activeAgentCount counts the thread's distinct active owners, as for a tab.
 */
export function selectDesktopAgentCursor(
  byThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>,
  threadId: string,
  runId: string,
): TabAgentCursorSelection {
  const targets = byThreadId[threadId];
  if (!targets) return { snapshot: null, activeAgentCount: 0 };
  const activeOwners = new Set<string>();
  let best: AgentCursorSnapshot | null = null;
  for (const entry of Object.values(targets)) {
    if (isGone(entry)) continue;
    activeOwners.add(ownerKey(entry));
    if (entry.identity.runId !== runId || !isDesktopAppCursorTargetId(entry.identity.targetId) || entry.point === undefined) continue;
    const waiting = entry.needsYou === true;
    const bestWaiting = best?.needsYou === true;
    if (
      best === null ||
      (waiting && !bestWaiting) ||
      (waiting === bestWaiting &&
        (entry.identity.generation > best.identity.generation ||
          (entry.identity.generation === best.identity.generation && entry.identity.sequence > best.identity.sequence)))
    ) {
      best = entry;
    }
  }
  return { snapshot: best, activeAgentCount: activeOwners.size };
}

export function useDesktopAgentCursor(threadId: string, runId: string): TabAgentCursorSelection {
  return useAgentCursorStore(useShallow((state) => selectDesktopAgentCursor(state.byThreadId, threadId, runId)));
}

/** Primitive selector returning only the active phase for a browser tab (skips coordinate re-renders). */
export function selectTabAgentCursorPhase(
  byThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>,
  threadId: string,
  tabId: string | null,
  runtimeTabId: string | null,
): AgentCursorSnapshot["phase"] | null {
  return selectAgentCursorForTab(byThreadId, threadId, tabId, runtimeTabId).snapshot?.phase ?? null;
}

/** Subscribes to coordinate-free active cursor summaries across all threads. */
export function useAgentCursorSummaries(): Readonly<Record<string, ThreadAgentCursorSummary>> {
  return useAgentCursorStore(useShallow((state) => state.summariesByThreadId));
}

/** Subscribes to the coordinate-free active cursor summary for a single thread. */
export function useThreadAgentCursorSummary(threadId: string): ThreadAgentCursorSummary {
  return useAgentCursorStore(
    (state) => state.summariesByThreadId[threadId] ?? EMPTY_THREAD_AGENT_CURSOR_SUMMARY,
  );
}

export function selectThreadAgentCursorSummary(
  byThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>,
  threadId: string,
): ThreadAgentCursorSummary {
  const targets = byThreadId[threadId];
  if (!targets) {
    return EMPTY_THREAD_AGENT_CURSOR_SUMMARY;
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
    return EMPTY_THREAD_AGENT_CURSOR_SUMMARY;
  }
  return {
    active: true,
    needsYou: anyNeedsYou,
    phase: primary.phase,
    label: primary.label ?? null,
    targetId: primary.identity.targetId,
    environmentId: primary.identity.environmentId || null,
  };
}
