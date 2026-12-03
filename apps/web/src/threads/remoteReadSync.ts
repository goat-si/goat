// A remote thread's read state lives on the machine that owns it (mark_read with its machine), so the person's
// desktop, phone and reloads all see the same read state. When that machine cannot take the read right now (offline,
// or an older GOAT 2 without remote read state), the read stays on this device, the person is told once per machine,
// and the read is sent again whenever that machine's cards come back.
import type { CommandBody, CommandResult } from "../host/wire.ts";

export type RemoteReadFailure = "pending" | "local_only" | "failed";

interface RemoteReadCard {
  readonly id: string;
  readonly machine?: { readonly nodeId: string; readonly name: string } | null | undefined;
  readonly appliedSeq: number;
  readonly unread?: boolean | undefined;
}

/** Why a remote mark_read did not land: retried later, kept here, or a real refusal. */
export function classifyRemoteReadFailure(error: NonNullable<CommandResult["error"]> | undefined): RemoteReadFailure {
  if (!error) return "pending";
  if (error.reason === "remote_outdated") return "local_only";
  if (error.retryable || error.reason === "peer_unreachable" || error.reason === "not_connected" || error.reason === "unknown_outcome")
    return "pending";
  return "failed";
}

export function remoteReadNotice(failure: RemoteReadFailure, machineName: string): string {
  switch (failure) {
    case "pending":
      return "Marked read here. " + machineName + " is not reachable now; the read mark syncs when it is back.";
    case "local_only":
      return "Marked read on this device only. Update " + machineName + " to share read marks with it.";
    case "failed":
      return machineName + " did not take the read mark; it stays read on this device only.";
  }
}

/**
 * Which remote reads still need sending. A card the owning machine still reports unread, while this device has read
 * it up to that point, is sent once per card version: a card that comes back after its machine reconnects is a new
 * object, so a read that could not be delivered is tried again then.
 */
export class RemoteReadSync {
  private readonly sent = new WeakSet<object>();
  private readonly outdated = new Set<string>();
  private readonly told = new Set<string>();

  needsSync(card: RemoteReadCard, position: { readonly seq: number } | undefined): boolean {
    const machine = card.machine;
    if (!machine || card.unread !== true || position === undefined || position.seq < card.appliedSeq) return false;
    return !this.sent.has(card) && !this.outdated.has(machine.nodeId);
  }

  /** Records that this card version is being sent (so the reconcile pass and Mark read do not both send it). */
  claim(card: RemoteReadCard): void {
    this.sent.add(card);
  }

  /** The machine took a read: a later outage is told again. */
  synced(nodeId: string): void {
    this.told.delete(nodeId + ":pending");
  }

  /** Records a failure; returns the notice to show, once per machine and kind. */
  failed(machine: { readonly nodeId: string; readonly name: string }, failure: RemoteReadFailure): string | null {
    if (failure === "local_only") this.outdated.add(machine.nodeId);
    const key = machine.nodeId + ":" + failure;
    if (this.told.has(key)) return null;
    this.told.add(key);
    return remoteReadNotice(failure, machine.name);
  }
}

interface RemoteReadClient {
  command(body: CommandBody): Promise<CommandResult>;
}

/** Sends one remote read mark to the machine that owns the thread; the person is told once if it cannot land now. */
export function sendRemoteRead(client: RemoteReadClient, sync: RemoteReadSync, card: RemoteReadCard, notify: (message: string) => void): Promise<void> {
  const machine = card.machine;
  if (!machine) return Promise.resolve();
  sync.claim(card);
  const body = { type: "mark_read", threadId: card.id, seq: card.appliedSeq, machine: { nodeId: machine.nodeId, name: machine.name } } as CommandBody;
  return client.command(body).then((r) => {
    if (r.ok) { sync.synced(machine.nodeId); return; }
    const notice = sync.failed(machine, classifyRemoteReadFailure(r.error));
    if (notice !== null) notify(notice);
  });
}

/** Remote reads made on this device that their machine still shows unread (cards keyed as the store keys them). */
export function pendingRemoteReads<C extends RemoteReadCard>(cards: Readonly<Record<string, C>>, positions: Readonly<Record<string, { readonly seq: number }>>, sync: RemoteReadSync): C[] {
  return Object.entries(cards).filter(([key, card]) => card.machine && sync.needsSync(card, positions[key])).map(([, card]) => card);
}
