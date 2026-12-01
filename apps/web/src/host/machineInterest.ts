import type { MachineInterest, MachineRef } from "@goat2/contracts-rs";

export type ElevatedMachineInterest = "focus" | "visible";

export interface MachineInterestHoldOptions {
  /** Also send `open_machine` once per elevated session so the host dials/reuses the link and fetches status. */
  readonly open?: boolean;
}

export interface MachineInterestSink {
  readonly openMachine: (machine: MachineRef) => void;
  readonly setMachineInterest: (machine: MachineRef, level: MachineInterest) => void;
}

interface MachineHold {
  readonly machine: MachineRef;
  readonly level: ElevatedMachineInterest;
  readonly open: boolean;
}

interface MachineEntry {
  machine: MachineRef;
  readonly holds: Set<MachineHold>;
  /** Last elevated level sent on the current open WebSocket connection, or null when at "summary". */
  sentLevel: ElevatedMachineInterest | null;
  /** Whether `open_machine` was already sent on the current open connection for this elevated session. */
  opened: boolean;
}

function effectiveLevel(entry: MachineEntry, hidden: boolean): ElevatedMachineInterest | null {
  if (hidden || entry.holds.size === 0) return null;
  for (const h of entry.holds) {
    if (h.level === "focus") return "focus";
  }
  return "visible";
}

function wantsOpen(entry: MachineEntry, hidden: boolean): boolean {
  if (hidden || entry.holds.size === 0) return false;
  for (const h of entry.holds) {
    if (h.open) return true;
  }
  return false;
}

/**
 * Ref-counted / folded per-machine UI interest coordinator for Pen 2 remote links.
 *
 * - Keeps unselected machines at `"summary"` (never bulk-subscribing 100 machines).
 * - Folds overlapping UI holds (`"focus"` > `"visible"` > `"summary"`) per `machine.nodeId`.
 * - Deduplicates `open_machine` and `set_machine_interest` frames per WebSocket connection.
 * - Demotes only currently elevated machines to `"summary"` when the document becomes hidden,
 *   and restores only currently held machines when visible again or after a WebSocket reconnect.
 */
export class MachineInterestCoordinator {
  private readonly sink: MachineInterestSink;
  private readonly entries = new Map<string, MachineEntry>();
  private connected = false;
  private hidden: boolean;

  constructor(sink: MachineInterestSink, options?: { readonly initialHidden?: boolean }) {
    this.sink = sink;
    this.hidden = options?.initialHidden ?? false;
  }

  hold(
    machine: MachineRef,
    level: ElevatedMachineInterest,
    options?: MachineInterestHoldOptions,
  ): () => void {
    const nodeId = machine.nodeId;
    let entry = this.entries.get(nodeId);
    if (!entry) {
      entry = { machine, holds: new Set(), sentLevel: null, opened: false };
      this.entries.set(nodeId, entry);
    } else {
      entry.machine = machine;
    }

    const token: MachineHold = { machine, level, open: options?.open === true };
    entry.holds.add(token);
    this.syncEntry(nodeId, entry);

    let released = false;
    return () => {
      if (released) return;
      released = true;
      const current = this.entries.get(nodeId);
      if (!current) return;
      current.holds.delete(token);
      this.syncEntry(nodeId, current);
    };
  }

  setDocumentHidden(hidden: boolean): void {
    if (this.hidden === hidden) return;
    this.hidden = hidden;
    if (!this.connected) return;
    for (const [nodeId, entry] of [...this.entries]) {
      this.syncEntry(nodeId, entry);
    }
  }

  onOpen(): void {
    this.connected = true;
    if (this.hidden) return;
    for (const [nodeId, entry] of [...this.entries]) {
      this.syncEntry(nodeId, entry);
    }
  }

  onClosed(): void {
    this.connected = false;
    for (const [nodeId, entry] of [...this.entries]) {
      entry.sentLevel = null;
      entry.opened = false;
      if (entry.holds.size === 0) {
        this.entries.delete(nodeId);
      }
    }
  }

  private syncEntry(nodeId: string, entry: MachineEntry): void {
    if (!this.connected) {
      if (entry.holds.size === 0) {
        this.entries.delete(nodeId);
      }
      return;
    }

    const desired = effectiveLevel(entry, this.hidden);
    if (desired === null) {
      if (entry.sentLevel !== null || entry.opened) {
        entry.sentLevel = null;
        entry.opened = false;
        this.sink.setMachineInterest(entry.machine, "summary");
      }
      if (entry.holds.size === 0) {
        this.entries.delete(nodeId);
      }
      return;
    }

    const openRequested = wantsOpen(entry, this.hidden);
    if (openRequested && !entry.opened) {
      entry.opened = true;
      this.sink.openMachine(entry.machine);
    }
    if (entry.sentLevel !== desired) {
      entry.sentLevel = desired;
      this.sink.setMachineInterest(entry.machine, desired);
    }
  }
}
