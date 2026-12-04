import type { MachineRef, RequestOpened, ThreadCard } from "@goat2/contracts-rs";
import type * as Effect from "effect/Effect";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";
import type { makeGoat2Wire } from "./wire.ts";

export type Goat2Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export interface Goat2SubagentRecord {
  readonly subagentId: string;
  readonly origin: "provider_native" | "app_owned";
  readonly driver: string;
  readonly childThreadId: string | null;
  readonly runId: string | null;
  readonly childActiveRunId?: string | null;
}

export interface Goat2ThreadContext {
  appliedSeq: number;
  cwd: string;
  projectId: string | null;
  openAsks: number;
  followUpMode?: string;
  queuedInputIds: Array<string>;
  checkpointTurns: Map<string, number>;
  subagents: Map<string, Goat2SubagentRecord>;
  openRequests: Map<string, RequestOpened>;
}

export interface Goat2ThreadVisitAck {
  readonly seq: number;
  readonly visitedAt: string | null;
  readonly wokeAt: string | null;
  readonly suppressCurrentWake?: {
    readonly afterSeq: number;
    readonly previousWakeAt: string | null;
  };
}

interface WireRegistry {
  readonly threads: Map<string, Goat2ThreadContext>;
  readonly projectRoots: Map<string, string>;
  readonly attachmentThreads: Map<string, string>;
  readonly cards: Map<string, ThreadCard>;
  readonly visits: Map<string, Goat2ThreadVisitAck>;
  readonly childCardListeners: Map<string, Set<() => void>>;
  readonly visitListeners: Set<(cardKey: string) => void>;
}

const wireRegistries = new WeakMap<Goat2Wire, WireRegistry>();

function registryFor(wire: Goat2Wire): WireRegistry {
  let reg = wireRegistries.get(wire);
  if (reg === undefined) {
    reg = {
      threads: new Map(),
      projectRoots: new Map(),
      attachmentThreads: new Map(),
      cards: new Map(),
      visits: new Map(),
      childCardListeners: new Map(),
      visitListeners: new Set(),
    };
    wireRegistries.set(wire, reg);
  }
  return reg;
}

const cardRegistryKey = (threadId: string, machine?: MachineRef | null): string =>
  machine ? `${machine.nodeId}\0${threadId}` : threadId;

function resolveCardRegistryKey(threadId: string): string {
  const remote = decodeRemoteMachineThreadId(threadId);
  return remote ? `${remote.nodeId}\0${remote.threadId}` : threadId;
}

function parseTimestampMs(value: string | null | undefined): number | null {
  if (typeof value !== "string") return null;
  const parsed = Date.parse(value);
  return Number.isNaN(parsed) ? null : parsed;
}

function laterIsoTimestamp(a: string | null | undefined, b: string | null | undefined): string | null {
  const aMs = parseTimestampMs(a);
  const bMs = parseTimestampMs(b);
  if (aMs === null) return bMs === null ? null : (b ?? null);
  if (bMs === null) return a ?? null;
  return bMs > aMs ? (b ?? null) : (a ?? null);
}

function isRemoteDelegatedChild(card: ThreadCard): boolean {
  if (card.parent !== null) return false;
  const launcher = card.launchedBy;
  if (!launcher || launcher.via !== "delegate_task" || !launcher.threadId) return false;
  return launcher.kind === undefined || launcher.kind === null || launcher.kind === "launch";
}

function parentKeysForCard(card: ThreadCard): ReadonlyArray<string> {
  if (card.parent?.threadId) {
    return [
      card.machine
        ? encodeRemoteMachineThreadId(card.machine.nodeId, card.parent.threadId)
        : card.parent.threadId,
    ];
  }
  if (isRemoteDelegatedChild(card) && card.launchedBy?.threadId) {
    const keys = [card.launchedBy.threadId];
    if (card.launchedBy.environmentId) {
      keys.push(encodeRemoteMachineThreadId(card.launchedBy.environmentId, card.launchedBy.threadId));
    }
    return keys;
  }
  return [];
}

function childCardViewEqual(a: ThreadCard | undefined, b: ThreadCard | undefined): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.id === b.id &&
    a.title === b.title &&
    a.status === b.status &&
    a.activeRunId === b.activeRunId &&
    a.activeRunStartedAt === b.activeRunStartedAt &&
    a.latestRunCompletedAt === b.latestRunCompletedAt &&
    a.latestRunOutcome === b.latestRunOutcome &&
    a.latestAnswerExcerpt === b.latestAnswerExcerpt &&
    a.archivedAt === b.archivedAt &&
    Boolean(a.fenced) === Boolean(b.fenced) &&
    a.needsYou?.kind === b.needsYou?.kind &&
    a.openAsks === b.openAsks &&
    a.engine.providerInstanceId === b.engine.providerInstanceId &&
    a.engine.modelSelection.model === b.engine.modelSelection.model &&
    a.parent?.threadId === b.parent?.threadId &&
    a.launchedBy?.threadId === b.launchedBy?.threadId &&
    a.machine?.nodeId === b.machine?.nodeId
  );
}

function notifyChildCardListeners(reg: WireRegistry, parentKeys: Iterable<string>): void {
  const notified = new Set<() => void>();
  for (const parentKey of parentKeys) {
    const listeners = reg.childCardListeners.get(parentKey);
    if (!listeners) continue;
    for (const listener of listeners) {
      if (notified.has(listener)) continue;
      notified.add(listener);
      listener();
    }
  }
}

export function recordGoat2ThreadCard(wire: Goat2Wire, card: ThreadCard): void {
  const reg = registryFor(wire);
  const key = cardRegistryKey(card.id, card.machine);
  const previous = reg.cards.get(key);
  reg.cards.set(key, card);
  if (card.snoozedUntil != null) {
    const existingVisit = reg.visits.get(key);
    if (
      existingVisit?.suppressCurrentWake &&
      card.appliedSeq > existingVisit.suppressCurrentWake.afterSeq
    ) {
      reg.visits.set(key, {
        seq: existingVisit.seq,
        visitedAt: existingVisit.visitedAt,
        wokeAt: existingVisit.wokeAt,
      });
    }
  }
  if (childCardViewEqual(previous, card)) return;
  const parents = new Set<string>(parentKeysForCard(card));
  if (previous) {
    for (const parentKey of parentKeysForCard(previous)) parents.add(parentKey);
  }
  if (parents.size > 0) notifyChildCardListeners(reg, parents);
}

export function removeGoat2ThreadCard(
  wire: Goat2Wire,
  threadId: string,
  machine?: MachineRef | null,
): void {
  const reg = wireRegistries.get(wire);
  if (!reg) return;
  const key = cardRegistryKey(threadId, machine);
  const previous = reg.cards.get(key);
  if (!previous) return;
  reg.cards.delete(key);
  reg.visits.delete(key);
  const parents = parentKeysForCard(previous);
  if (parents.length > 0) notifyChildCardListeners(reg, parents);
}

export function clearGoat2ThreadCards(wire: Goat2Wire): void {
  const reg = wireRegistries.get(wire);
  if (!reg || reg.cards.size === 0) return;
  const parents = new Set<string>();
  for (const card of reg.cards.values()) {
    for (const parentKey of parentKeysForCard(card)) parents.add(parentKey);
  }
  reg.cards.clear();
  reg.visits.clear();
  if (parents.size > 0) notifyChildCardListeners(reg, parents);
}

export function getGoat2ChildCards(wire: Goat2Wire, parentThreadId: string): ReadonlyArray<ThreadCard> {
  const reg = wireRegistries.get(wire);
  if (!reg || reg.cards.size === 0) return [];
  const remote = decodeRemoteMachineThreadId(parentThreadId);
  const rawParentId = remote ? remote.threadId : parentThreadId;
  const parentNodeId = remote ? remote.nodeId : null;
  const result: Array<ThreadCard> = [];
  for (const card of reg.cards.values()) {
    if (card.parent?.threadId === rawParentId && (card.machine?.nodeId ?? null) === parentNodeId) {
      result.push(card);
      continue;
    }
    if (
      isRemoteDelegatedChild(card) &&
      card.launchedBy?.threadId === rawParentId &&
      (!remote || card.launchedBy.environmentId === remote.nodeId) &&
      !(!card.machine && card.id === rawParentId)
    ) {
      result.push(card);
    }
  }
  return result;
}

export function onGoat2ChildCardsChange(
  wire: Goat2Wire,
  parentThreadId: string,
  listener: () => void,
): () => void {
  const reg = registryFor(wire);
  let listeners = reg.childCardListeners.get(parentThreadId);
  if (listeners === undefined) {
    listeners = new Set();
    reg.childCardListeners.set(parentThreadId, listeners);
  }
  listeners.add(listener);
  return () => {
    const current = wireRegistries.get(wire)?.childCardListeners.get(parentThreadId);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) {
      wireRegistries.get(wire)?.childCardListeners.delete(parentThreadId);
    }
  };
}

function threadEntryFor(wire: Goat2Wire, threadId: string): Goat2ThreadContext {
  const reg = registryFor(wire);
  let entry = reg.threads.get(threadId);
  if (entry === undefined) {
    entry = {
      appliedSeq: 0,
      cwd: "",
      projectId: null,
      openAsks: 0,
      queuedInputIds: [],
      checkpointTurns: new Map(),
      subagents: new Map(),
      openRequests: new Map(),
    };
    reg.threads.set(threadId, entry);
  }
  return entry;
}

export function recordGoat2ThreadCardMeta(
  wire: Goat2Wire,
  input: {
    readonly threadId: string;
    readonly appliedSeq: number;
    readonly cwd: string;
    readonly projectId: string | null;
    readonly openAsks?: number;
    readonly followUpMode?: string;
  },
): void {
  const entry = threadEntryFor(wire, input.threadId);
  if (input.appliedSeq > entry.appliedSeq) entry.appliedSeq = input.appliedSeq;
  if (input.cwd.trim().length > 0) entry.cwd = input.cwd;
  entry.projectId = input.projectId;
  if (input.openAsks !== undefined) entry.openAsks = input.openAsks;
  if (input.followUpMode !== undefined) entry.followUpMode = input.followUpMode;
}

export function getGoat2ThreadFollowUpMode(wire: Goat2Wire, threadId: string): string | undefined {
  return wireRegistries.get(wire)?.threads.get(threadId)?.followUpMode;
}

export function removeGoat2ThreadMeta(wire: Goat2Wire, threadId: string): void {
  registryFor(wire).threads.delete(threadId);
}

export function recordGoat2ThreadSeq(wire: Goat2Wire, threadId: string, seq: number): void {
  const entry = threadEntryFor(wire, threadId);
  if (seq > entry.appliedSeq) entry.appliedSeq = seq;
}

export function getGoat2ThreadSeq(wire: Goat2Wire, threadId: string): number | undefined {
  const reg = wireRegistries.get(wire);
  if (!reg) return undefined;
  const threadSeq = reg.threads.get(threadId)?.appliedSeq ?? 0;
  const remote = decodeRemoteMachineThreadId(threadId);
  const remoteCardSeq =
    remote !== null
      ? (reg.cards.get(cardRegistryKey(remote.threadId, { nodeId: remote.nodeId, name: remote.nodeId }))?.appliedSeq ?? 0)
      : 0;
  const seq = Math.max(threadSeq, remoteCardSeq);
  return seq > 0 ? seq : undefined;
}

export function recordGoat2ThreadQueue(
  wire: Goat2Wire,
  threadId: string,
  queuedInputIds: ReadonlyArray<string>,
): void {
  threadEntryFor(wire, threadId).queuedInputIds = [...queuedInputIds];
}

export function getGoat2ThreadQueue(wire: Goat2Wire, threadId: string): ReadonlyArray<string> {
  return wireRegistries.get(wire)?.threads.get(threadId)?.queuedInputIds ?? [];
}

export function recordGoat2CheckpointTurn(
  wire: Goat2Wire,
  threadId: string,
  checkpointId: string,
  turn: number,
): void {
  threadEntryFor(wire, threadId).checkpointTurns.set(checkpointId, turn);
}

export function getGoat2CheckpointTurn(
  wire: Goat2Wire,
  threadId: string,
  checkpointId: string,
): number | undefined {
  return wireRegistries.get(wire)?.threads.get(threadId)?.checkpointTurns.get(checkpointId);
}

export function recordGoat2Subagent(
  wire: Goat2Wire,
  threadId: string,
  record: Goat2SubagentRecord,
): void {
  threadEntryFor(wire, threadId).subagents.set(record.subagentId, record);
}

export function getGoat2Subagent(
  wire: Goat2Wire,
  threadId: string,
  subagentId: string,
): Goat2SubagentRecord | undefined {
  return wireRegistries.get(wire)?.threads.get(threadId)?.subagents.get(subagentId);
}

export function recordGoat2OpenRequest(
  wire: Goat2Wire,
  threadId: string,
  request: RequestOpened,
): void {
  threadEntryFor(wire, threadId).openRequests.set(request.requestId, request);
}

export function clearGoat2OpenRequest(
  wire: Goat2Wire,
  threadId: string,
  requestId: string,
): void {
  wireRegistries.get(wire)?.threads.get(threadId)?.openRequests.delete(requestId);
}

export function getGoat2OpenRequest(
  wire: Goat2Wire,
  threadId: string,
  requestId: string,
): RequestOpened | undefined {
  return wireRegistries.get(wire)?.threads.get(threadId)?.openRequests.get(requestId);
}

export function recordGoat2ProjectRoot(
  wire: Goat2Wire,
  projectId: string,
  workspaceRoot: string,
): void {
  if (workspaceRoot.trim().length > 0) {
    registryFor(wire).projectRoots.set(projectId, workspaceRoot);
  }
}

export function removeGoat2ProjectRoot(wire: Goat2Wire, projectId: string): void {
  wireRegistries.get(wire)?.projectRoots.delete(projectId);
}

export function getGoat2ProjectRoot(wire: Goat2Wire, projectId: string): string | undefined {
  const explicit = wireRegistries.get(wire)?.projectRoots.get(projectId);
  if (explicit !== undefined) return explicit;
  if (projectId.startsWith("goat2-folder:")) {
    const rest = projectId.slice("goat2-folder:".length).trim();
    return rest.length > 0 ? rest : undefined;
  }
  return undefined;
}

export function listGoat2ProjectRoots(
  wire: Goat2Wire,
): ReadonlyArray<{ readonly projectId: string; readonly workspaceRoot: string }> {
  const roots = wireRegistries.get(wire)?.projectRoots;
  if (!roots) return [];
  return Array.from(roots.entries(), ([projectId, workspaceRoot]) => ({
    projectId,
    workspaceRoot,
  }));
}

export function getGoat2ThreadCwd(wire: Goat2Wire, threadId: string): string | undefined {
  const entry = wireRegistries.get(wire)?.threads.get(threadId);
  if (!entry) return undefined;
  if (entry.cwd.trim().length > 0) return entry.cwd;
  if (entry.projectId !== null) return getGoat2ProjectRoot(wire, entry.projectId);
  return undefined;
}

export function getGoat2ThreadProjectId(wire: Goat2Wire, threadId: string): string | undefined {
  const entry = wireRegistries.get(wire)?.threads.get(threadId);
  if (!entry) return undefined;
  if (entry.projectId !== null && entry.projectId.trim().length > 0) {
    return entry.projectId.trim();
  }
  if (entry.cwd.trim().length > 0) {
    return `goat2-folder:${entry.cwd.trim()}`;
  }
  return undefined;
}

export function findGoat2ThreadIdByCwd(wire: Goat2Wire, cwd: string): string | undefined {
  const normalized = cwd.trim();
  if (normalized.length === 0) return undefined;
  const reg = wireRegistries.get(wire);
  if (!reg) return undefined;
  for (const [threadId, entry] of reg.threads) {
    if (entry.cwd === normalized) return threadId;
  }
  return undefined;
}

export function getGoat2ThreadOpenAsks(wire: Goat2Wire, threadId: string): number {
  return wireRegistries.get(wire)?.threads.get(threadId)?.openAsks ?? 0;
}

export function getGoat2KnownThreadIds(wire: Goat2Wire): ReadonlyArray<string> {
  const reg = wireRegistries.get(wire);
  return reg ? [...reg.threads.keys()] : [];
}

export function recordGoat2AttachmentThread(
  wire: Goat2Wire,
  attachmentId: string,
  threadId: string,
): void {
  if (attachmentId.trim().length > 0 && threadId.trim().length > 0) {
    registryFor(wire).attachmentThreads.set(attachmentId, threadId);
  }
}

export function getGoat2AttachmentThread(wire: Goat2Wire, attachmentId: string): string | undefined {
  return wireRegistries.get(wire)?.attachmentThreads.get(attachmentId);
}

/**
 * Resolve an active host-card snooze wake timestamp if present (null while actively snoozed in the
 * future or superseded by a synchronous pin).
 */
function cardActiveWakeAt(card: ThreadCard, visitedAt: string | null): string | null {
  if (card.snoozedUntil != null) {
    const untilMs = parseTimestampMs(card.snoozedUntil);
    const visitedMs = parseTimestampMs(visitedAt);
    return untilMs !== null && visitedMs !== null && untilMs <= visitedMs
      ? card.snoozedUntil
      : null;
  }
  const lastWakeMs = parseTimestampMs(card.lastSnoozeWakeAt);
  if (lastWakeMs === null) return null;
  const pinnedMs = parseTimestampMs(card.pinnedAt);
  if (pinnedMs !== null && pinnedMs >= lastWakeMs) return null;
  return card.lastSnoozeWakeAt ?? null;
}

/** Record a host-acknowledged `mark_read` (`thread.visit`) for local or remote thread cards. */
export function recordGoat2ThreadVisit(
  wire: Goat2Wire,
  input: {
    readonly threadId: string;
    readonly seq?: number | undefined;
    readonly visitedAt: string | null;
  },
): void {
  const reg = registryFor(wire);
  const key = resolveCardRegistryKey(input.threadId);
  const card = reg.cards.get(key);
  const existing = reg.visits.get(key);
  const baseSeq =
    input.seq ?? card?.appliedSeq ?? reg.threads.get(input.threadId)?.appliedSeq ?? 0;
  // Remote Read / Mark-all-as-read pass client Date.now(), so advance at least to an already-retired
  // host wake timestamp to remain immune to host-vs-phone clock skew.
  const clockAdjustedVisitedAt =
    card && card.snoozedUntil == null
      ? laterIsoTimestamp(input.visitedAt, card.lastSnoozeWakeAt)
      : input.visitedAt;
  const nextVisitedAt = laterIsoTimestamp(existing?.visitedAt, clockAdjustedVisitedAt);
  const activeWake = card ? cardActiveWakeAt(card, nextVisitedAt) : null;
  const activeWakeMs = parseTimestampMs(activeWake);
  const nextVisitedMs = parseTimestampMs(nextVisitedAt);
  const acknowledgedWake =
    activeWake !== null &&
    activeWakeMs !== null &&
    nextVisitedMs !== null &&
    nextVisitedMs >= activeWakeMs
      ? activeWake
      : (existing?.wokeAt ?? null);
  reg.visits.set(key, {
    seq: Math.max(existing?.seq ?? 0, baseSeq),
    visitedAt: nextVisitedAt,
    wokeAt: acknowledgedWake,
    ...(existing?.suppressCurrentWake !== undefined
      ? { suppressCurrentWake: existing.suppressCurrentWake }
      : {}),
  });
  for (const listener of reg.visitListeners) listener(key);
}

/** Snapshot card metadata before `unsnooze_thread` so its resulting `lastSnoozeWakeAt` is treated as user-initiated. */
export function captureGoat2UnsnoozeBaseline(
  wire: Goat2Wire,
  threadId: string,
): { readonly afterSeq: number; readonly previousWakeAt: string | null } {
  const card = wireRegistries.get(wire)?.cards.get(resolveCardRegistryKey(threadId));
  return {
    afterSeq: card?.appliedSeq ?? 0,
    previousWakeAt: card?.lastSnoozeWakeAt ?? null,
  };
}

/** Mark the host's upcoming `lastSnoozeWakeAt` after a manual `thread.unsnooze` ack as already acknowledged. */
export function recordGoat2ThreadUnsnooze(
  wire: Goat2Wire,
  input: {
    readonly threadId: string;
    readonly afterSeq: number;
    readonly previousWakeAt: string | null;
  },
): void {
  const reg = registryFor(wire);
  const key = resolveCardRegistryKey(input.threadId);
  const card = reg.cards.get(key);
  if (card && card.snoozedUntil != null && card.appliedSeq > input.afterSeq) {
    // A newer snooze already took over before the unsnooze ack returned; leave it untouched.
    return;
  }
  const existing = reg.visits.get(key);
  reg.visits.set(key, {
    seq: existing?.seq ?? card?.appliedSeq ?? 0,
    visitedAt: existing?.visitedAt ?? null,
    wokeAt: existing?.wokeAt ?? null,
    suppressCurrentWake: {
      afterSeq: input.afterSeq,
      previousWakeAt: input.previousWakeAt,
    },
  });
  for (const listener of reg.visitListeners) listener(key);
}

export function getGoat2ThreadVisit(
  wire: Goat2Wire,
  cardKey: string,
): Goat2ThreadVisitAck | undefined {
  return wireRegistries.get(wire)?.visits.get(cardKey);
}

export function onGoat2ThreadVisitChange(
  wire: Goat2Wire,
  listener: (cardKey: string) => void,
): () => void {
  const reg = registryFor(wire);
  reg.visitListeners.add(listener);
  return () => {
    wireRegistries.get(wire)?.visitListeners.delete(listener);
  };
}
