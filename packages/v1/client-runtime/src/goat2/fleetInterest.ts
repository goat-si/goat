import type { FleetMachine, MachineRef } from "@goat2/contracts-rs";
import {
  type ElevatedMachineInterest,
  MachineInterestCoordinator,
  type MachineInterestHoldOptions,
  type MachineInterestSink,
} from "@goat2/client";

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

/** A screen's hold on another machine, through the socket of the environment that relays its cards. */
interface ScreenHold {
  readonly environmentId: string;
  readonly machine: MachineRef;
  readonly level: ElevatedMachineInterest;
  readonly options: MachineInterestHoldOptions | undefined;
}
const screenHolds = new Set<ScreenHold>();

/** Remote machines held "visible" when none of them has work: the host's default card-link budget
 * (pen_links.rs DEFAULT_MAX_ACTIVE_LINKS). */
export const VISIBLE_IDLE_MACHINES = 8;
/** Upper bound on visible holds, one ref-counted hold each; the host admits links by its own budget. */
export const VISIBLE_MACHINES_MAX = 128;

/** A machine with running or waiting work: the host's work counts, or its sample's admission (running + waiting). */
export function fleetMachineBusy(machine: FleetMachine): boolean {
  const work = machine.work;
  if (work !== undefined && work.running + work.attention > 0) return true;
  const admission = machine.sample?.admission;
  return admission !== undefined && admission.running + admission.waiting > 0;
}

/**
 * The remote machines the phone holds "visible" so the host relays their cards (docs/lanes/goat2_fleet_scale_100.md,
 * phone row: it used to be the first 8 by node id, so at 23 or 100 machines a machine with running or waiting threads
 * past the 8th never showed). Machines with work come first, every one of them up to VISIBLE_MACHINES_MAX, then idle
 * ones in fleet order fill up to VISIBLE_IDLE_MACHINES. Every other machine stays reachable: the fleet switcher lists
 * all, and selecting one holds it at focus.
 */
export function visibleFleetMachines(
  machines: ReadonlyArray<FleetMachine>,
  localNodeId: string,
): ReadonlyArray<FleetMachine> {
  const busy: FleetMachine[] = [];
  const idle: FleetMachine[] = [];
  for (const machine of machines) {
    if (machine.status.machine.nodeId === localNodeId) continue;
    (fleetMachineBusy(machine) ? busy : idle).push(machine);
  }
  const count = Math.min(VISIBLE_MACHINES_MAX, Math.max(VISIBLE_IDLE_MACHINES, busy.length));
  return [...busy, ...idle].slice(0, count);
}

/**
 * What the phone shows of a machine: who it is, whether it is online, and its running and waiting counts (which decide
 * its hold and its fleet row). A reading-only change (lastSeenAt, CPU) of any machine used to republish the whole list
 * and re-render every list reading it (PERF fleet).
 */
function sameMembers(a: ReadonlyArray<FleetMachine>, b: ReadonlyArray<FleetMachine>): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const leftMachine = a[i];
    const rightMachine = b[i];
    const left = leftMachine?.status;
    const right = rightMachine?.status;
    if (
      left?.machine.nodeId !== right?.machine.nodeId ||
      left?.machine.name !== right?.machine.name ||
      left?.state !== right?.state ||
      leftMachine?.work?.running !== rightMachine?.work?.running ||
      leftMachine?.work?.attention !== rightMachine?.work?.attention ||
      (leftMachine !== undefined && rightMachine !== undefined && fleetMachineBusy(leftMachine) !== fleetMachineBusy(rightMachine))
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

/**
 * Keeps another machine linked while a screen shows something of it that the environment relays (a turn's card for a
 * thread that runs there): the host drops a machine's cards at summary (pen_links.rs). The hold folds with the fleet's
 * own holds on the same socket and comes back after a reconnect. Returns its release.
 */
export function holdMobileMachineInterest(
  environmentId: string,
  machine: MachineRef,
  level: ElevatedMachineInterest,
  options?: MachineInterestHoldOptions,
): () => void {
  const hold: ScreenHold = { environmentId, machine, level, options };
  screenHolds.add(hold);
  for (const session of sessions) session.applyScreenHold(hold);
  return () => {
    if (!screenHolds.delete(hold)) return;
    for (const session of sessions) session.releaseScreenHold(hold);
  };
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
  private readonly screen = new Map<ScreenHold, () => void>();

  constructor(environmentId: string, localNodeId: string, sink: MachineInterestSink) {
    this.environmentId = environmentId;
    this.localNodeId = localNodeId;
    // The phone opens a machine once per connection: coming back from the background restores its level only.
    this.coordinator = new MachineInterestCoordinator(sink, { initialHidden: hidden, openMachineOnce: "per-connection" });
    sessions.add(this);
    this.coordinator.onOpen();
    for (const hold of screenHolds) this.applyScreenHold(hold);
  }

  applyScreenHold(hold: ScreenHold): void {
    if (hold.environmentId !== this.environmentId || this.screen.has(hold)) return;
    this.screen.set(hold, this.coordinator.hold(hold.machine, hold.level, hold.options));
  }

  releaseScreenHold(hold: ScreenHold): void {
    this.screen.get(hold)?.();
    this.screen.delete(hold);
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
    const visible = visibleFleetMachines(machines, this.localNodeId);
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
    this.screen.clear();
    this.coordinator.onClosed();
    sessions.delete(this);
    publish();
  }
}
