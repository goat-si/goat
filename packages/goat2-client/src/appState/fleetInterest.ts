import type { FleetMachine, MachineRef } from "@goat2/contracts-rs";
import { VISIBLE_IDLE_MACHINES, VISIBLE_MACHINES_MAX, fleetMachineBusy, sameFleetMembers, visibleFleetMachines } from "../fleet.ts";
import { createMachineCounterStore, orderFleetMachines } from "../fleetCounters.ts";
import {
  type ElevatedMachineInterest,
  MachineInterestCoordinator,
  type MachineInterestHoldOptions,
  type MachineInterestSink,
} from "../machineInterest.ts";

export { VISIBLE_IDLE_MACHINES, VISIBLE_MACHINES_MAX, fleetMachineBusy, visibleFleetMachines };

export interface MobileFleetSnapshot {
  readonly environmentId: string;
  readonly localNodeId: string;
  readonly homeNodeId?: string | null;
  readonly machines: ReadonlyArray<FleetMachine>;
}

export interface MobileExecutionSettings {
  readonly canWrite: boolean;
  readonly defaultExecutionMachine?: string;
  readonly executionMachineReadFailed?: true;
}

// The same applied phone socket owns both routing inputs. Its pending settings snapshot
// has a fresh identity even if React never rendered an intervening disconnected state.
const sessions = new Set<FleetInterestSession>();
const currentSessions = new Map<string, FleetInterestSession>();
export function getMobileExecutionSettings(environmentId: string | null) {
  return environmentId === null ? undefined : currentSessions.get(environmentId)?.executionSettings;
}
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

function notifyListeners() {
  for (const listener of listeners) listener();
}

function publish() {
  // A different host answering first must not make a pending fleet look empty.
  snapshots = [...currentSessions.values()].flatMap(({ environmentId, localNodeId, homeNodeId, machines }) =>
    homeNodeId === undefined ? [] : [{ environmentId, localNodeId, homeNodeId, machines }],
  );
  notifyListeners();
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
  /** Undefined until the first frame, null when the fleet has no Home. */
  homeNodeId: string | null | undefined;
  executionSettings: { readonly value?: MobileExecutionSettings } = {};
  private candidate = true;

  private get current(): boolean {
    return currentSessions.get(this.environmentId) === this;
  }

  updateExecutionSettings(value: MobileExecutionSettings): void {
    if (!this.candidate && !this.current) return;
    this.executionSettings = { value };
    if (this.current) notifyListeners();
  }

  invalidateFleet(): void {
    if (this.homeNodeId === undefined) return;
    this.homeNodeId = undefined;
    if (this.current) publish();
  }

  /** Plane ① counter order for this socket's fleet: every frame is ordered here, before it is published. */
  private readonly counters = createMachineCounterStore();
  private readonly visible = new Map<string, () => void>();
  private focus: { nodeId: string; release: () => void } | null = null;
  private readonly screen = new Map<ScreenHold, () => void>();

  constructor(
    environmentId: string,
    localNodeId: string,
    sink: MachineInterestSink,
    initial: "applied" | "candidate" = "applied",
  ) {
    this.environmentId = environmentId;
    this.localNodeId = localNodeId;
    // The phone opens a machine once per connection: coming back from the background restores its level only.
    this.coordinator = new MachineInterestCoordinator(sink, { initialHidden: hidden, openMachineOnce: "per-connection" });
    sessions.add(this);
    this.coordinator.onOpen();
    for (const hold of screenHolds) this.applyScreenHold(hold);
    if (initial === "applied") this.apply();
  }

  /** A candidate folds frames and holds interest on its own socket until the supervisor chooses it. */
  apply(): void {
    if (!this.candidate) return;
    this.candidate = false;
    const replacing = currentSessions.has(this.environmentId);
    currentSessions.set(this.environmentId, this);
    if (replacing || this.homeNodeId !== undefined) publish();
    else notifyListeners();
  }

  applyScreenHold(hold: ScreenHold): void {
    if (hold.environmentId !== this.environmentId || this.screen.has(hold)) return;
    this.screen.set(hold, this.coordinator.hold(hold.machine, hold.level, hold.options));
  }

  releaseScreenHold(hold: ScreenHold): void {
    this.screen.get(hold)?.();
    this.screen.delete(hold);
  }

  update(incoming: ReadonlyArray<FleetMachine>, homeNodeId: string | null = null): void {
    if (!this.candidate && !this.current) return;
    const machines = orderFleetMachines(this.counters, incoming, Date.now());
    const changed = this.homeNodeId !== homeNodeId || !sameFleetMembers(this.machines, machines);
    this.machines = machines;
    if (!changed) return;
    this.homeNodeId = homeNodeId;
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
    if (this.current) publish();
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
    if (!sessions.delete(this)) return;
    this.candidate = false;
    this.screen.clear();
    this.coordinator.onClosed();
    if (!this.current) return;
    currentSessions.delete(this.environmentId);
    publish();
  }
}
