// Thread operations shared by Web and Mobile: thread-scoped request frames, VCS reads and their answers, attachment
// upload URLs, agent history pages and scroll-back, the watched/closed thread bookkeeping, and the agent cursor and
// browser tab owner registries. Platforms keep the socket, state store and timers and hand them in as ports.
import { foldBrowserOwnerFrame } from "./frameRouter.ts";
import type {
  AgentCursorSnapshot,
  AttachmentUploadRequest,
  AttachmentUploadUrl,
  ClientFrame,
  CommandError,
  HostFrame,
  MachineRef,
} from "@goat2/contracts-rs";
import type { TimerPort } from "./ports.ts";
import { threadKeyParts } from "./threadIdentity.ts";
import { newestSeqGapBefore } from "./threadSync.ts";
import type { FrameOf } from "./wire.ts";

export const THREAD_WRONG_FRAME_MESSAGE = "The host answered with the wrong frame.";
/** A checkpoint restore preview or redo asked for a thread that runs on another machine (not served yet). */
const NOT_CONNECTED = "Not connected to the host.";
const REMOTE_MACHINE_UNAVAILABLE = "Remote machine is unavailable.";

/** A thread key resolved to the host's raw id, with the machine only when the thread lives on another one. */
export interface ThreadTarget {
  readonly threadId: string;
  readonly machine?: MachineRef;
}

/** The body with its threadId resolved; the machine is named only for a remote thread. */
export function withThreadTarget<T extends { readonly threadId: string }>(body: T, target: ThreadTarget): T {
  return { ...body, threadId: target.threadId, ...(target.machine ? { machine: target.machine } : {}) };
}

// ---- Attachment upload URLs (C5-36) ----

export type AttachmentUploadUrlAnswer =
  | { readonly ok: true; readonly value: AttachmentUploadUrl }
  | { readonly ok: false; readonly kind: "unavailable" | "failed"; readonly error?: CommandError };

export function attachmentUploadUrlCommand(input: { readonly threadId?: string | undefined; readonly attachment: AttachmentUploadRequest }) {
  const { threadId, attachment } = input;
  return { type: "create_attachment_upload_url" as const, ...(threadId === undefined ? {} : { threadId }), attachment };
}

/** The host's command_result for create_attachment_upload_url; not_available reads as "unavailable". */
export function attachmentUploadUrlAnswer(result: {
  readonly ok: boolean;
  readonly value?: { readonly attachmentUpload?: AttachmentUploadUrl | null } | null;
  readonly error?: CommandError | null;
}): AttachmentUploadUrlAnswer {
  if (!result.ok) return { ok: false, kind: result.error?.reason === "not_available" ? "unavailable" : "failed", ...(result.error ? { error: result.error } : {}) };
  if (!result.value?.attachmentUpload) return { ok: false, kind: "failed" };
  return { ok: true, value: result.value.attachmentUpload };
}

/** Where attachment bytes are POSTed: the host page's origin, or the transport's own (the demo host). */
export function uploadHttpBase(pageBase: string | null, transportBase: string | null | undefined): string | null {
  return pageBase ?? transportBase ?? null;
}

// ---- VCS reads: commits, Changes list, patches, file contents ----

export type VcsRequestType = "vcs_commits" | "vcs_diff" | "vcs_patch" | "vcs_diff_file_contents" | CheckpointRequestType;
/** Checkpoint restore requests (part 2-02 §3.1-3.2): answered like the diff reads, by their own frame or `error`. */
export type CheckpointRequestType = "checkpoint_restore" | "checkpoint_redo";
export type VcsRequestFrame<T extends VcsRequestType = VcsRequestType> = FrameOf<ClientFrame, T>;
export type VcsRequestInput<T extends VcsRequestType> = Omit<VcsRequestFrame<T>, "type" | "reqId">;
export type VcsAnswerFrame = FrameOf<HostFrame, VcsRequestType | "error">;
export type VcsAnswerValue<T extends VcsRequestType> = T extends CheckpointRequestType
  ? FrameOf<HostFrame, "checkpoint_restore">["answer"]
  : T extends "vcs_commits"
    ? FrameOf<HostFrame, "vcs_commits">["list"]
    : T extends "vcs_diff"
      ? FrameOf<HostFrame, "vcs_diff">["diff"]
      : T extends "vcs_patch"
        ? FrameOf<HostFrame, "vcs_patch">["patch"]
        : FrameOf<HostFrame, "vcs_diff_file_contents">["contents"];

export function vcsRequestFrame<T extends VcsRequestType>(type: T, input: VcsRequestInput<T>, target: ThreadTarget, reqId: string): VcsRequestFrame<T> {
  return withThreadTarget({ type, reqId, ...input } as unknown as VcsRequestFrame<T>, target);
}

/** The value of the answer frame a request of this type expects; any other frame is refused. */
export function vcsAnswerValue<T extends VcsRequestType>(type: T, frame: VcsAnswerFrame): VcsAnswerValue<T> {
  if (frame.type !== type) throw new Error(THREAD_WRONG_FRAME_MESSAGE);
  switch (frame.type) {
    case "vcs_commits": return frame.list as VcsAnswerValue<T>;
    case "vcs_diff": return frame.diff as VcsAnswerValue<T>;
    case "vcs_patch": return frame.patch as VcsAnswerValue<T>;
    case "vcs_diff_file_contents": return frame.contents as VcsAnswerValue<T>;
    case "checkpoint_restore":
    case "checkpoint_redo": return frame.answer as VcsAnswerValue<T>;
    default: throw new Error(THREAD_WRONG_FRAME_MESSAGE);
  }
}

export interface VcsWaiter<Handle> {
  readonly resolve: (frame: VcsAnswerFrame) => void;
  readonly reject: (error: Error) => void;
  readonly timer: Handle;
}

export interface VcsRequestPorts<Handle> {
  readonly connected: boolean;
  /** Whether the host forwards panel reads to a remote machine (host_status remotePanels). */
  readonly remotePanels: boolean;
  readonly remotePanelsOutdatedMessage: (machine: MachineRef) => string;
  /** Waiters by reqId; the platform's frame handler settles them with the answer or the host's error. */
  readonly pending: Map<string, VcsWaiter<Handle>>;
  readonly send: (frame: VcsRequestFrame) => void;
  readonly timers: TimerPort<Handle>;
  readonly timeoutMs: number;
}

export function requestVcs<Handle>(ports: VcsRequestPorts<Handle>, frame: VcsRequestFrame): Promise<VcsAnswerFrame> {
  if (!ports.connected) return Promise.reject(new Error(NOT_CONNECTED));
  const machine = "machine" in frame ? frame.machine : undefined;
  if (machine && !ports.remotePanels) return Promise.reject(new Error(ports.remotePanelsOutdatedMessage(machine)));
  return new Promise((resolve, reject) => {
    const timer = ports.timers.setTimeout(() => {
      if (!ports.pending.delete(frame.reqId)) return;
      reject(new Error("Timed out waiting for diff response from the host."));
    }, ports.timeoutMs);
    ports.pending.set(frame.reqId, { resolve, reject, timer });
    try {
      ports.send(frame);
    } catch (error) {
      if (ports.pending.delete(frame.reqId)) ports.timers.clearTimeout(timer);
      reject(error instanceof Error ? error : new Error(String(error)));
    }
  });
}

// ---- Agent history pages and transcript scroll-back ----

export type HistoryPage = FrameOf<HostFrame, "page">;
export type ReadPageFrame = FrameOf<ClientFrame, "read_page">;
export type InheritedCursor = NonNullable<ReadPageFrame["inheritedCursor"]>;

export interface HistoryPageWaiter<Handle> {
  resolve: ((page: HistoryPage) => void) | null;
  reject: ((error: Error) => void) | null;
  timer?: Handle;
}

export interface HistoryPagePorts<Handle> {
  readonly connected: boolean;
  readonly pending: Map<string, HistoryPageWaiter<Handle>>;
  readonly send: (frame: ReadPageFrame) => void;
  readonly timers: TimerPort<Handle>;
  /** How long a cancelled request's waiter stays so its late answer is still swallowed. */
  readonly cancelGraceMs: number;
  readonly newId: () => string;
  /** The machine a remote thread's card names, if its card has arrived. */
  readonly machineOf: (threadKey: string) => MachineRef | undefined;
}

/** A detached history page, isolated from transcript scroll-back. */
export function requestHistoryPage<Handle>(ports: HistoryPagePorts<Handle>, threadId: string, before: number, limit = 256) {
  if (!ports.connected) throw new Error(NOT_CONNECTED);
  if (!Number.isInteger(before) || before < 1 || !Number.isInteger(limit) || limit < 1 || limit > 256) throw new Error("Invalid history page bounds.");
  const reqId = ports.newId();
  let waiter!: HistoryPageWaiter<Handle>;
  const promise = new Promise<HistoryPage>((resolve, reject) => {
    waiter = { resolve, reject };
    ports.pending.set(reqId, waiter);
  });
  const parts = threadKeyParts(threadId);
  const machine = parts ? ports.machineOf(threadId) : undefined;
  if (parts && !machine) { ports.pending.delete(reqId); throw new Error(REMOTE_MACHINE_UNAVAILABLE); }
  try { ports.send({ type: "read_page", reqId, threadId: parts?.threadId ?? threadId, before, limit, ...(machine ? { machine } : {}) }); }
  catch (error) { ports.pending.delete(reqId); throw error; }
  return { promise, cancel: () => {
    if (!waiter.reject || ports.pending.get(reqId) !== waiter) return;
    waiter.reject(new Error("Agent history request cancelled."));
    waiter.resolve = null; waiter.reject = null;
    waiter.timer = ports.timers.setTimeout(() => ports.pending.delete(reqId), ports.cancelGraceMs);
  } };
}

export interface OlderPageThread {
  readonly hasOlder: boolean;
  readonly pageReqId: string | null;
  readonly lines: ReadonlyArray<{ readonly seq: number; readonly type?: string }>;
  readonly foldedTurns?: ReadonlyArray<{ readonly fromSeq: number; readonly toSeq: number }> | undefined;
  readonly clearedGapBefores?: ReadonlyArray<number> | undefined;
  readonly childHasOlder?: boolean | undefined;
  readonly inherited?: {
    readonly status?: string | undefined;
    readonly nextCursor?: InheritedCursor | null | undefined;
  } | null | undefined;
}

export type ReadOlderPlan =
  | { readonly kind: "unavailable"; readonly error: string }
  | { readonly kind: "send"; readonly cursor: InheritedCursor | undefined; readonly frame: ReadPageFrame };

/** Scroll-back: the read_page for one page of older lines (the parent's once the child is exhausted), or null. */
export function planReadOlder(input: {
  readonly thread: OlderPageThread;
  readonly threadId: string;
  readonly machine: MachineRef | undefined;
  readonly reqId: string;
  readonly limit: number;
}): ReadOlderPlan | null {
  const { thread, threadId, machine, reqId, limit } = input;
  if (!thread.hasOlder || thread.pageReqId) return null;
  const parts = threadKeyParts(threadId);
  if (parts && !machine) return { kind: "unavailable", error: REMOTE_MACHINE_UNAVAILABLE };
  const cursor = !thread.childHasOlder ? thread.inherited?.nextCursor ?? undefined : undefined;
  const pendingInherited = thread.inherited?.status === "pending";
  const gapBefore = newestSeqGapBefore(thread.lines, thread.foldedTurns, thread.clearedGapBefores);
  if (cursor === undefined && !pendingInherited && thread.lines.length > 0 && gapBefore === null) {
    return null;
  }
  const before = gapBefore ?? (pendingInherited ? 1 : (thread.lines[0]?.seq ?? 1));
  const frame: ReadPageFrame = {
    type: "read_page", reqId, threadId: parts?.threadId ?? threadId, before, limit, includeInherited: true,
    ...(cursor ? { inheritedCursor: cursor } : {}),
    ...(parts && machine ? { machine } : {}),
  };
  return { kind: "send", cursor, frame };
}

// ---- Watched and closed threads ----

/** Counts one more view of a thread; true for the first, which subscribes. */
export function acquireThreadWatch(watched: Map<string, number>, threadId: string): boolean {
  const n = watched.get(threadId) ?? 0;
  watched.set(threadId, n + 1);
  return n === 0;
}

/** Counts one view fewer; true for the last, which unsubscribes. */
export function releaseThreadWatch(watched: Map<string, number>, threadId: string): boolean {
  const m = (watched.get(threadId) ?? 1) - 1;
  if (m > 0) { watched.set(threadId, m); return false; }
  watched.delete(threadId);
  return true;
}

/**
 * Closed threads keep their lines (reopening is instant) for the \`kept\` most recently closed only: the new closed
 * list and the threads to drop, which are never ones a view still watches.
 */
export function closeThreadView(
  closed: readonly string[],
  threadId: string,
  kept: number,
  isWatched: (threadId: string) => boolean,
): { readonly closed: string[]; readonly evicted: string[] } {
  const next = [...closed.filter((id) => id !== threadId), threadId];
  const evicted: string[] = [];
  while (next.length > kept) {
    const id = next.shift();
    if (id !== undefined && !isWatched(id)) evicted.push(id);
  }
  return { closed: next, evicted };
}

// ---- Agent cursors (fast path outside the snapshot) ----

export interface AgentCursorRegistry<E> {
  readonly watchers: Set<(event: E) => void>;
  /** Reset listeners: a thread id on a thread reset or unwatch, null on disconnect or close. */
  readonly resetWatchers: Set<(threadId: string | null) => void>;
  /** The last visible cursor event by \`threadId\\u0000targetId\`, replayed to a new subscriber. */
  readonly last: Map<string, E>;
  /** Active cursors of each watched thread by target, oldest to most recently updated. */
  readonly byThread: Map<string, Map<string, AgentCursorSnapshot>>;
  readonly threadWatchers: Map<string, Set<() => void>>;
}

export type DesktopCursorSelector = (cursors: Iterable<AgentCursorSnapshot>) => AgentCursorSnapshot | null;

export function subscribeAgentCursor<E>(reg: AgentCursorRegistry<E>, listener: (event: E) => void, onReset?: () => void): () => void {
  reg.watchers.add(listener);
  if (onReset) reg.resetWatchers.add(onReset);
  for (const event of reg.last.values()) listener(event);
  return () => {
    reg.watchers.delete(listener);
    if (onReset) reg.resetWatchers.delete(onReset);
  };
}

export function subscribeAgentCursorReset<E>(reg: AgentCursorRegistry<E>, listener: (threadId: string | null) => void): () => void {
  reg.resetWatchers.add(listener);
  return () => { reg.resetWatchers.delete(listener); };
}

export function threadAgentCursors<E>(reg: AgentCursorRegistry<E>, threadId: string): readonly AgentCursorSnapshot[] {
  const byTarget = reg.byThread.get(threadId);
  return byTarget ? [...byTarget.values()] : [];
}

/** The thread's cursor for one target; without a target the primary desktop cursor, else the newest. */
export function threadAgentCursor<E>(
  reg: AgentCursorRegistry<E>,
  threadId: string,
  targetId: string | undefined,
  selectDesktop: DesktopCursorSelector,
): AgentCursorSnapshot | null {
  const byTarget = reg.byThread.get(threadId);
  if (!byTarget || byTarget.size === 0) return null;
  if (targetId !== undefined) return byTarget.get(targetId) ?? null;
  const desktop = selectDesktop(byTarget.values());
  if (desktop !== null) return desktop;
  let latest: AgentCursorSnapshot | null = null;
  for (const snapshot of byTarget.values()) latest = snapshot;
  return latest;
}

export function subscribeThreadAgentCursor<E>(reg: AgentCursorRegistry<E>, threadId: string, listener: () => void): () => void {
  let listeners = reg.threadWatchers.get(threadId);
  if (!listeners) {
    listeners = new Set();
    reg.threadWatchers.set(threadId, listeners);
  }
  listeners.add(listener);
  return () => {
    const current = reg.threadWatchers.get(threadId);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) reg.threadWatchers.delete(threadId);
  };
}

export function notifyThreadAgentCursor<E>(reg: AgentCursorRegistry<E>, threadId: string): void {
  const listeners = reg.threadWatchers.get(threadId);
  if (!listeners) return;
  for (const listener of [...listeners]) listener();
}

export function clearThreadAgentCursors<E>(reg: AgentCursorRegistry<E>, threadId: string): void {
  const prefix = threadId + "\u0000";
  for (const key of [...reg.last.keys()]) {
    if (key.startsWith(prefix)) reg.last.delete(key);
  }
  for (const listener of [...reg.resetWatchers]) listener(threadId);
  if (reg.byThread.delete(threadId)) notifyThreadAgentCursor(reg, threadId);
}

export function clearAllAgentCursors<E>(reg: AgentCursorRegistry<E>): void {
  reg.last.clear();
  for (const listener of [...reg.resetWatchers]) listener(null);
  if (reg.byThread.size > 0) {
    const cleared = [...reg.byThread.keys()];
    reg.byThread.clear();
    for (const threadId of cleared) notifyThreadAgentCursor(reg, threadId);
  }
}

// ---- Browser tab owners ----

export type BrowserOwnerFrame = FrameOf<HostFrame, "browser_tab_owner">;
export type BrowserOwnersCaughtUpFrame = FrameOf<HostFrame, "browser_tab_owners_caught_up">;
export type BrowserOwnerEvent =
  | FrameOf<HostFrame, "browser_tab_owner" | "browser_tab_owners_caught_up">
  | { type: "browser_tab_owners_reset"; threadId: string | null };

export interface BrowserOwnerRegistry {
  readonly watchers: Set<(event: BrowserOwnerEvent) => void>;
  readonly owners: Map<string, Map<string, BrowserOwnerFrame>>;
  /** Threads whose owner replay finished, with the marker that ended it: what the host said about the list (its owner
   * epoch, whether it is complete) reaches a late listener too. */
  readonly ready: Map<string, BrowserOwnersCaughtUpFrame>;
  /** Threads whose current list held a record this client could not read: that list is never called complete. */
  readonly unreadable: Set<string>;
}

/** Takes an owner frame of a thread's current subscription (viewSubId) and tells each listener what it changed. */
export function receiveBrowserOwnerFrame(reg: BrowserOwnerRegistry, frame: BrowserOwnerFrame | BrowserOwnersCaughtUpFrame, viewSubId: string | null | undefined): void {
  const step = foldBrowserOwnerFrame(reg.owners, reg.ready, frame, viewSubId);
  if (step === "clear") {
    clearBrowserOwners(reg, frame.threadId);
    reg.unreadable.add(frame.threadId);
  }
  if (step !== "notify") return;
  let event = frame;
  if (frame.type === "browser_tab_owners_caught_up" && reg.unreadable.has(frame.threadId)) {
    const { tabsComplete: _incomplete, ...marker } = frame as BrowserOwnersCaughtUpFrame & { readonly tabsComplete?: unknown };
    reg.ready.set(frame.threadId, marker);
    event = marker;
  }
  for (const listener of [...reg.watchers]) listener(event);
}

/** Fences a new listener, then replays every owner and the caught-up marker of each thread whose replay finished. */
export function subscribeBrowserOwners(
  reg: BrowserOwnerRegistry,
  listener: (event: BrowserOwnerEvent) => void,
  subIdOf: (threadId: string) => string | null | undefined,
): () => void {
  reg.watchers.add(listener);
  // A listener can outlive its previous subscription state while detached. Fence it before
  // replaying records whose host epoch is not known until the replay marker arrives.
  listener({ type: "browser_tab_owners_reset", threadId: null });
  for (const [threadId, owners] of reg.owners) {
    for (const owner of owners.values()) listener(owner);
    const marker = reg.ready.get(threadId);
    const subId = marker ? subIdOf(threadId) : null;
    if (marker && subId) listener({ ...marker, subId });
  }
  return () => { reg.watchers.delete(listener); };
}

/** Drops one thread's owners (null: every thread's) and tells each listener to reset. */
export function clearBrowserOwners(reg: BrowserOwnerRegistry, threadId: string | null): void {
  if (threadId === null) { reg.owners.clear(); reg.ready.clear(); reg.unreadable.clear(); }
  else { reg.owners.delete(threadId); reg.ready.delete(threadId); reg.unreadable.delete(threadId); }
  for (const listener of [...reg.watchers]) listener({ type: "browser_tab_owners_reset", threadId });
}
