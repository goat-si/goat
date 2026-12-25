// Parity-Pair: crates/goat2-client-core/src/outbox_delivery/dispatch.rs
// Parity-Pair: crates/goat2-client-core/src/outbox_delivery/uncertain.rs
// Platform-neutral send-first outbox (docs/structure/30_wire.md "UI outbox") and bounded
// accepted-request confirmation tracker of Web (apps/web/src/host/outbox.ts).
import type { QuotedMessage } from "@goat2/contracts-rs";
import { fallbackText, isSlashCommand } from "./quotedReply.ts";
import {
  parseModelUnavailable,
  type ChatAttachmentInput,
  type ClientFrame,
  type ComposerContextRecord,
  type ExpectedPoolOwner,
  type InputModeKnown,
  type LogLine,
  type MachineRef,
  type PolicyModelUnavailable,
  type PolicyReplyOverride,
} from "@goat2/contracts-rs";
import type { StoragePort } from "./ports.ts";
import { loadStoredJson, saveStoredJson } from "./storage.ts";
import type { CommandResult } from "./wire.ts";

export type OutboxStatus = "queued" | "sending" | "confirmed" | "unconfirmed" | "failed";
export interface OutboxTarget {
  botId?: string;
  threadId?: string;
  machine?: MachineRef;
  /** Captured with the selected chat. Never replace it with a newer owner on retry. */
  expectedPoolOwner?: ExpectedPoolOwner;
}

/** PoolOwner is structurally assignable to ExpectedPoolOwner. Keep roster and phase out of
 * persisted drafts and the closed send_input object even when a caller passes the full view. */
function captureTarget(target: OutboxTarget): OutboxTarget {
  const copy = { ...target };
  if (copy.machine) copy.machine = { ...copy.machine };
  if (copy.expectedPoolOwner) {
    const { clusterId, generation, rosterRevision, nodeId } = copy.expectedPoolOwner;
    copy.expectedPoolOwner = { clusterId, generation, rosterRevision, nodeId };
  }
  return copy;
}

export interface OutboxEntry {
  clientRequestId: string;
  target: OutboxTarget;
  text: string;
  mode: InputModeKnown;
  attachments?: ChatAttachmentInput[];
  contextRecords?: ComposerContextRecord[];
  /** S5c-C2: this one reply runs on another model (send_input.modelOverride); sent only to a host with the bot model
   * policy (HostClient refuses the entry otherwise), with the same override on every attempt of this clientRequestId. */
  modelOverride?: PolicyReplyOverride;
  /** The message this one quotes. */
  quotedMessage?: QuotedMessage;
  /** How the quote went out first: as send_input.quotedMessage, or written above the text for a host that does not know
   * the field. Every retry uses the same form, so the host sees the same message. */
  quoteForm?: "field" | "text";
  /** S5c-C2: the host refused the message because its model cannot run (CommandError.details ModelUnavailable). */
  modelUnavailable?: PolicyModelUnavailable;
  /** Every reqId used for this entry; a result carrying any of them settles it. */
  reqIds: string[];
  status: OutboxStatus;
  error: string | null;
  /** False when the host rejected the payload permanently (e.g. payload_too_large); Retry is withheld. */
  retryable?: boolean;
  createdAt: string;
}

function restoreEntry(entry: OutboxEntry): OutboxEntry {
  return { ...entry, target: captureTarget(entry.target), status: entry.status === "sending" ? "unconfirmed" : entry.status };
}

export interface OutboxStorage {
  load(): OutboxEntry[];
  save(entries: OutboxEntry[]): void;
}

export type OutboxTraceEvent =
  | { readonly clientRequestId: string; readonly stage: "outbox_before_persist" }
  | { readonly clientRequestId: string; readonly stage: "outbox_after_persist" }
  | { readonly clientRequestId: string; readonly stage: "target_gate"; readonly targetResolved: boolean };

export interface OutboxOptions {
  readonly onTrace?: ((event: OutboxTraceEvent) => void) | undefined;
  /** Whether the host takes send_input.quotedMessage (host_status.quotedReply); without it quotes go out as text. */
  readonly quotedReplySupported?: (() => boolean) | undefined;
}

export const memoryStorage = (initial: OutboxEntry[] = []): OutboxStorage & { saved: OutboxEntry[] } => {
  const s = {
    saved: initial.map((e) => ({ ...e })),
    load: () => s.saved.map((e) => ({ ...e })),
    save: (e: OutboxEntry[]) => {
      s.saved = e.map((x) => ({ ...x }));
    },
  };
  return s;
};

/** Persists outbox entries as JSON in a lazily looked-up StoragePort; a missing, blocked or unparsable store loads
 * as empty, and a refused write leaves the entries in memory. */
export const createStorageOutbox = (key: string, storage: () => StoragePort): OutboxStorage => ({
  load() {
    return loadStoredJson<OutboxEntry[]>(storage, key, () => []);
  },
  save(entries) {
    saveStoredJson(storage, key, entries);
  },
});

export class Outbox {
  private entries: OutboxEntry[];
  private listeners = new Set<() => void>();
  private readonly storage: OutboxStorage;
  private readonly newId: () => string;
  private readonly now: () => string;
  private readonly onTrace: ((event: OutboxTraceEvent) => void) | undefined;
  private readonly quotedReplySupported: () => boolean;

  constructor(
    storage: OutboxStorage,
    newId: () => string,
    now: () => string = () => new Date().toISOString(),
    options?: OutboxOptions,
  ) {
    this.storage = storage;
    this.newId = newId;
    this.now = now;
    this.onTrace = options?.onTrace;
    this.quotedReplySupported = options?.quotedReplySupported ?? (() => false);
    // A reload while sending means the result may be lost: never guess, ask the person.
    this.entries = storage.load().map(restoreEntry);
    this.persist();
  }

  list(): readonly OutboxEntry[] {
    return this.entries;
  }

  subscribe(cb: () => void) {
    this.listeners.add(cb);
    return () => {
      this.listeners.delete(cb);
    };
  }

  private persist(afterSave?: () => void) {
    this.storage.save(this.entries);
    afterSave?.();
    for (const cb of this.listeners) cb();
  }

  private update(id: string, f: (e: OutboxEntry) => OutboxEntry | null) {
    const next: OutboxEntry[] = [];
    for (const e of this.entries) {
      if (e.clientRequestId !== id) {
        next.push(e);
        continue;
      }
      const u = f(e);
      if (u) next.push(u);
    }
    this.entries = next;
    this.persist();
  }

  add(
    target: OutboxTarget,
    text: string,
    mode: InputModeKnown,
    attachments?: ReadonlyArray<ChatAttachmentInput>,
    contextRecords?: ReadonlyArray<ComposerContextRecord>,
    modelOverride?: PolicyReplyOverride,
    quotedMessage?: QuotedMessage,
  ): OutboxEntry {
    const entry: OutboxEntry = {
      clientRequestId: this.newId(),
      target: captureTarget(target),
      text,
      mode,
      ...(attachments?.length ? { attachments: [...attachments] } : {}),
      ...(contextRecords?.length ? { contextRecords: [...contextRecords] } : {}),
      ...(modelOverride ? { modelOverride } : {}),
      // A slash command takes no quote: the engine would read it as the command's argument.
      ...(quotedMessage && !isSlashCommand(text) ? { quotedMessage } : {}),
      reqIds: [],
      status: "queued",
      error: null,
      createdAt: this.now(),
    };
    this.entries = [...this.entries, entry];
    this.onTrace?.({ clientRequestId: entry.clientRequestId, stage: "outbox_before_persist" });
    this.persist(() => this.onTrace?.({ clientRequestId: entry.clientRequestId, stage: "outbox_after_persist" }));
    return entry;
  }

  /** Send every queued entry whose target resolves to a thread. Each entry is persisted as sending first. A message that
   * has to wait holds back the later ones of its thread, so they arrive in the order they were written. */
  flush(
    resolveThread: (t: OutboxTarget, clientRequestId: string) => string | null,
    send: (f: ClientFrame) => void,
    beforeSend?: (entry: OutboxEntry) => "defer" | string | null,
  ) {
    const waiting = new Set<string>();
    for (const e of [...this.entries]) {
      if (e.status !== "queued") continue;
      const threadId = resolveThread(e.target, e.clientRequestId);
      this.onTrace?.({ clientRequestId: e.clientRequestId, stage: "target_gate", targetResolved: threadId !== null });
      if (!threadId) continue;
      const thread = JSON.stringify([e.target.machine?.nodeId ?? null, threadId]);
      if (waiting.has(thread)) continue;
      const decision = beforeSend?.(e) ?? null;
      if (decision === "defer") {
        waiting.add(thread);
        continue;
      }
      if (decision) {
        this.update(e.clientRequestId, (x) => ({ ...x, status: "failed", error: decision }));
        continue;
      }
      this.sendEntry(e, threadId, send);
    }
  }

  private sendEntry(e: OutboxEntry, threadId: string, send: (f: ClientFrame) => void) {
    const reqId = this.newId();
    const quote = e.quotedMessage;
    const quoteForm = quote ? e.quoteForm ?? (this.quotedReplySupported() ? "field" : "text") : undefined;
    this.update(e.clientRequestId, (x) => ({
      ...x,
      ...(quoteForm ? { quoteForm } : {}),
      target: { ...x.target, threadId },
      reqIds: [...x.reqIds, reqId],
      status: "sending",
      error: null,
    }));
    send({
      type: "send_input",
      reqId,
      clientRequestId: e.clientRequestId,
      threadId,
      ...(e.target.machine ? { machine: e.target.machine } : {}),
      ...(e.target.expectedPoolOwner ? { expectedPoolOwner: e.target.expectedPoolOwner } : {}),
      text: quote && quoteForm === "text" ? fallbackText(quote, e.text) : e.text,
      mode: e.mode,
      ...(quote && quoteForm === "field" ? { quotedMessage: quote } : {}),
      ...(e.attachments?.length ? { attachments: e.attachments } : {}),
      ...(e.contextRecords?.length ? { contextRecords: e.contextRecords } : {}),
      ...(e.modelOverride ? { modelOverride: e.modelOverride } : {}),
    });
  }

  /** An error frame names the request it refused. Only a refused quote is acted on: the entry goes out once more, as text. */
  onError(reqId: string, code: string, message: string): boolean {
    if (code !== "bad_frame") return false;
    const quoted = this.entries.some((x) => x.quoteForm === "field" && x.reqIds.includes(reqId));
    return quoted && this.onResult({ type: "command_result", reqId, ok: false, error: { reason: "bad_frame", message } } as CommandResult);
  }

  /** command_result for any reqId of an entry. Results for unknown reqIds are ignored. True when the entry waits to be
   * sent again. */
  onResult(result: CommandResult): boolean {
    const e = this.entries.find((x) => x.reqIds.includes(result.reqId));
    if (!e || e.status === "confirmed") return false;
    // A refused frame wrote nothing: the host went back to a version without quotes, so the quote goes as text, once.
    if (!result.ok && result.error?.reason === "bad_frame" && e.quoteForm === "field") {
      this.update(e.clientRequestId, (x) => ({ ...x, status: "queued", error: null, quoteForm: "text" }));
      return true;
    }
    if (result.ok) {
      this.update(e.clientRequestId, (x) => ({ ...x, status: "confirmed", error: null }));
    } else {
      const unavailable = parseModelUnavailable(result.error?.details);
      const nonRetryable = result.error?.reason === "payload_too_large";
      this.update(e.clientRequestId, (x) => {
        const { modelUnavailable: _previous, retryable: _previousRetryable, ...rest } = x;
        return {
          ...rest,
          status: "failed",
          error: result.error?.message ?? "The host refused this message.",
          ...(unavailable ? { modelUnavailable: unavailable } : {}),
          ...(nonRetryable ? { retryable: false } : {}),
        };
      });
    }
    return false;
  }

  /** input.accepted lines seen in a thread: those entries are in the log now and render from it. */
  onAccepted(clientRequestIds: ReadonlySet<string>) {
    if (!this.entries.some((e) => clientRequestIds.has(e.clientRequestId))) return;
    this.entries = this.entries.filter((e) => !clientRequestIds.has(e.clientRequestId));
    this.persist();
  }

  /** Socket dropped: anything without a result is not confirmed. */
  onDisconnect() {
    if (!this.entries.some((e) => e.status === "sending")) return;
    this.entries = this.entries.map((e) => (e.status === "sending" ? { ...e, status: "unconfirmed" } : e));
    this.persist();
  }

  /**
   * Takes over the entries another client on this device kept in its own store (a desktop thread popout that closed):
   * an id this outbox does not hold joins at the end with its clientRequestId (the host dedupes a resend), one that was
   * sending becomes unconfirmed (its result went to the other client), and a confirmed one stays with the host's log.
   * Returns how many joined.
   */
  adopt(entries: ReadonlyArray<OutboxEntry>): number {
    const known = new Set(this.entries.map((e) => e.clientRequestId));
    const joined: OutboxEntry[] = [];
    for (const e of entries) {
      if (known.has(e.clientRequestId) || e.status === "confirmed") continue;
      known.add(e.clientRequestId);
      joined.push(restoreEntry(e));
    }
    if (joined.length === 0) return 0;
    this.entries = [...this.entries, ...joined];
    this.persist();
    return joined.length;
  }

  /** Explicit Resend: same clientRequestId (the host dedupes), new reqId. */
  resend(
    id: string,
    connected: boolean,
    resolveThread: (t: OutboxTarget, clientRequestId: string) => string | null,
    send: (f: ClientFrame) => void,
    beforeSend?: (entry: OutboxEntry) => "defer" | string | null,
  ) {
    const e = this.entries.find((x) => x.clientRequestId === id);
    if (!e || (e.status !== "unconfirmed" && e.status !== "failed") || e.retryable === false) return;
    const threadId = resolveThread(e.target, e.clientRequestId);
    if (!connected || !threadId) {
      this.update(id, (x) => ({ ...x, status: "queued", error: null }));
      return;
    }
    const decision = beforeSend?.(e) ?? null;
    if (decision === "defer") {
      this.update(id, (x) => ({ ...x, status: "queued", error: null }));
      return;
    }
    if (decision) {
      this.update(id, (x) => ({ ...x, status: "failed", error: decision }));
      return;
    }
    this.sendEntry(e, threadId, send);
  }

  remove(id: string) {
    this.update(id, () => null);
  }
}

/** Collects `input.accepted` clientRequestIds from log lines. Filters empty strings by default; pass
 * `{ includeEmpty: true }` to preserve callers that forward raw empty strings verbatim. */
export function collectAcceptedClientRequestIds(
  lines: Iterable<LogLine>,
  options?: { readonly includeEmpty?: boolean },
): Set<string> {
  const includeEmpty = options?.includeEmpty === true;
  const accepted = new Set<string>();
  for (const line of lines) {
    if (!line || line.type !== "input.accepted") continue;
    if (typeof line.clientRequestId !== "string") continue;
    if (includeEmpty || line.clientRequestId.length > 0) {
      accepted.add(line.clientRequestId);
    }
  }
  return accepted;
}

export interface ThreadConfirmationTrackerOptions {
  readonly maxTrackedThreads?: number;
  readonly maxIdsPerThread?: number;
}

export interface ThreadConfirmationTracker {
  recordFollowUpMode(projection: object, mode: string, environmentId?: string, threadId?: string): void;
  getFollowUpMode(projection: object | null | undefined, environmentId?: string, threadId?: string): string | undefined;
  recordClientRequestIds(
    projection: object,
    messages: object | null | undefined,
    ids: ReadonlySet<string>,
    scope?: { readonly environmentId?: string | undefined; readonly threadId: string },
  ): void;
  hasConfirmedClientRequestId(input: {
    readonly environmentId: string;
    readonly threadId: string;
    readonly projection?: { readonly messages?: object } | null;
    readonly clientRequestId: string;
  }): boolean;
  clearForTests(): void;
}

/**
 * Bounded LRU + WeakMap tracker of host-accepted `clientRequestId` values and per-thread follow-up modes
 * for projected thread snapshots, so uncertain-delivery checks match exact host-accepted idempotency keys.
 */
export function createThreadConfirmationTracker(
  options?: ThreadConfirmationTrackerOptions,
): ThreadConfirmationTracker {
  const maxTrackedThreads = options?.maxTrackedThreads ?? 128;
  const maxIdsPerThread = options?.maxIdsPerThread ?? 512;

  const projectionClientRequestIds = new WeakMap<object, ReadonlySet<string>>();
  const projectionFollowUpModes = new WeakMap<object, string>();
  const threadFollowUpModes = new Map<string, string>();
  const threadClientRequestIds = new Map<string, Set<string>>();

  const threadScopeKey = (environmentId: string, threadId: string): string =>
    `${environmentId}\u0000${threadId}`;

  return {
    recordFollowUpMode(projection, mode, environmentId, threadId) {
      projectionFollowUpModes.set(projection, mode);
      if (environmentId && threadId) {
        const key = threadScopeKey(environmentId, threadId);
        threadFollowUpModes.delete(key);
        threadFollowUpModes.set(key, mode);
        if (threadFollowUpModes.size > maxTrackedThreads) {
          const oldest = threadFollowUpModes.keys().next().value;
          if (oldest !== undefined) threadFollowUpModes.delete(oldest);
        }
      }
    },

    getFollowUpMode(projection, environmentId, threadId) {
      return (
        (projection == null ? undefined : projectionFollowUpModes.get(projection)) ??
        (environmentId && threadId ? threadFollowUpModes.get(threadScopeKey(environmentId, threadId)) : undefined)
      );
    },

    recordClientRequestIds(projection, messages, ids, scope) {
      projectionClientRequestIds.set(projection, ids);
      if (messages !== null && messages !== undefined) {
        projectionClientRequestIds.set(messages, ids);
      }
      if (scope === undefined || scope.environmentId === undefined || scope.environmentId.length === 0 || ids.size === 0) {
        return;
      }
      const key = threadScopeKey(scope.environmentId, scope.threadId);
      let bucket = threadClientRequestIds.get(key);
      if (bucket !== undefined) {
        // Refresh thread recency.
        threadClientRequestIds.delete(key);
        threadClientRequestIds.set(key, bucket);
      } else {
        bucket = new Set<string>();
        threadClientRequestIds.set(key, bucket);
        while (threadClientRequestIds.size > maxTrackedThreads) {
          const oldest = threadClientRequestIds.keys().next().value;
          if (oldest === undefined) break;
          threadClientRequestIds.delete(oldest);
        }
      }
      for (const id of ids) {
        if (id.length === 0) continue;
        if (bucket.has(id)) {
          bucket.delete(id);
        }
        bucket.add(id);
        while (bucket.size > maxIdsPerThread) {
          const oldestId = bucket.values().next().value;
          if (oldestId === undefined) break;
          bucket.delete(oldestId);
        }
      }
    },

    hasConfirmedClientRequestId(input) {
      const { clientRequestId } = input;
      if (clientRequestId.length === 0) return false;
      if (input.projection !== null && input.projection !== undefined) {
        if (projectionClientRequestIds.get(input.projection)?.has(clientRequestId) === true) {
          return true;
        }
        if (
          input.projection.messages !== undefined &&
          projectionClientRequestIds.get(input.projection.messages)?.has(clientRequestId) === true
        ) {
          return true;
        }
      }
      const key = threadScopeKey(input.environmentId, input.threadId);
      return threadClientRequestIds.get(key)?.has(clientRequestId) === true;
    },

    clearForTests() {
      threadClientRequestIds.clear();
    },
  };
}
