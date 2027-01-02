import { remoteThreadOp, remoteThreadOpRefusal } from "@goat2/contracts-rs";
import type { ClientFrame, CommandError, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { REMOTE_MACHINE_UNAVAILABLE, type CommandOptions, type TerminalWatch, type WorkspaceFileScope } from "./clientSharedTypes.ts";
import { emptyThread, type HostState, type ThreadView } from "./hostStore.ts";
import type { RemoteHostCapabilities } from "./remoteCaps.ts";
import type { ThreadTarget } from "./threadCommands.ts";
import { findThreadCard, threadKey, threadKeyParts } from "./threadIdentity.ts";

type Cards = Readonly<Record<string, ThreadCard>>;
export type OptionalThreadScope = { readonly threadId?: string; readonly machine?: MachineRef };

/** Resolves a thread key/id to raw id + machine; explicit machine wins, then local card over remote. */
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

export function panelThreadFields(cards: Cards, threadId?: string, machine?: MachineRef): OptionalThreadScope {
  if (threadId) return resolveThreadTarget(cards, threadId, machine);
  return machine ? { machine } : {};
}

/** Machine-scoped key so terminal ids on local and remote hosts never collide. */
export function terminalScopeKey(terminalId: string, machine?: MachineRef): string {
  return `${machine?.nodeId ?? "local"}\u0000${terminalId}`;
}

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

export function workspaceScope(cards: Cards, scope: WorkspaceFileScope | undefined, threadScope: boolean): { threadId?: string; machine?: MachineRef } {
  const resolved = resolveOptionalThreadScope(cards, scope);
  if (!resolved) return {};
  if (resolved.machine) return { ...(resolved.threadId ? { threadId: resolved.threadId } : {}), machine: resolved.machine };
  return threadScope && resolved.threadId ? { threadId: resolved.threadId } : {};
}

export interface CommandPlanContext {
  readonly cards: Cards;
  readonly remoteCaps: RemoteHostCapabilities | undefined;
  readonly remoteDeleteArchiveSupported: boolean | null;
  readonly commandTimeoutMs: number;
  readonly defaultCommandTimeoutMs: number;
}

export type CommandPlan<T> =
  | { readonly ok: false; readonly error: CommandError }
  | { readonly ok: true; readonly body: T; readonly retain: boolean; readonly readOnly: boolean; readonly timeoutMs: number };

const preconditionFailed = (reason: string, message: string): CommandError => ({ code: "failed_precondition", reason, message, retryable: false });
const RETAINED_COMMANDS: ReadonlySet<string> = new Set(["fork_thread", "start_thread", "git_run_action", "remove_worktree", "clean_worktree_build_artifacts", "delete_thread", "rewind_branch", "switch_branch"]);
const READ_ONLY_COMMANDS: ReadonlySet<string> = new Set(["list_computer_use_apps", "memory_turn_receipt"]);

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

function remoteThreadOpBlock(body: { readonly type: string }, ctx: CommandPlanContext): CommandError | null {
  const threadId = (body as { threadId?: unknown }).threadId;
  if (typeof threadId !== "string") return null;
  const op = remoteThreadOp(body.type, ctx.remoteCaps);
  if (op?.remote !== "unsupported") return null;
  const { machine } = resolveThreadTarget(ctx.cards, threadId, (body as { machine?: MachineRef }).machine);
  if (!machine) return null;
  return { code: "failed_precondition", reason: "remote_unsupported", message: remoteThreadOpRefusal(op, machine.name || machine.nodeId), retryable: false };
}

// Keep a mismatched threadKey intact when explicit machine differs so the remote owner rejects it instead of acting on a same-id thread.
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
  readonly threadId: string | null;
  readonly machine?: MachineRef | undefined;
  readonly resubscribing: boolean;
  readonly state: Pick<HostState, "cards" | "threads" | "cardsCaughtUp" | "machinesReplaying">;
  readonly watched: { has(key: string): boolean };
  readonly replayKnownUnfenced: ReadonlySet<string>;
}

/** Blocks sends while fenced, replaying cards for the target machine, or not yet known unfenced during replay. */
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

export function rememberUnfencedWatched(watched: Iterable<string>, cards: Cards, known: Set<string>): void {
  for (const key of watched) {
    const card = cards[key];
    if (card && !card.machine && !card.fenced) known.add(key);
    else known.delete(key);
  }
}

export type SubscribeThreadFrame = Extract<ClientFrame, { type: "subscribe_thread" }>;

export function planThreadSubscribe(view: ThreadView, cards: Cards, options?: { readonly keep?: boolean; readonly owner?: MachineRef }): { readonly view: ThreadView; readonly resumed: string | null; readonly frame: SubscribeThreadFrame | null } {
  if (!view.subId) return { view, resumed: null, frame: null };
  const card = cards[view.threadId];
  const finished = card !== undefined && !card.activeRunId && card.latestRunOutcome != null;
  const questionless = view.lines.length > 0 && !view.lines.some((line) => line.type === "input.accepted");
  // Without a cursor the host sends only a recent tail, which cannot say what changed in lines kept from before.
  const unread = view.cursor === null && view.lines.length > 0;
  const fresh = unread || options?.keep !== true && view.cursor !== null && ((finished && questionless) || (card?.forkedFrom != null && view.inherited === undefined));
  const { subscriptionError = null, subscriptionErrorCode = null, botResultSeed } = view;
  const base = fresh ? { ...emptyThread(view.threadId, view.subId), resetCount: view.resetCount + 1, ...(unread ? { subscriptionError, subscriptionErrorCode, botResultSeed } : {}) } : view;
  const next: ThreadView = options?.keep !== true && card?.forkedFrom && base.inherited === undefined ? { ...base, inheritedStatus: "loading" } : base;
  const resumed = next.cursor ? view.subId : null;
  const parts = threadKeyParts(next.threadId);
  // Allow a verified roster owner matching the thread key to supply the machine before cold cards replay.
  const owner = options?.owner;
  const machine = parts ? cards[next.threadId]?.machine ?? (owner?.nodeId === parts.nodeId ? owner : undefined) : undefined;
  if (parts && !machine) return { view: { ...next, subscriptionError: REMOTE_MACHINE_UNAVAILABLE }, resumed, frame: null };
  const frame: SubscribeThreadFrame = {
    type: "subscribe_thread",
    subId: view.subId,
    threadId: parts?.threadId ?? next.threadId,
    after: next.cursor,
    includeInherited: true,
    acceptBatches: true,
    foldSettledTurns: true,
    ...(machine ? { machine } : {}),
    ...(next.cursor !== null && next.eventLogId ? { eventLogId: next.eventLogId } : {}),
  };
  return { view: next, resumed, frame };
}

export function replayRuleRetryView(view: ThreadView, subId: string, forked: boolean): ThreadView {
  return { ...emptyThread(view.threadId, subId), resetCount: view.resetCount + 1, ...(forked ? { inheritedStatus: "loading" as const } : {}) };
}
