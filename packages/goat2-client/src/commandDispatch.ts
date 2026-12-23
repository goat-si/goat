// Command dispatch core (Part 3 Wave 6A, from the web host client's commands.ts): where a thread-scoped command goes
// (its raw id and machine), which commands a client refuses before sending, how long it waits for each, which outbox
// entries may go out now, and how a thread view subscribes. The caller sends, times and traces.
import { remoteThreadOp, remoteThreadOpRefusal } from "@goat2/contracts-rs";
import type { ClientFrame, CommandError, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { REMOTE_MACHINE_UNAVAILABLE, type CommandOptions, type TerminalWatch, type WorkspaceFileScope } from "./clientSharedTypes.ts";
import { emptyThread, type HostState, type ThreadView } from "./hostStore.ts";
import type { RemoteHostCapabilities } from "./remoteCaps.ts";
import type { ThreadTarget } from "./threadCommands.ts";
import { findThreadCard, threadKey, threadKeyParts } from "./threadIdentity.ts";

type Cards = Readonly<Record<string, ThreadCard>>;
/** A thread or machine scope with the thread resolved (either part may be absent). */
export type OptionalThreadScope = { readonly threadId?: string; readonly machine?: MachineRef };

/** Resolves a thread key (raw id or a machine-scoped threadKey) to the card's raw id and, for a remote thread, its
 * machine. An explicit machine wins; a local card with the same raw id wins over a remote one (findThreadCard). */
export function resolveThreadTarget(cards: Cards, threadId: string, explicitMachine?: MachineRef): ThreadTarget {
  const parts = threadKeyParts(threadId);
  if (parts) {
    const card = cards[threadId];
    const machine = explicitMachine ?? card?.machine ?? { nodeId: parts.nodeId, name: parts.nodeId };
    return { threadId: card?.id ?? parts.threadId, machine };
  }
  const card = findThreadCard(cards, threadId);
  const machine = explicitMachine ?? card?.machine;
  return { threadId: card?.id ?? threadId, ...(machine ? { machine } : {}) };
}

export function resolveOptionalThreadScope(cards: Cards, scope?: WorkspaceFileScope | null): OptionalThreadScope | null {
  if (!scope) return null;
  if (scope.threadId) return resolveThreadTarget(cards, scope.threadId, scope.machine);
  return scope.machine ? { machine: scope.machine } : null;
}

/** The threadId/machine fields of a panel frame (Git, pull requests): a thread resolved to its machine, or a machine. */
export function panelThreadFields(cards: Cards, threadId?: string, machine?: MachineRef): OptionalThreadScope {
  if (threadId) return resolveThreadTarget(cards, threadId, machine);
  return machine ? { machine } : {};
}

/** Machine-scoped map key for terminal bookkeeping so `t1` on local and remote hosts never collide. */
export function terminalScopeKey(terminalId: string, machine?: MachineRef): string {
  return `${machine?.nodeId ?? "local"}\u0000${terminalId}`;
}

/** Where a terminal lives: the explicit scope's machine, the machine recorded when it opened, or an open watch's scope. */
export function resolveTerminalScope(
  cards: Cards,
  terminalId: string,
  explicit: WorkspaceFileScope | undefined,
  recorded: ReadonlyMap<string, ThreadTarget>,
  watches: Iterable<TerminalWatch>,
): OptionalThreadScope {
  const fromExplicit = resolveOptionalThreadScope(cards, explicit);
  if (fromExplicit !== null) return fromExplicit.machine ? fromExplicit : {};
  const directTracked = recorded.get(terminalId);
  if (directTracked?.machine) return directTracked;
  const suffix = `\u0000${terminalId}`;
  let uniqueTracked: ThreadTarget | undefined;
  for (const [key, target] of recorded) {
    if (!key.endsWith(suffix) || !target.machine) continue;
    if (uniqueTracked && uniqueTracked.machine?.nodeId !== target.machine.nodeId) {
      uniqueTracked = undefined;
      break;
    }
    uniqueTracked = target;
  }
  if (uniqueTracked?.machine) return uniqueTracked;
  let uniqueWatch: OptionalThreadScope | undefined;
  for (const watch of watches) {
    if (watch.terminalId === terminalId && watch.scope) {
      const fromWatch = resolveOptionalThreadScope(cards, watch.scope);
      if (!fromWatch?.machine) continue;
      if (uniqueWatch?.machine && uniqueWatch.machine.nodeId !== fromWatch.machine.nodeId) {
        uniqueWatch = undefined;
        break;
      }
      uniqueWatch = fromWatch;
    }
  }
  if (uniqueWatch?.machine) return uniqueWatch;
  return {};
}

/** The scope fields of a workspace frame (lane P3-F): a remote scope always names threadId (when known) and machine; a
 * local one names threadId only on a host that takes a thread scope for files (threadScope). */
export function workspaceScope(cards: Cards, scope: WorkspaceFileScope | undefined, threadScope: boolean): { threadId?: string; machine?: MachineRef } {
  const resolved = resolveOptionalThreadScope(cards, scope);
  if (!resolved) return {};
  if (resolved.machine) return { ...(resolved.threadId ? { threadId: resolved.threadId } : {}), machine: resolved.machine };
  return threadScope && resolved.threadId ? { threadId: resolved.threadId } : {};
}

export interface CommandPlanContext {
  /** The cards commands resolve against (unpublished cards of a frame batch in flight count too). */
  readonly cards: Cards;
  /** The host_status remote* flags REMOTE_THREAD_OPS reads; undefined before a status. */
  readonly remoteCaps: RemoteHostCapabilities | undefined;
  /** host_status.remoteDeleteArchive; null before a status. */
  readonly remoteDeleteArchiveSupported: boolean | null;
  readonly commandTimeoutMs: number;
  readonly defaultCommandTimeoutMs: number;
}

/** A command the client sends (its body scoped to the thread's machine, whether it waits while connected, whether a
 * timeout reads as a retryable read error, and its bound) or refuses with error. */
export type CommandPlan<T> =
  | { readonly ok: false; readonly error: CommandError }
  | { readonly ok: true; readonly body: T; readonly retain: boolean; readonly readOnly: boolean; readonly timeoutMs: number };

const preconditionFailed = (reason: string, message: string): CommandError => ({ code: "failed_precondition", reason, message, retryable: false });
/** Commands that stay pending while connected: their answer may take long and must never be dropped. */
const RETAINED_COMMANDS: ReadonlySet<string> = new Set(["fork_thread", "start_thread", "git_run_action", "remove_worktree", "clean_worktree_build_artifacts", "delete_thread", "rewind_branch", "switch_branch"]);
/** Reads that also go through the generic command path (the thread details panel). */
const READ_ONLY_COMMANDS: ReadonlySet<string> = new Set(["list_computer_use_apps", "memory_turn_receipt"]);

/**
 * The command path after the remote capability gates: merge-back and memory receipts stay on one machine, a thread
 * command the host does not forward for another machine is refused (REMOTE_THREAD_OPS), delete/archive of a remote
 * thread needs remoteDeleteArchive, and a forwarded command leaves with the thread's own id and machine.
 */
export function planCommand<T extends { readonly type: string }>(input: T, ctx: CommandPlanContext, options?: CommandOptions): CommandPlan<T> {
  let body = input;
  const fields = body as unknown as { readonly threadId: string; readonly machine?: MachineRef; readonly targetThreadId: string };
  if (body.type === "merge_back") {
    const source = resolveThreadTarget(ctx.cards, fields.threadId, fields.machine);
    const sourceKey = threadKeyParts(fields.threadId);
    const targetKey = threadKeyParts(fields.targetThreadId);
    if ((sourceKey && sourceKey.nodeId !== source.machine?.nodeId) || (targetKey && targetKey.nodeId !== source.machine?.nodeId)) {
      return { ok: false, error: preconditionFailed("cross_machine_merge", "Merge-back requires the fork and its origin to be on the same machine.") };
    }
    // A raw targetThreadId is relative to the fork owner. The owner checks its lineage.
    body = { ...body, ...source, targetThreadId: targetKey?.threadId ?? fields.targetThreadId };
  } else if (body.type === "memory_turn_receipt") {
    const source = threadKeyParts(fields.threadId);
    if (source && fields.machine && source.nodeId !== fields.machine.nodeId) {
      return { ok: false, error: preconditionFailed("conflicting_machine", "The memory receipt must be read from its thread’s machine.") };
    }
    body = { ...body, ...resolveThreadTarget(ctx.cards, fields.threadId, fields.machine) };
  }
  const refused = remoteThreadOpBlock(body, ctx);
  if (refused) return { ok: false, error: refused };
  const deleteArchive = scopeRemoteDeleteArchive(body, ctx);
  if ("error" in deleteArchive) return { ok: false, error: deleteArchive.error };
  body = scopeRemoteThreadBody(deleteArchive.body, ctx);
  const timeoutMs = options?.timeoutMs !== undefined && ctx.commandTimeoutMs === ctx.defaultCommandTimeoutMs ? options.timeoutMs : ctx.commandTimeoutMs;
  return {
    ok: true,
    body,
    retain: options?.retainWhileConnected === true || RETAINED_COMMANDS.has(body.type),
    readOnly: options?.readOnly === true || READ_ONLY_COMMANDS.has(body.type),
    timeoutMs,
  };
}

/** A thread-scoped command the host does not forward, for a thread on another machine: refused with its reason before
 * it reaches this host, which does not have the thread (or has a local one with the same id). */
function remoteThreadOpBlock(body: { readonly type: string }, ctx: CommandPlanContext): CommandError | null {
  const threadId = (body as { threadId?: unknown }).threadId;
  if (typeof threadId !== "string") return null;
  const op = remoteThreadOp(body.type, ctx.remoteCaps);
  if (op?.remote !== "unsupported") return null;
  const { machine } = resolveThreadTarget(ctx.cards, threadId, (body as { machine?: MachineRef }).machine);
  if (!machine) return null;
  return { code: "failed_precondition", reason: "remote_unsupported", message: remoteThreadOpRefusal(op, machine.name || machine.nodeId), retryable: false };
}

/** A frame the host forwards (REMOTE_THREAD_OPS owner) leaves with the thread's own id and machine. An explicit machine is
 * kept, and a thread key beside it still becomes the thread's id: the owner does not know the key. A key that names
 * another machine stays as it is, so the owner refuses it instead of acting on its own thread with the same id. */
function scopeRemoteThreadBody<T extends { readonly type: string }>(body: T, ctx: CommandPlanContext): T {
  const threadId = (body as { threadId?: unknown }).threadId;
  if (typeof threadId !== "string" || remoteThreadOp(body.type, ctx.remoteCaps)?.remote !== "owner") return body;
  const explicit = (body as { machine?: MachineRef | null }).machine;
  if (explicit) {
    const key = threadKeyParts(threadId);
    return key?.nodeId === explicit.nodeId ? { ...body, threadId: key.threadId } : body;
  }
  const target = resolveThreadTarget(ctx.cards, threadId);
  return target.machine ? { ...body, threadId: target.threadId, machine: target.machine } : body;
}

function scopeRemoteDeleteArchive<T extends { readonly type: string }>(body: T, ctx: CommandPlanContext): { readonly body: T } | { readonly error: CommandError } {
  if (body.type !== "delete_thread" && body.type !== "archive_thread") return { body };
  const frame = body as unknown as { readonly threadId: string; readonly machine?: MachineRef };
  const target = resolveThreadTarget(ctx.cards, frame.threadId, frame.machine);
  if (!target.machine) return { body };
  if (ctx.remoteDeleteArchiveSupported !== true) {
    const name = target.machine.name || target.machine.nodeId;
    return { error: preconditionFailed("remote_outdated", `Update the GOAT 2 host this app is connected to before deleting or archiving threads on ${name}.`) };
  }
  return { body: { ...body, threadId: target.threadId, machine: target.machine } };
}

export interface OutboxSendTargetInput {
  /** The entry's thread (resolveTarget), null while unknown. */
  readonly threadId: string | null;
  /** The entry's machine, when it names one. */
  readonly machine?: MachineRef | undefined;
  /** Reconnect is resubscribing watched threads: nothing goes out ahead of them. */
  readonly resubscribing: boolean;
  readonly state: Pick<HostState, "cards" | "threads" | "cardsCaughtUp" | "machinesReplaying">;
  readonly watched: { has(key: string): boolean };
  /** Watched local threads known unfenced when the card replay began. */
  readonly replayKnownUnfenced: ReadonlySet<string>;
}

/** Where an outbox entry can go now (its thread, or null while it waits) and the target_fence trace fields. A fenced
 * thread waits (lane C C5-3), as does a remote thread whose machine replays its cards. While cards replay, only a
 * watched, subscribed local thread known unfenced before the replay takes input. */
export function outboxSendTarget(input: OutboxSendTargetInput): { readonly threadId: string | null; readonly targetResolved: boolean; readonly targetFenced: boolean } {
  const { threadId, state } = input;
  if (threadId === null || input.resubscribing) return { threadId: null, targetResolved: threadId !== null, targetFenced: false };
  const key = input.machine ? threadKey(threadId, input.machine) : threadId;
  const card = state.cards[key];
  const fenced = Boolean(card?.fenced);
  const wait = { threadId: null, targetResolved: true, targetFenced: fenced };
  if (fenced) return wait;
  const remote = input.machine?.nodeId ?? threadKeyParts(key)?.nodeId ?? card?.machine?.nodeId;
  if (remote && state.machinesReplaying?.includes(remote)) return wait;
  if (!state.cardsCaughtUp) {
    const view = state.threads[key];
    if (remote || !input.watched.has(key) || !view?.subId || view.subscriptionError || !input.replayKnownUnfenced.has(key)) return wait;
  }
  return { threadId, targetResolved: true, targetFenced: false };
}

/** Records which watched local threads are known unfenced in cards (a card replay starts from them). */
export function rememberUnfencedWatched(watched: Iterable<string>, cards: Cards, known: Set<string>): void {
  for (const key of watched) {
    const card = cards[key];
    if (card && !card.machine && !card.fenced) known.add(key);
    else known.delete(key);
  }
}

export type SubscribeThreadFrame = Extract<ClientFrame, { type: "subscribe_thread" }>;

/**
 * How a thread view subscribes: a finished thread without a question, or a fork whose inherited history is not loaded,
 * starts over without its cursor; a remote thread whose card has no machine yet waits (subscriptionError). resumed is
 * the subId when the subscribe carries a cursor (its thread_caught_up checks the replay rule). keep: the view resumes from
 * its cursor as it stands (a remote view retried after its machine was unreachable keeps its lines on screen).
 */
export function planThreadSubscribe(view: ThreadView, cards: Cards, options?: { readonly keep?: boolean; readonly owner?: MachineRef }): { readonly view: ThreadView; readonly resumed: string | null; readonly frame: SubscribeThreadFrame | null } {
  if (!view.subId) return { view, resumed: null, frame: null };
  const card = cards[view.threadId];
  const finished = card !== undefined && !card.activeRunId && card.latestRunOutcome != null;
  const questionless = view.lines.length > 0 && !view.lines.some((line) => line.type === "input.accepted");
  const fresh = options?.keep !== true && view.cursor !== null && ((finished && questionless) || (card?.forkedFrom != null && view.inherited === undefined));
  const base = fresh ? { ...emptyThread(view.threadId, view.subId), resetCount: view.resetCount + 1 } : view;
  const next: ThreadView = options?.keep !== true && card?.forkedFrom && base.inherited === undefined ? { ...base, inheritedStatus: "loading" } : base;
  const resumed = next.cursor ? view.subId : null;
  const parts = threadKeyParts(next.threadId);
  // A verified roster can name the owner before a cold card has replayed.
  // Only that exact machine may supply the missing subscription target.
  const owner = options?.owner;
  const machine = parts ? cards[next.threadId]?.machine ?? (owner?.nodeId === parts.nodeId ? owner : undefined) : undefined;
  if (parts && !machine) return { view: { ...next, subscriptionError: REMOTE_MACHINE_UNAVAILABLE }, resumed, frame: null };
  // Replay in batches (up to 128 lines a frame): one store update per batch instead of one per line. A fresh replay
  // leaves out the work of settled turns before the latest (foldSettledTurns, Perf-R6a); thread_caught_up names each
  // folded range and expandFoldedTurn loads one when the reader opens that turn.
  const frame: SubscribeThreadFrame = { type: "subscribe_thread", subId: view.subId, threadId: parts?.threadId ?? next.threadId, after: next.cursor, includeInherited: true, acceptBatches: true, foldSettledTurns: true, ...(machine ? { machine } : {}) };
  return { view: next, resumed, frame };
}

/** The view a thread subscribes with again when the host's replay rule changed under its kept lines (G28). */
export function replayRuleRetryView(view: ThreadView, subId: string, forked: boolean): ThreadView {
  return { ...emptyThread(view.threadId, subId), resetCount: view.resetCount + 1, ...(forked ? { inheritedStatus: "loading" as const } : {}) };
}
