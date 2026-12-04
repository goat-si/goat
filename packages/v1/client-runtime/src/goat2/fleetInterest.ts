import type { FleetMachine, MachineRef } from "@goat2/contracts-rs";
import { MachineInterestCoordinator, type MachineInterestSink } from "./machineInterest.ts";

export interface MobileFleetSnapshot {
  readonly environmentId: string;
  readonly localNodeId: string;
  readonly machines: ReadonlyArray<FleetMachine>;
}

const sessions = new Set<FleetInterestSession>();
const listeners = new Set<() => void>();
let snapshots: ReadonlyArray<MobileFleetSnapshot> = [];
let hidden = false;
let selected: { environmentId: string; nodeId: string } | null = null;

/**
 * What the phone shows of a machine: who it is and whether it is online. A reading-only change (lastSeenAt, CPU) of
 * any machine used to republish the whole list and re-render every list reading it (PERF fleet).
 */
function sameMembers(a: ReadonlyArray<FleetMachine>, b: ReadonlyArray<FleetMachine>): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const left = a[i]?.status;
    const right = b[i]?.status;
    if (
      left?.machine.nodeId !== right?.machine.nodeId ||
      left?.machine.name !== right?.machine.name ||
      left?.state !== right?.state
    )
      return false;
  }
  return true;
}

function publish() {
  snapshots = [...sessions].map((session) => ({
    environmentId: session.environmentId,
    localNodeId: session.localNodeId,
    machines: session.machines,
  }));
  for (const listener of listeners) listener();
}

export function getMobileFleetSnapshots(): ReadonlyArray<MobileFleetSnapshot> {
  return snapshots;
}
export function subscribeMobileFleetSnapshots(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
export function setMobileFleetHidden(value: boolean): void {
  hidden = value;
  for (const session of sessions) session.setHidden(value);
}
export function selectMobileFleetMachine(value: typeof selected): void {
  selected = value;
  for (const session of sessions) session.syncFocus();
}

/** One instance belongs to one validated socket, so reconnects re-establish all holds. */
export class FleetInterestSession {
  readonly coordinator: MachineInterestCoordinator;
  readonly environmentId: string;
  readonly localNodeId: string;
  machines: ReadonlyArray<FleetMachine> = [];
  private published = false;
  private readonly visible = new Map<string, () => void>();
  private focus: { nodeId: string; release: () => void } | null = null;

  constructor(environmentId: string, localNodeId: string, sink: MachineInterestSink) {
    this.environmentId = environmentId;
    this.localNodeId = localNodeId;
    this.coordinator = new MachineInterestCoordinator(sink, { initialHidden: hidden });
    sessions.add(this);
    this.coordinator.onOpen();
  }

  update(machines: ReadonlyArray<FleetMachine>): void {
    const changed = !this.published || !sameMembers(this.machines, machines);
    this.machines = machines;
    if (!changed) return;
    this.published = true;
    this.syncFocus();
    // Every remote fleet member stays "visible" whatever its momentary state: peer links flap online/offline under
    // load, and releasing the hold on each flap made the host drop that machine's cards again (live, 2026-12-03).
    // Holding a briefly offline peer costs nothing: the host attaches its link when it is reachable again.
    const visible = machines
      .filter(({ status }) => status.machine.nodeId !== this.localNodeId)
      .slice(0, 8);
    const ids = new Set(visible.map(({ status }) => status.machine.nodeId));
    for (const [id, release] of this.visible)
      if (!ids.has(id)) {
        release();
        this.visible.delete(id);
      }
    for (const { status } of visible)
      if (!this.visible.has(status.machine.nodeId)) {
        this.visible.set(status.machine.nodeId, this.coordinator.hold(status.machine, "visible"));
      }
    publish();
  }

  setHidden(value: boolean): void {
    this.coordinator.setDocumentHidden(value);
  }

  syncFocus(): void {
    const machine: MachineRef | undefined =
      selected?.environmentId === this.environmentId
        ? this.machines.find(({ status }) => status.machine.nodeId === selected?.nodeId)?.status
            .machine
        : undefined;
    if (this.focus?.nodeId === machine?.nodeId) return;
    const previous = this.focus;
    this.focus = machine
      ? { nodeId: machine.nodeId, release: this.coordinator.hold(machine, "focus", { open: true }) }
      : null;
    previous?.release();
  }

  close(): void {
    this.coordinator.onClosed();
    sessions.delete(this);
    publish();
  }
}
