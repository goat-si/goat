import type { FleetMachine } from "@goat2/contracts-rs";
import { VISIBLE_IDLE_MACHINES, VISIBLE_MACHINES_MAX, fleetMachineBusy, sameFleetMembers, visibleFleetMachines } from "../fleet.ts";
import { createMachineCounterStore, orderFleetMachines } from "../fleetCounters.ts";
import { MachineInterestCoordinator, type MachineInterestSink } from "../machineInterest.ts";

export { VISIBLE_IDLE_MACHINES, VISIBLE_MACHINES_MAX, fleetMachineBusy, visibleFleetMachines };

export interface MobileExecutionSettings {
  readonly canWrite: boolean;
  readonly defaultExecutionMachine?: string;
  readonly executionMachineReadFailed?: true;
}

/** The applied session of each environment; a candidate socket is not in it until the supervisor chooses it. */
const currentSessions = new Map<string, FleetInterestSession>();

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
  }

  invalidateFleet(): void {
    if (this.homeNodeId === undefined) return;
    this.homeNodeId = undefined;
  }

  /** Plane ① counter order for this socket's fleet: every frame is ordered here, before it is published. */
  private readonly counters = createMachineCounterStore();
  private readonly visible = new Map<string, () => void>();
  private closed = false;

  constructor(
    environmentId: string,
    localNodeId: string,
    sink: MachineInterestSink,
    initial: "applied" | "candidate" = "applied",
  ) {
    this.environmentId = environmentId;
    this.localNodeId = localNodeId;
    // The phone opens a machine once per connection: coming back from the background restores its level only.
    this.coordinator = new MachineInterestCoordinator(sink, { openMachineOnce: "per-connection" });
    this.coordinator.onOpen();
    if (initial === "applied") this.apply();
  }

  /** A candidate folds frames and holds interest on its own socket until the supervisor chooses it. */
  apply(): void {
    if (!this.candidate) return;
    this.candidate = false;
    currentSessions.set(this.environmentId, this);
  }

  update(incoming: ReadonlyArray<FleetMachine>, homeNodeId: string | null = null): void {
    if (!this.candidate && !this.current) return;
    const machines = orderFleetMachines(this.counters, incoming, Date.now());
    const changed = this.homeNodeId !== homeNodeId || !sameFleetMembers(this.machines, machines);
    this.machines = machines;
    if (!changed) return;
    this.homeNodeId = homeNodeId;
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
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.candidate = false;
    this.coordinator.onClosed();
    if (this.current) currentSessions.delete(this.environmentId);
  }
}
