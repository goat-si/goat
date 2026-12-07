// Send-first outbox (docs/structure/30_wire.md "UI outbox", owner 2026-11-28; plan 020 Revision 1 + 5).
// Entries are keyed by clientRequestId and persisted before anything is sent. Never resent automatically.
import { loadStoredJson, saveStoredJson, type StoragePort } from "@goat2/client";
import { parseModelUnavailable, type ChatAttachmentInput, type ComposerContextRecord, type MachineRef, type PolicyModelUnavailable, type PolicyReplyOverride } from "@goat2/contracts-rs";
import type { ClientFrame, CommandResult, InputModeKnown } from "./wire.ts";
import { recordSendTrace } from "./sendTrace.ts";

export type OutboxStatus = "queued" | "sending" | "confirmed" | "unconfirmed" | "failed";
export interface OutboxTarget { botId?: string; threadId?: string; machine?: MachineRef }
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
  /** S5c-C2: the host refused the message because its model cannot run (CommandError.details ModelUnavailable). */
  modelUnavailable?: PolicyModelUnavailable;
  /** Every reqId used for this entry; a result carrying any of them settles it. */
  reqIds: string[];
  status: OutboxStatus;
  error: string | null;
  createdAt: string;
}

export interface OutboxStorage {
  load(): OutboxEntry[];
  save(entries: OutboxEntry[]): void;
}

export const memoryStorage = (initial: OutboxEntry[] = []): OutboxStorage & { saved: OutboxEntry[] } => {
  const s = { saved: initial.map((e) => ({ ...e })), load: () => s.saved.map((e) => ({ ...e })), save: (e: OutboxEntry[]) => { s.saved = e.map((x) => ({ ...x })); } };
  return s;
};

/** The browser's localStorage, looked up on each use: reading the global throws where storage is blocked. */
export const browserLocalStorage = (): StoragePort => localStorage;

/** The outbox persisted as JSON in a StoragePort (@goat2/client storage): a missing, blocked or unparsable store loads
 * as empty; a refused write (storage full or blocked) leaves the entries in memory. */
export const localStorageOutbox = (key = "goat2.outbox.v1", storage: () => StoragePort = browserLocalStorage): OutboxStorage => ({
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

  constructor(storage: OutboxStorage, newId: () => string, now: () => string = () => new Date().toISOString()) {
    this.storage = storage;
    this.newId = newId;
    this.now = now;
    // A reload while sending means the result may be lost: never guess, ask the person.
    this.entries = storage.load().map((e) => (e.status === "sending" ? { ...e, status: "unconfirmed" as const } : e));
    this.persist();
  }

  list(): readonly OutboxEntry[] { return this.entries; }
  subscribe(cb: () => void) { this.listeners.add(cb); return () => { this.listeners.delete(cb); }; }

  private persist(afterSave?: () => void) {
    this.storage.save(this.entries);
    afterSave?.();
    for (const cb of this.listeners) cb();
  }
  private update(id: string, f: (e: OutboxEntry) => OutboxEntry | null) {
    const next: OutboxEntry[] = [];
    for (const e of this.entries) {
      if (e.clientRequestId !== id) { next.push(e); continue; }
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
  ): OutboxEntry {
    const entry: OutboxEntry = {
      clientRequestId: this.newId(),
      target,
      text,
      mode,
      ...(attachments?.length ? { attachments: [...attachments] } : {}),
      ...(contextRecords?.length ? { contextRecords: [...contextRecords] } : {}),
      ...(modelOverride ? { modelOverride } : {}),
      reqIds: [],
      status: "queued",
      error: null,
      createdAt: this.now(),
    };
    this.entries = [...this.entries, entry];
    recordSendTrace({ clientRequestId: entry.clientRequestId, stage: "outbox_before_persist" });
    this.persist(() => recordSendTrace({ clientRequestId: entry.clientRequestId, stage: "outbox_after_persist" }));
    return entry;
  }

  /** Send every queued entry whose target resolves to a thread. Each entry is persisted as sending first. */
  flush(
    resolveThread: (t: OutboxTarget, clientRequestId: string) => string | null,
    send: (f: ClientFrame) => void,
    beforeSend?: (entry: OutboxEntry) => "defer" | string | null,
  ) {
    for (const e of [...this.entries]) {
      if (e.status !== "queued") continue;
      const threadId = resolveThread(e.target, e.clientRequestId);
      recordSendTrace({ clientRequestId: e.clientRequestId, stage: "target_gate", targetResolved: threadId !== null });
      if (!threadId) continue;
      const decision = beforeSend?.(e) ?? null;
      if (decision === "defer") continue;
      if (decision) {
        this.update(e.clientRequestId, (x) => ({ ...x, status: "failed", error: decision }));
        continue;
      }
      this.sendEntry(e, threadId, send);
    }
  }

  private sendEntry(e: OutboxEntry, threadId: string, send: (f: ClientFrame) => void) {
    const reqId = this.newId();
    this.update(e.clientRequestId, (x) => ({ ...x, target: { ...x.target, threadId }, reqIds: [...x.reqIds, reqId], status: "sending", error: null }));
    send({
      type: "send_input",
      reqId,
      clientRequestId: e.clientRequestId,
      threadId,
      ...(e.target.machine ? { machine: e.target.machine } : {}),
      text: e.text,
      mode: e.mode,
      ...(e.attachments?.length ? { attachments: e.attachments } : {}),
      ...(e.contextRecords?.length ? { contextRecords: e.contextRecords } : {}),
      ...(e.modelOverride ? { modelOverride: e.modelOverride } : {}),
    });
  }

  /** command_result for any reqId of an entry. Results for unknown reqIds are ignored. */
  onResult(result: CommandResult) {
    const e = this.entries.find((x) => x.reqIds.includes(result.reqId));
    if (!e || e.status === "confirmed") return;
    if (result.ok) this.update(e.clientRequestId, (x) => ({ ...x, status: "confirmed", error: null }));
    else {
      const unavailable = parseModelUnavailable(result.error?.details);
      this.update(e.clientRequestId, (x) => {
        const { modelUnavailable: _previous, ...rest } = x;
        return { ...rest, status: "failed", error: result.error?.message ?? "The host refused this message.", ...(unavailable ? { modelUnavailable: unavailable } : {}) };
      });
    }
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

  /** Explicit Resend: same clientRequestId (the host dedupes), new reqId. */
  resend(
    id: string,
    connected: boolean,
    resolveThread: (t: OutboxTarget, clientRequestId: string) => string | null,
    send: (f: ClientFrame) => void,
    beforeSend?: (entry: OutboxEntry) => "defer" | string | null,
  ) {
    const e = this.entries.find((x) => x.clientRequestId === id);
    if (!e || (e.status !== "unconfirmed" && e.status !== "failed")) return;
    const threadId = resolveThread(e.target, e.clientRequestId);
    if (!connected || !threadId) { this.update(id, (x) => ({ ...x, status: "queued", error: null })); return; }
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

  remove(id: string) { this.update(id, () => null); }
}
