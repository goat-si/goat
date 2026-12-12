import type { MachineRef, RequestOpened, ThreadCard } from "@goat2/contracts-rs";
import type * as Effect from "effect/Effect";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";
import { launcherChange, makeLauncherOwnerIndex, type LauncherOwnerIndex } from "./launcherOwner.ts";
import type { makeGoat2Wire } from "./wire.ts";

export type Goat2Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export interface Goat2SubagentRecord {
  readonly subagentId: string;
  readonly origin: "provider_native" | "app_owned";
  readonly driver: string;
  readonly childThreadId: string | null;
  readonly runId: string | null;
  readonly childActiveRunId?: string | null;
  readonly active?: boolean;
  readonly title?: string | null;
}

export interface Goat2ThreadContext {
  appliedSeq: number;
  cwd: string;
  projectId: string | null;
  providerInstanceId?: string;
  openAsks: number;
  followUpMode?: string;
  queuedInputIds: Array<string>;
  checkpointTurns: Map<string, number>;
  subagents: Map<string, Goat2SubagentRecord>;
  openRequests: Map<string, RequestOpened>;
}

interface WireRegistry {
  readonly threads: Map<string, Goat2ThreadContext>;
  readonly projectRoots: Map<string, string>;
  readonly attachmentThreads: Map<string, string>;
  readonly cards: Map<string, ThreadCard>;
  readonly childCardListeners: Map<string, Set<() => void>>;
  readonly ownCardListeners: Map<string, Set<() => void>>;
  /** Where launchers live, over the cards held (launcherOwner.ts); kept current as cards arrive and leave. */
  launchers: LauncherOwnerIndex | null;
  /** The host's environment id from phone_hello, matching shellMethod.ts launcher ownership resolution. */
  environmentId: string | undefined;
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
      childCardListeners: new Map(),
      ownCardListeners: new Map(),
      launchers: null,
      environmentId: undefined,
    };
    wireRegistries.set(wire, reg);
  }
  return reg;
}

export function recordGoat2EnvironmentId(wire: Goat2Wire, environmentId: string | undefined): void {
  const reg = registryFor(wire);
  const normalized = environmentId?.trim() || undefined;
  if (reg.environmentId === normalized) return;
  reg.environmentId = normalized;
  reg.launchers = null;
}

const cardRegistryKey = (threadId: string, machine?: MachineRef | null): string =>
  machine ? `${machine.nodeId}\0${threadId}` : threadId;

function cardOwnKey(card: ThreadCard): string {
  return card.machine ? encodeRemoteMachineThreadId(card.machine.nodeId, card.id) : card.id;
}

function startHoldEqual(a: ThreadCard["startHold"], b: ThreadCard["startHold"]): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return a.runId === b.runId && a.reason === b.reason && a.nativeTurnId === b.nativeTurnId;
}

function runStopEqual(a: ThreadCard["runStop"], b: ThreadCard["runStop"]): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.runId === b.runId &&
    a.requestedAt === b.requestedAt &&
    a.unresponsiveAt === b.unresponsiveAt &&
    a.background === b.background
  );
}

function isRemoteDelegatedChild(card: ThreadCard): boolean {
  if (card.parent !== null) return false;
  const launcher = card.launchedBy;
  if (!launcher || launcher.via !== "delegate_task" || !launcher.threadId) return false;
  return launcher.kind === undefined || launcher.kind === null || launcher.kind === "launch";
}

/** Cards keyed like the registry (`cardRegistryKey`); a one-off read builds its own. */
export type Goat2CardMap = ReadonlyMap<string, ThreadCard>;

/**
 * The machine holding a delegated card's launcher (launcherOwner.ts; null: this host). A card without a launcher
 * machine is this host's, as older hosts leave it out for their own launches.
 */
function delegatedLauncherOwner(card: ThreadCard, owners: LauncherOwnerIndex): string | null | undefined {
  return card.launchedBy?.environmentId?.trim() ? owners.ownerOf(card.launchedBy, { machine: null }) : null;
}

function launcherOwnersOf(wire: Goat2Wire, reg: WireRegistry): LauncherOwnerIndex {
  return (reg.launchers ??= makeLauncherOwnerIndex(reg.cards.values(), {
    hostNodeId: wire.hostNodeId,
    environmentId: reg.environmentId,
  }));
}

/**
 * A card that arrives or leaves can move remote cards to another launcher (their launcher's machine may come from
 * where its thread is held): readers of every child list they were or are now in read again (launcherOwner.ts
 * launcherChange). Only lists someone reads, so with none open a card arriving costs nothing.
 */
function launcherChangeKeys(reg: WireRegistry, card: ThreadCard): ReadonlyArray<string> {
  if (reg.childCardListeners.size === 0) return [];
  const keys = new Set<string>();
  for (const parent of launcherChange(reg.cards.values(), [card]).parents) {
    const key = parent.nodeId === null ? parent.threadId : encodeRemoteMachineThreadId(parent.nodeId, parent.threadId);
    if ((reg.childCardListeners.get(key)?.size ?? 0) > 0) keys.add(key);
  }
  return [...keys];
}

function parentKeysForCard(
  wire: Goat2Wire,
  reg: WireRegistry,
  card: ThreadCard,
): ReadonlyArray<string> {
  if (card.parent?.threadId) {
    return [
      card.machine
        ? encodeRemoteMachineThreadId(card.machine.nodeId, card.parent.threadId)
        : card.parent.threadId,
    ];
  }
  if (isRemoteDelegatedChild(card) && card.launchedBy?.threadId) {
    const launcherId = card.launchedBy.threadId;
    const owner = delegatedLauncherOwner(card, launcherOwnersOf(wire, reg));
    if (owner === undefined) return [];
    if (owner === null) return !card.machine && card.id === launcherId ? [] : [launcherId];
    return card.machine?.nodeId === owner && card.id === launcherId ? [] : [encodeRemoteMachineThreadId(owner, launcherId)];
  }
  return [];
}

function goalEqual(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return JSON.stringify(a) === JSON.stringify(b);
}

function engineDriverEqual(
  a: NonNullable<ThreadCard["engineRef"]>["driver"] | undefined,
  b: NonNullable<ThreadCard["engineRef"]>["driver"] | undefined,
): boolean {
  if (a === b) return true;
  if (typeof a === "object" && a !== null && typeof b === "object" && b !== null) {
    return a.acpRegistry.agentId === b.acpRegistry.agentId;
  }
  return false;
}

function isRunningChildCard(card: ThreadCard): boolean {
  return !card.fenced && !card.archivedAt && (card.activeRunId != null || card.status === "running");
}

function childCardViewEqual(a: ThreadCard | undefined, b: ThreadCard | undefined): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  const bothRunning = isRunningChildCard(a) && isRunningChildCard(b);
  return (
    a.id === b.id &&
    a.title === b.title &&
    a.status === b.status &&
    a.activeRunId === b.activeRunId &&
    a.activeRunStartedAt === b.activeRunStartedAt &&
    a.latestRunCompletedAt === b.latestRunCompletedAt &&
    a.latestRunOutcome === b.latestRunOutcome &&
    (bothRunning || a.latestAnswerExcerpt === b.latestAnswerExcerpt) &&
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

function ownCardViewEqual(a: ThreadCard | undefined, b: ThreadCard | undefined): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.id === b.id &&
    a.cardSeq === b.cardSeq &&
    a.kind === b.kind &&
    a.botId === b.botId &&
    a.status === b.status &&
    a.activeRunId === b.activeRunId &&
    a.activeRunStartedAt === b.activeRunStartedAt &&
    a.appliedSeq === b.appliedSeq &&
    engineDriverEqual(a.engineRef?.driver, b.engineRef?.driver) &&
    a.engineRef?.id === b.engineRef?.id &&
    Boolean(a.fenced) === Boolean(b.fenced) &&
    a.fenced?.at === b.fenced?.at &&
    a.fenced?.reason === b.fenced?.reason &&
    startHoldEqual(a.startHold, b.startHold) &&
    runStopEqual(a.runStop, b.runStop) &&
    goalEqual(Reflect.get(a, "goal"), Reflect.get(b, "goal"))
  );
}

function notifyListenersForKeys(
  listenerMap: Map<string, Set<() => void>>,
  keys: Iterable<string>,
): void {
  const notified = new Set<() => void>();
  for (const key of keys) {
    const listeners = listenerMap.get(key);
    if (!listeners) continue;
    for (const listener of listeners) {
      if (notified.has(listener)) continue;
      notified.add(listener);
      listener();
    }
  }
}

export function recordGoat2ThreadCards(wire: Goat2Wire, cards: ReadonlyArray<ThreadCard>): void {
  if (cards.length === 0) return;
  const reg = registryFor(wire);
  const changedOwn = new Set<string>();
  const changedParents = new Set<string>();
  for (const card of cards) {
    const key = cardRegistryKey(card.id, card.machine);
    const previous = reg.cards.get(key);
    reg.cards.set(key, card);
    if (!ownCardViewEqual(previous, card)) {
      changedOwn.add(cardOwnKey(card));
    }
    if (previous === undefined) {
      reg.launchers?.add(card);
      for (const childKey of launcherChangeKeys(reg, card)) changedParents.add(childKey);
    }
    if (childCardViewEqual(previous, card)) {
      continue;
    }
    for (const parentKey of parentKeysForCard(wire, reg, card)) changedParents.add(parentKey);
    if (previous) {
      for (const parentKey of parentKeysForCard(wire, reg, previous)) changedParents.add(parentKey);
    }
  }
  if (changedOwn.size > 0) notifyListenersForKeys(reg.ownCardListeners, changedOwn);
  if (changedParents.size > 0) notifyListenersForKeys(reg.childCardListeners, changedParents);
}

export function recordGoat2ThreadCard(wire: Goat2Wire, card: ThreadCard): void {
  recordGoat2ThreadCards(wire, [card]);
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
  reg.launchers?.remove(previous);
  notifyListenersForKeys(reg.ownCardListeners, [cardOwnKey(previous)]);
  const parents = new Set<string>([...parentKeysForCard(wire, reg, previous), ...launcherChangeKeys(reg, previous)]);
  if (parents.size > 0) notifyListenersForKeys(reg.childCardListeners, parents);
}

export function clearGoat2ThreadCards(wire: Goat2Wire): void {
  const reg = wireRegistries.get(wire);
  if (!reg || reg.cards.size === 0) return;
  const parents = new Set<string>();
  const ownKeys = new Set<string>();
  for (const card of reg.cards.values()) {
    ownKeys.add(cardOwnKey(card));
    for (const parentKey of parentKeysForCard(wire, reg, card)) parents.add(parentKey);
  }
  reg.cards.clear();
  reg.launchers = null;
  if (ownKeys.size > 0) notifyListenersForKeys(reg.ownCardListeners, ownKeys);
  if (parents.size > 0) notifyListenersForKeys(reg.childCardListeners, parents);
}

export function getGoat2ThreadCard(wire: Goat2Wire, threadId: string): ThreadCard | undefined {
  const reg = wireRegistries.get(wire);
  if (!reg) return undefined;
  const remote = decodeRemoteMachineThreadId(threadId);
  return reg.cards.get(
    remote ? cardRegistryKey(remote.threadId, { nodeId: remote.nodeId, name: remote.nodeId }) : threadId,
  );
}

export function onGoat2ThreadCardChange(
  wire: Goat2Wire,
  threadId: string,
  listener: () => void,
): () => void {
  const reg = registryFor(wire);
  let listeners = reg.ownCardListeners.get(threadId);
  if (listeners === undefined) {
    listeners = new Set();
    reg.ownCardListeners.set(threadId, listeners);
  }
  listeners.add(listener);
  return () => {
    const current = wireRegistries.get(wire)?.ownCardListeners.get(threadId);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) {
      wireRegistries.get(wire)?.ownCardListeners.delete(threadId);
    }
  };
}

export function getGoat2ChildCards(wire: Goat2Wire, parentThreadId: string): ReadonlyArray<ThreadCard> {
  const reg = wireRegistries.get(wire);
  if (!reg || reg.cards.size === 0) return [];
  return selectGoat2ChildCards(reg.cards, parentThreadId, wire.hostNodeId, reg.environmentId);
}

/** `getGoat2ChildCards` over any card map, such as one a single read collected. */
export function selectGoat2ChildCards(
  cards: Goat2CardMap,
  parentThreadId: string,
  hostNodeId: string | undefined,
  environmentId?: string,
): ReadonlyArray<ThreadCard> {
  const remote = decodeRemoteMachineThreadId(parentThreadId);
  const rawParentId = remote ? remote.threadId : parentThreadId;
  const parentNodeId = remote ? remote.nodeId : null;
  const owners = makeLauncherOwnerIndex(cards.values(), { hostNodeId, environmentId });
  const result: Array<ThreadCard> = [];
  for (const card of cards.values()) {
    if (card.parent?.threadId === rawParentId && (card.machine?.nodeId ?? null) === parentNodeId) {
      result.push(card);
      continue;
    }
    if (
      isRemoteDelegatedChild(card) &&
      card.launchedBy?.threadId === rawParentId &&
      delegatedLauncherOwner(card, owners) === parentNodeId &&
      !((card.machine?.nodeId ?? null) === parentNodeId && card.id === rawParentId)
    ) {
      result.push(card);
    }
  }
  return result;
}

/** The registry's card map; empty until a cards subscription recorded a card. */
export function getGoat2CardMap(wire: Goat2Wire): Goat2CardMap {
  return wireRegistries.get(wire)?.cards ?? new Map();
}

/** The registry key a card is stored under, for maps built like the registry. */
export function goat2CardKey(threadId: string, machine?: MachineRef | null): string {
  return cardRegistryKey(threadId, machine);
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
    readonly providerInstanceId?: string;
    readonly openAsks?: number;
    readonly followUpMode?: string;
  },
): void {
  const entry = threadEntryFor(wire, input.threadId);
  if (input.appliedSeq > entry.appliedSeq) entry.appliedSeq = input.appliedSeq;
  if (input.cwd.trim().length > 0) entry.cwd = input.cwd;
  entry.projectId = input.projectId;
  if (input.providerInstanceId !== undefined) entry.providerInstanceId = input.providerInstanceId;
  if (input.openAsks !== undefined) entry.openAsks = input.openAsks;
  if (input.followUpMode !== undefined) entry.followUpMode = input.followUpMode;
}

export function getGoat2ThreadProviderInstanceId(wire: Goat2Wire, threadId: string): string | undefined {
  return wireRegistries.get(wire)?.threads.get(threadId)?.providerInstanceId;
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

export function getGoat2Subagents(
  wire: Goat2Wire,
  threadId: string,
): ReadonlyArray<Goat2SubagentRecord> {
  const map = wireRegistries.get(wire)?.threads.get(threadId)?.subagents;
  return map ? Array.from(map.values()) : [];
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

/** The card last recorded for a thread on this machine, or on machine `nodeId`. */
export function getGoat2RecordedCard(wire: Goat2Wire, threadId: string, nodeId?: string | null): ThreadCard | undefined {
  const key = nodeId ? `${nodeId}\0${threadId}` : threadId;
  return wireRegistries.get(wire)?.cards.get(key);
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
    if (entry.cwd === normalized && decodeRemoteMachineThreadId(threadId) === null) return threadId;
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
