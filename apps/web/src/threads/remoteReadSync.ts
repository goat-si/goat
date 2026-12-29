// A remote thread's read state lives on the machine that owns it (mark_read with its machine), so the person's
// desktop, phone and reloads all see the same read state. When that machine cannot take the read right now (offline,
// or an older GOAT 2 without remote read state), the read stays on this device, the person is told once per machine,
// and the read is sent again until the machine has it.
import { MARK_READ_MANY_MAX } from "@goat2/contracts-rs";
import { sendReadMarkBatch } from "@goat2/client/read-marks";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import type { ThreadCard } from "../host/wire.ts";
import { changedCardKeys, isPublishedReplacement } from "../host/cardRevisions.ts";
import { webT } from "../i18n/index.ts";

export type RemoteReadFailure = "pending" | "local_only" | "failed";

/** A read that could not land now is tried again after this long (and whenever its machine's cards change). */
export const REMOTE_READ_RETRY_MS = 30_000;
/** Commands with remote read marks on the way at once, across machines: each opens a Pen stream to its machine. */
export const MAX_REMOTE_READS_IN_FLIGHT = 4;

/** Remote reads that no person made (readByPerson): sent as such, and never in one command with a person's own. */
const unattended = new Set<string>();
export function attendRemoteReads(keys: readonly string[], attended: boolean): void {
  for (const key of keys) if (attended) unattended.delete(key); else unattended.add(key);
}

interface RemoteReadCard {
  readonly id: string;
  readonly machine?: { readonly nodeId: string; readonly name: string } | null | undefined;
  readonly unread?: boolean | undefined;
}

/** Refusals that will not change by trying again (the thread is gone, the frame or the person is refused). */
const REFUSED_CODES: ReadonlySet<string> = new Set(["not_found", "invalid_request", "invalid_argument", "permission_denied"]);

/**
 * Why a remote mark_read did not land: kept here (an older machine), a refusal, or else retried later. Anything not a
 * definite refusal is retried, timeouts and unknown outcomes included (mark_read is idempotent).
 */
export function classifyRemoteReadFailure(error: NonNullable<CommandResult["error"]> | undefined): RemoteReadFailure {
  if (!error) return "pending";
  if (error.reason === "remote_outdated") return "local_only";
  return REFUSED_CODES.has(error.code) ? "failed" : "pending";
}

/** The command that carries a machine's batch, as RemoteReadSync names it. */
const batchOf = (nodeId: string) => "batch:" + nodeId;

export function remoteReadNotice(failure: RemoteReadFailure, machineName: string): string {
  switch (failure) {
    case "pending":
      return webT("thread.read.pending", { machine: machineName });
    case "local_only":
      return webT("thread.read.localOnly", { machine: machineName });
    case "failed":
      return webT("thread.read.failed", { machine: machineName });
  }
}

/**
 * Which remote reads still need sending, by the thread's store key and the read position this device has for it: a
 * read is pending until its machine confirmed that position. One send at a time per thread and at most
 * MAX_REMOTE_READS_IN_FLIGHT in all; after a machine could not be reached, none of its reads is tried for
 * REMOTE_READ_RETRY_MS. A machine too old for remote read marks is not asked again this session, and a read the
 * machine refused is not sent again at that position.
 */
export class RemoteReadSync {
  private readonly confirmed = new Map<string, number>();
  private readonly refused = new Map<string, number>();
  /** Threads on the way, with the command that carries each one (the thread's own key, or its machine's batch). */
  private readonly sending = new Map<string, string>();
  /** Machines that do not take mark_read_many: their reads go one by one. */
  private readonly unbatched = new Set<string>();
  private readonly failedAt = new Map<string, number>();
  private readonly machineFailedAt = new Map<string, number>();
  private readonly outdated = new Set<string>();
  private readonly told = new Set<string>();

  needsSync(key: string, card: RemoteReadCard, position: { readonly seq: number } | undefined, now: number): boolean {
    const machine = card.machine;
    if (!machine || card.unread !== true || position === undefined) return false;
    if (position.seq <= (this.confirmed.get(key) ?? -1)) return false;
    if (position.seq <= (this.refused.get(key) ?? -1)) return false;
    if (this.sending.has(key) || this.outdated.has(machine.nodeId)) return false;
    const machineFailed = this.machineFailedAt.get(machine.nodeId);
    if (machineFailed !== undefined && now - machineFailed < REMOTE_READ_RETRY_MS) return false;
    const failed = this.failedAt.get(key);
    return failed === undefined || now - failed >= REMOTE_READ_RETRY_MS;
  }

  /** How many more commands may start now. */
  room(): number {
    return Math.max(0, MAX_REMOTE_READS_IN_FLIGHT - new Set(this.sending.values()).size);
  }

  begin(key: string, command: string = key): void {
    this.sending.set(key, command);
  }

  /** Whether this machine's reads may go as one batch. */
  batches(nodeId: string): boolean {
    return !this.unbatched.has(nodeId);
  }

  /** One batch per machine at a time: reads made meanwhile collect for the next one. */
  batchOnTheWay(nodeId: string): boolean {
    for (const command of this.sending.values()) if (command === batchOf(nodeId)) return true;
    return false;
  }

  /** The machine did not take the batch and marked nothing: its reads are pending again, one by one from now on. */
  batchRefused(nodeId: string, keys: readonly string[]): void {
    this.unbatched.add(nodeId);
    for (const key of keys) this.sending.delete(key);
  }

  /** The machine took the read up to seq: a later outage is told again. */
  synced(key: string, nodeId: string, seq: number): void {
    this.sending.delete(key);
    this.failedAt.delete(key);
    this.machineFailedAt.delete(nodeId);
    this.confirmed.set(key, Math.max(seq, this.confirmed.get(key) ?? -1));
    this.told.delete(nodeId + ":pending");
  }

  /** Records a failure; returns the notice to show, once per machine and kind. */
  failed(key: string, machine: { readonly nodeId: string; readonly name: string }, failure: RemoteReadFailure, now: number, seq: number): string | null {
    this.sending.delete(key);
    if (failure === "pending") {
      this.failedAt.set(key, now);
      this.machineFailedAt.set(machine.nodeId, now);
    } else {
      this.failedAt.delete(key);
    }
    if (failure === "local_only") this.outdated.add(machine.nodeId);
    if (failure === "failed") this.refused.set(key, Math.max(seq, this.refused.get(key) ?? -1));
    const tag = machine.nodeId + ":" + failure;
    if (this.told.has(tag)) return null;
    this.told.add(tag);
    return remoteReadNotice(failure, machine.name);
  }

  /** Whether any read is waiting for a retry (the caller keeps a timer only then). */
  hasRetries(): boolean {
    return this.failedAt.size > 0;
  }
}

interface RemoteReadClient {
  readAttended(): boolean;
  command(body: CommandBody, clientRequestId?: string, options?: { readonly timeoutMs?: number }): Promise<CommandResult>;
}

/** This host waits up to 30 s for another machine's answer; a shorter wait here would send the whole batch again. */
const REMOTE_BATCH_TIMEOUT_MS = 40_000;

/** Shown once when this device's own host is too old to forward remote read marks. */
export const hostWithoutRemoteReadsNotice = () => webT("thread.read.hostOld");

/** Sends one remote read mark (the position this device read) to the machine that owns the thread. */
export function sendRemoteRead(
  client: RemoteReadClient,
  sync: RemoteReadSync,
  key: string,
  card: RemoteReadCard,
  seq: number,
  notify: (message: string) => void,
  now: () => number = Date.now,
): Promise<void> {
  const machine = card.machine;
  if (!machine) return Promise.resolve();
  sync.begin(key);
  const body = { type: "mark_read", threadId: card.id, seq, machine: { nodeId: machine.nodeId, name: machine.name }, ...(unattended.has(key) && client.readAttended() ? { attended: false } : {}) } as CommandBody;
  return client.command(body).then((r) => {
    if (r.ok) { sync.synced(key, machine.nodeId, seq); return; }
    const notice = sync.failed(key, machine, classifyRemoteReadFailure(r.error), now(), seq);
    if (notice !== null) notify(notice);
  });
}

export interface PendingRemoteRead<C extends RemoteReadCard = RemoteReadCard> {
  readonly key: string;
  readonly card: C;
  readonly seq: number;
}

/** Which reads may go now: one command per read, or with `batch` one per machine for up to MARK_READ_MANY_MAX. */
class RemoteReadPick<C extends RemoteReadCard> {
  readonly reads: Array<PendingRemoteRead<C>> = [];
  private readonly perMachine = new Map<string, number>();
  private readonly sync: RemoteReadSync;
  private readonly batch: boolean;
  private room: number;
  constructor(sync: RemoteReadSync, batch: boolean) {
    this.sync = sync;
    this.batch = batch;
    this.room = sync.room();
  }

  /** No later read can go either. */
  full(): boolean { return this.room === 0 && !this.batch; }

  add(key: string, card: C, nodeId: string, seq: number): void {
    const batched = this.batch && this.sync.batches(nodeId);
    const taken = this.perMachine.get(nodeId) ?? 0;
    if (!batched || taken === 0) {
      if (this.room === 0 || (batched && this.sync.batchOnTheWay(nodeId))) return;
      this.room -= 1;
    } else if (taken === MARK_READ_MANY_MAX) return;
    this.perMachine.set(nodeId, taken + 1);
    this.reads.push({ key, card, seq });
  }
}

/** The picked reads as commands: one machine's reads together where it takes a batch, else one each. */
export function remoteReadCommands<C extends RemoteReadCard>(reads: ReadonlyArray<PendingRemoteRead<C>>, sync: RemoteReadSync, batch: boolean): Array<Array<PendingRemoteRead<C>>> {
  const commands = new Map<string, Array<PendingRemoteRead<C>>>();
  for (const read of reads) {
    const nodeId = read.card.machine?.nodeId ?? "";
    const id = batch && sync.batches(nodeId) ? batchOf(nodeId) + unattended.has(read.key) : "read:" + read.key;
    const command = commands.get(id);
    if (command) command.push(read); else commands.set(id, [read]);
  }
  return [...commands.values()];
}

/** Sends one machine's reads as one mark_read_many. A machine that does not take it gets single reads on the next pass. */
export async function sendRemoteReads(
  client: RemoteReadClient,
  sync: RemoteReadSync,
  reads: readonly PendingRemoteRead[],
  notify: (message: string) => void,
  now: () => number = Date.now,
): Promise<void> {
  const [first] = reads;
  const machine = first?.card.machine;
  if (!first || !machine) return;
  if (reads.length === 1) return sendRemoteRead(client, sync, first.key, first.card, first.seq, notify, now);
  for (const { key } of reads) sync.begin(key, batchOf(machine.nodeId));
  const errors = await sendReadMarkBatch(client, reads.map(({ card, seq }) => ({ threadId: card.id, seq })), { nodeId: machine.nodeId, name: machine.name }, REMOTE_BATCH_TIMEOUT_MS, unattended.has(first.key) && client.readAttended());
  if (errors === "refused") { sync.batchRefused(machine.nodeId, reads.map(({ key }) => key)); return; }
  reads.forEach(({ key, seq }, i) => {
    const error = errors[i];
    if (error === null) { sync.synced(key, machine.nodeId, seq); return; }
    const notice = sync.failed(key, machine, classifyRemoteReadFailure(error), now(), seq);
    if (notice !== null) notify(notice);
  });
}

/** Remote reads made on this device that their machine has not confirmed (cards keyed as the store keys them). */
export function pendingRemoteReads<C extends RemoteReadCard>(
  cards: Readonly<Record<string, C>>,
  positions: Readonly<Record<string, { readonly seq: number }>>,
  sync: RemoteReadSync,
  now: number,
  batch = false,
): Array<PendingRemoteRead<C>> {
  const pick = new RemoteReadPick<C>(sync, batch);
  for (const [key, card] of Object.entries(cards)) {
    if (pick.full()) break;
    const position = positions[key];
    if (card.machine && position && sync.needsSync(key, card, position, now)) pick.add(key, card, card.machine.nodeId, position.seq);
  }
  return pick.reads;
}

/** Per-consumer index: preserve store order, while evaluating transient send state on every pass. */
export function createPendingRemoteReads(positions: Readonly<Record<string, { readonly seq: number }>>) {
  let previous: Readonly<Record<string, ThreadCard>> | undefined;
  const order = new Map<string, number>();
  const candidates = new Map<string, number>();
  let keys: string[] = [];
  const eligible = (card: ThreadCard | undefined) => !!card?.machine && card.unread === true;
  const rebuild = (cards: Readonly<Record<string, ThreadCard>>) => {
    order.clear();
    candidates.clear();
    for (const key of Object.keys(cards)) {
      const rank = order.size;
      order.set(key, rank);
      if (eligible(cards[key])) candidates.set(key, rank);
    }
    keys = [...candidates.keys()];
  };
  return (cards: Readonly<Record<string, ThreadCard>>, sync: RemoteReadSync, now: number, batch = false) => {
    if (cards !== previous) {
      const changes = previous && changedCardKeys(previous, cards);
      if (!changes || changes.some((key) => !order.has(key) || !Object.hasOwn(cards, key))) rebuild(cards);
      else {
        let changed = false;
        for (const key of changes) {
          if (eligible(cards[key])) {
            const rank = order.get(key);
            if (rank !== undefined && !candidates.has(key)) { candidates.set(key, rank); changed = true; }
          } else if (candidates.delete(key)) changed = true;
        }
        if (changed) keys = [...candidates].sort((a, b) => a[1] - b[1]).map(([key]) => key);
      }
    } else if (!isPublishedReplacement(cards)) rebuild(cards);
    previous = cards;
    const pick = new RemoteReadPick<ThreadCard>(sync, batch);
    for (const key of keys) {
      if (pick.full()) break;
      const card = cards[key];
      const position = positions[key];
      if (card?.machine && position && sync.needsSync(key, card, position, now)) pick.add(key, card, card.machine.nodeId, position.seq);
    }
    return pick.reads;
  };
}
