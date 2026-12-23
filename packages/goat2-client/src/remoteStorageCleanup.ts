// Parity-Pair: crates/goat2-client-core/src/rpc/remote_gates.rs
// Per-machine Settings > Storage cleanup feeds and runs for another machine (R2 remote parity S4), shared by Web and
// the phone. Pure: the platform supplies the timer an unreachable machine's retry waits on. Moved from
// apps/web/src/host/remoteStorageCleanup.ts (Part 3 slice 5C). Frames carry `machine` only while the connected host
// advertises `host_status.remoteStorage` (an older host drops the unknown field and would answer with, or clean, itself).
//
// A remote Delete now keeps one request key per machine (clientRequestId) from the moment it leaves until its
// outcome is known: a refusal from the target, or the end of the run it accepted seen on that machine's feed. A lost
// answer or a feed that drops before the run's end (unknown_outcome) keeps the key, so the next Delete now asks with
// the same key and the target's request dedupe answers with the run it already started instead of starting another.
// Only a run reported `finished` has ended; any other state (an unknown one from a newer host) is still going.
import type {
  ClientFrame,
  CommandError,
  HostFrame,
  MachineRef,
  StorageCleanupReport,
  StorageCleanupRun,
} from "@goat2/contracts-rs";
import type { TimerPort } from "./ports.ts";
import { remoteMachineLabel, remoteOutdatedCommandError } from "./remoteSettingsFeeds.ts";

export interface RemoteStorageCleanupFeed {
  readonly ready: boolean;
  readonly report: StorageCleanupReport | null;
  readonly run: StorageCleanupRun | null;
  /** Why the feed is not live (the host or the machine refused it, or the machine is unreachable). */
  readonly refusal: string | null;
}

/** A command answer as HostClient.command resolves it. */
export interface RemoteStorageCommandResult {
  readonly type: "command_result";
  readonly reqId: string;
  readonly ok: boolean;
  readonly value?: { readonly storageCleanupRun?: StorageCleanupRun | null; readonly storageCleanupReport?: StorageCleanupReport | null } & Record<string, unknown>;
  readonly error?: CommandError;
}

/** A remote Delete now as it leaves this client (HostClient.command adds reqId and the request key). */
export interface RemoteRunFrame {
  readonly type: "run_storage_cleanup";
  readonly background: true;
  readonly machine: MachineRef;
}

export interface RemoteStorageTransport {
  readonly isOpen: () => boolean;
  /** host_status.remoteStorage: null before the first status. */
  readonly capability: () => boolean | null;
  readonly send: (frame: ClientFrame) => void;
  readonly nextSubId: (prefix: string) => string;
  readonly newKey: () => string;
  readonly command: (frame: RemoteRunFrame, clientRequestId: string) => Promise<RemoteStorageCommandResult>;
}

const NO_FEED: RemoteStorageCleanupFeed = Object.freeze({ ready: false, report: null, run: null, refusal: null });
/** How long an unreachable machine's feed waits before it asks again. */
export const REMOTE_STORAGE_RETRY_MS = 5_000;
/** Answers that leave the outcome open: the run may or may not have started on the target. */
const OPEN_OUTCOME_REASONS = new Set(["remote_unreachable", "remote_outdated", "identity_changed", "no_answer", "disconnected"]);

export function remoteStorageOutdatedError(machine: MachineRef): CommandError {
  return remoteOutdatedCommandError(
    `This host runs an older GOAT 2; update it to manage storage on ${remoteMachineLabel(machine)}.`,
  );
}

interface Slot<Handle> {
  machine: MachineRef;
  subId: string | null;
  feed: RemoteStorageCleanupFeed;
  watchers: Set<(feed: RemoteStorageCleanupFeed) => void>;
  runEnds: Map<string, StorageCleanupRun>;
  highest: number;
  retry: { readonly handle: Handle } | null;
}

export class RemoteStorageCleanupRegistry<Handle = unknown> {
  private readonly slots = new Map<string, Slot<Handle>>();
  private readonly subToKey = new Map<string, string>();
  /** Request keys of remote runs whose answer has not come from the target yet, by machine. */
  private readonly pendingKeys = new Map<string, string>();

  private readonly transport: RemoteStorageTransport;
  private readonly timers: TimerPort<Handle>;

  constructor(transport: RemoteStorageTransport, timers: TimerPort<Handle>) {
    this.transport = transport;
    this.timers = timers;
  }

  watch(machine: MachineRef, cb: (feed: RemoteStorageCleanupFeed) => void): () => void {
    const slot = this.slotFor(machine);
    slot.watchers.add(cb);
    if (slot.watchers.size === 1) this.start(slot);
    else cb(slot.feed);
    return () => {
      const current = this.slots.get(machine.nodeId);
      if (!current || !current.watchers.delete(cb) || current.watchers.size > 0) return;
      this.stop(current);
      this.slots.delete(machine.nodeId);
    };
  }

  /** Delete now on `machine`: answered once the target ends the run (ok with its report, or the run's error). */
  async run(machine: MachineRef): Promise<RemoteStorageCommandResult> {
    if (this.transport.capability() !== true) {
      return { type: "command_result", reqId: "", ok: false, error: remoteStorageOutdatedError(machine) };
    }
    const key = this.pendingKeys.get(machine.nodeId) ?? this.transport.newKey();
    this.pendingKeys.set(machine.nodeId, key);
    const result = await this.transport.command({ type: "run_storage_cleanup", background: true, machine }, key);
    const release = () => {
      if (this.pendingKeys.get(machine.nodeId) === key) this.pendingKeys.delete(machine.nodeId);
    };
    const open = !result.ok && (result.error?.code === "unknown_outcome" || OPEN_OUTCOME_REASONS.has(result.error?.reason ?? ""));
    const run = result.ok ? result.value?.storageCleanupRun : undefined;
    if (!result.ok || !run) {
      if (!open) release();
      return result;
    }
    const ended = run.state === "finished" ? run : await this.waitForEnd(machine, run);
    if (ended === null) {
      return { type: "command_result", reqId: result.reqId, ok: false, error: { code: "unknown_outcome", reason: "no_answer", message: `Lost touch with ${remoteMachineLabel(machine)} while cleanup ran; it may still finish. Check before trying again.`, retryable: false } };
    }
    release();
    if (ended.error) {
      return { type: "command_result", reqId: result.reqId, ok: false, error: { code: "internal", reason: "cleanup_failed", message: ended.error, retryable: true } };
    }
    const feed = this.slots.get(machine.nodeId)?.feed;
    const report = feed?.report && feed.report.runId === ended.runId ? feed.report : null;
    const { storageCleanupReport: _accepted, ...value } = result.value ?? {};
    return { ...result, value: { ...value, storageCleanupRun: ended, ...(report ? { storageCleanupReport: report } : {}) } };
  }

  /** True while a remote run on `machine` waits for the target's answer (its key is kept for a retry). */
  hasPendingRun(machine: MachineRef): boolean {
    return this.pendingKeys.has(machine.nodeId);
  }

  handleFrame(frame: HostFrame): boolean {
    if (frame.type !== "storage_cleanup_report" && frame.type !== "storage_cleanup_run" && frame.type !== "error") return false;
    const subId = "subId" in frame ? frame.subId : undefined;
    if (subId === undefined || subId === null) return false;
    const key = this.subToKey.get(subId);
    if (key === undefined) return false;
    const slot = this.slots.get(key);
    if (!slot || slot.subId !== subId) return true;
    if (frame.type === "storage_cleanup_report") {
      this.publish(slot, { ready: true, report: frame.report ?? null, refusal: null });
    } else if (frame.type === "storage_cleanup_run") {
      slot.highest = Math.max(slot.highest, frame.run.number);
      if (frame.run.state === "finished") {
        slot.runEnds.delete(frame.run.runId);
        slot.runEnds.set(frame.run.runId, frame.run);
        for (const id of slot.runEnds.keys()) {
          if (slot.runEnds.size <= 32) break;
          slot.runEnds.delete(id);
        }
      }
      this.publish(slot, { ready: true, run: frame.run, refusal: null });
    } else {
      this.subToKey.delete(subId);
      slot.subId = null;
      this.resetRuns(slot);
      this.publish(slot, { ...NO_FEED, refusal: frame.message || frame.code });
      // An unreachable machine may come back, and a restarted one starts its feed over: ask again while watched.
      if ((frame.code === "remote_unreachable" || frame.code === "remote_restarted") && slot.watchers.size > 0 && slot.retry === null) {
        const handle = this.timers.setTimeout(() => {
          slot.retry = null;
          if (this.slots.get(key) === slot && slot.watchers.size > 0 && slot.subId === null) this.start(slot);
        }, REMOTE_STORAGE_RETRY_MS);
        slot.retry = { handle };
      }
    }
    return true;
  }

  onOpen(): void {
    for (const slot of this.slots.values()) if (slot.watchers.size > 0) this.start(slot);
  }

  onClosed(): void {
    this.subToKey.clear();
    for (const slot of this.slots.values()) {
      slot.subId = null;
      this.clearRetry(slot);
      this.resetRuns(slot);
      if (slot.watchers.size > 0) this.publish(slot, NO_FEED);
    }
  }

  onCapabilityChanged(): void {
    if (!this.transport.isOpen() || this.transport.capability() === null) return;
    for (const slot of this.slots.values()) if (slot.watchers.size > 0 && slot.subId === null) this.start(slot);
  }

  private slotFor(machine: MachineRef): Slot<Handle> {
    let slot = this.slots.get(machine.nodeId);
    if (!slot) {
      slot = { machine, subId: null, feed: NO_FEED, watchers: new Set(), runEnds: new Map(), highest: 0, retry: null };
      this.slots.set(machine.nodeId, slot);
    } else {
      slot.machine = machine;
    }
    return slot;
  }

  private start(slot: Slot<Handle>): void {
    this.clearRetry(slot);
    if (!this.transport.isOpen()) return this.publish(slot, NO_FEED);
    const cap = this.transport.capability();
    if (cap === null) return this.publish(slot, NO_FEED);
    if (cap === false) return this.publish(slot, { ...NO_FEED, refusal: remoteStorageOutdatedError(slot.machine).message });
    if (slot.subId) this.subToKey.delete(slot.subId);
    const subId = this.transport.nextSubId(`remote-storage-${slot.machine.nodeId}`);
    slot.subId = subId;
    this.subToKey.set(subId, slot.machine.nodeId);
    this.resetRuns(slot);
    this.publish(slot, NO_FEED);
    this.transport.send({ type: "subscribe_storage_cleanup", subId, machine: slot.machine });
  }

  private stop(slot: Slot<Handle>): void {
    this.clearRetry(slot);
    if (slot.subId) {
      this.subToKey.delete(slot.subId);
      if (this.transport.isOpen()) this.transport.send({ type: "unsubscribe", subId: slot.subId });
      slot.subId = null;
    }
  }

  private clearRetry(slot: Slot<Handle>): void {
    if (slot.retry !== null) this.timers.clearTimeout(slot.retry.handle);
    slot.retry = null;
  }

  private resetRuns(slot: Slot<Handle>): void {
    slot.runEnds.clear();
    slot.highest = 0;
  }

  private publish(slot: Slot<Handle>, patch: Partial<RemoteStorageCleanupFeed>): void {
    slot.feed = Object.freeze({ ...slot.feed, ...patch });
    for (const cb of [...slot.watchers]) if (slot.watchers.has(cb)) cb(slot.feed);
  }

  /** Resolves with `run` once the machine's feed shows it ended, or null once its end can no longer arrive: a later
   * run shows up without it, or the feed is refused or closes first. */
  private waitForEnd(machine: MachineRef, run: StorageCleanupRun): Promise<StorageCleanupRun | null> {
    return new Promise((resolve) => {
      let settled = false;
      let registering = true;
      let stop: (() => void) | null = null;
      const settle = (value: StorageCleanupRun | null) => {
        if (settled) return;
        settled = true;
        resolve(value);
        if (stop) void Promise.resolve().then(stop);
      };
      const check = (feed: RemoteStorageCleanupFeed) => {
        const slot = this.slots.get(machine.nodeId);
        const ended = slot?.runEnds.get(run.runId);
        if (ended) return settle(ended);
        if (feed.run?.runId === run.runId && feed.run.state === "finished") return settle(feed.run);
        if (slot && slot.highest > run.number) return settle(null);
        if (!feed.ready && (feed.refusal !== null || !this.transport.isOpen())) settle(null);
      };
      stop = this.watch(machine, (feed) => {
        if (!registering) check(feed);
      });
      registering = false;
      check(this.slots.get(machine.nodeId)?.feed ?? NO_FEED);
      if (settled) void Promise.resolve().then(stop);
    });
  }
}

