// Parity-Pair: crates/goat2-client-core/src/supervisor/machine_interest.rs
import type { MachineInterest, MachineRef } from "@goat2/contracts-rs";
import type { HostTransportPort } from "./ports.ts";

export type ElevatedMachineInterest = "focus" | "visible";

/** The level a machine's held interest folds to; a hold above summary is always focus or visible. */
export type FoldedMachineInterest = ElevatedMachineInterest | "summary";

/**
 * Folds the levels held on one machine to the level the host should see: `"focus"` over `"visible"` over
 * `"summary"`. A hidden client (backgrounded document or app) holds nothing above summary. The coordinator and the
 * phone's socket governor both decide a machine's level with this rule.
 */
export function foldMachineInterest(
  levels: Iterable<ElevatedMachineInterest>,
  options?: { readonly hidden?: boolean },
): FoldedMachineInterest {
  if (options?.hidden === true) return "summary";
  let folded: FoldedMachineInterest = "summary";
  for (const level of levels) {
    if (level === "focus") return "focus";
    folded = "visible";
  }
  return folded;
}

export interface MachineInterestHoldOptions {
  /** Also send `open_machine` so the host dials/reuses the link and fetches status (see {@link OpenMachineOnce}). */
  readonly open?: boolean;
}

export interface MachineInterestSink {
  readonly openMachine: (machine: MachineRef) => void;
  readonly setMachineInterest: (machine: MachineRef, level: MachineInterest) => void;
}

/**
 * How often a held machine gets `open_machine` on one connection.
 *
 * - `"per-elevation"` (Web/Desktop): once per elevated session. Dropping to summary (last hold released, or the
 *   document hidden) ends the session, so the next elevation opens the machine again.
 * - `"per-connection"` (phone): once per WebSocket connection. Dropping to summary keeps the machine opened, so
 *   coming back from the background or re-selecting it restores its level without a second `open_machine`.
 */
export type OpenMachineOnce = "per-elevation" | "per-connection";

export interface MachineInterestCoordinatorOptions {
  readonly initialHidden?: boolean;
  /** Defaults to `"per-elevation"`. */
  readonly openMachineOnce?: OpenMachineOnce;
}

/** The frames a machine-interest sink sends; the platform transport adds request ids. */
export type MachineInterestFrame =
  | { readonly type: "open_machine"; readonly machine: MachineRef }
  | { readonly type: "set_machine_interest"; readonly machine: MachineRef; readonly level: MachineInterest };

/** A sink that sends each coordinator decision as its `open_machine` / `set_machine_interest` frame. */
export function machineInterestSinkFromTransport(
  transport: HostTransportPort<MachineInterestFrame>,
): MachineInterestSink {
  return {
    openMachine: (machine) => transport.send({ type: "open_machine", machine }),
    setMachineInterest: (machine, level) => transport.send({ type: "set_machine_interest", machine, level }),
  };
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
  /** Whether `open_machine` was already sent on the current connection (for this elevated session when per-elevation). */
  opened: boolean;
}

function holdLevels(entry: MachineEntry): Iterable<ElevatedMachineInterest> {
  return [...entry.holds].map((hold) => hold.level);
}

function effectiveLevel(entry: MachineEntry, hidden: boolean): ElevatedMachineInterest | null {
  const folded = foldMachineInterest(holdLevels(entry), { hidden });
  return folded === "summary" ? null : folded;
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
  private readonly openPerElevation: boolean;
  private connected = false;
  private hidden: boolean;

  constructor(sink: MachineInterestSink, options?: MachineInterestCoordinatorOptions) {
    this.sink = sink;
    this.hidden = options?.initialHidden ?? false;
    this.openPerElevation = (options?.openMachineOnce ?? "per-elevation") === "per-elevation";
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
      // Per-elevation: an opened machine still at summary is demoted (and forgets it was opened) once more.
      if (entry.sentLevel !== null || (this.openPerElevation && entry.opened)) {
        entry.sentLevel = null;
        if (this.openPerElevation) entry.opened = false;
        this.sink.setMachineInterest(entry.machine, "summary");
      }
      // Per-connection: an opened machine keeps its entry so a later hold on this connection does not reopen it.
      if (entry.holds.size === 0 && !entry.opened) {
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
