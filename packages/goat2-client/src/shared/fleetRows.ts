// Moved from packages/v1 client-runtime state/fleet.ts and state/fleetHeat.ts (Cut 2B): the shape of a Fleet machine
// row and the heat tiers the graph colors it by. v1 fills the contract-typed fields with its branded contract types
// (its FleetMachine is FleetMachineOf over them); the web seam reads them as plain strings.

/** The contract types a Fleet row carries. By default plain strings, and a Boat identity nothing here reads. */
export interface FleetMachineFields {
  readonly environmentId: string;
  readonly driver: string;
  readonly os: string;
  readonly machineKind: string;
  readonly boat: unknown;
}

export type FleetMachineKind = "environment" | "ssh" | "cloud";

export interface FleetAgentOf<F extends FleetMachineFields = FleetMachineFields> {
  /**
   * Provider instance id, or "unknown" for work a dispatcher reported. On a machine several
   * servers share, an instance that differs from the holding server's instance of that id is
   * keyed by its own environment too.
   */
  readonly key: string;
  readonly label: string;
  /** The provider's driver, for its logo; null when unknown. */
  readonly driver: F["driver"] | null;
  readonly running: number;
  readonly attention: number;
  readonly reported: number;
}

export interface FleetMachineOf<F extends FleetMachineFields = FleetMachineFields> {
  readonly id: string;
  readonly label: string;
  readonly subtitle: string | null;
  /** Routing source, when the subtitle describes a route rather than a machine name. */
  readonly viaLabel?: string | null;
  readonly kind: FleetMachineKind;
  /** Host OS and hardware shape, known for connected environments only. */
  readonly os: F["os"] | null;
  readonly machineKind: F["machineKind"] | null;
  readonly environmentId: F["environmentId"] | null;
  /** An SSH or cloud host a dispatcher reported, by the alias that dispatcher reaches it through. */
  readonly sshHost: { readonly via: F["environmentId"]; readonly alias: string } | null;
  /** Every dispatcher alias that named this machine, so host readings under them are its own. */
  readonly reportedAliases: ReadonlyArray<{ readonly via: F["environmentId"]; readonly alias: string }>;
  /** Set when the host is a Boat machine, from a server's record or else its reserved alias. */
  readonly boat: F["boat"] | null;
  /**
   * A GOAT server this client is connected to. Only these count as Fleet machines, as on the
   * rail: a saved server that does not answer, or an SSH or cloud host a dispatcher reported,
   * is drawn and listed but not counted.
   */
  readonly answering: boolean;
  readonly running: number;
  readonly attention: number;
  readonly reported: number;
  readonly agents: ReadonlyArray<FleetAgentOf<F>>;
}

/**
 * How hard a Fleet machine is working, from the same host-status sample Settings
 * shows. The graph colors a node by tier and sets the hottest ones alight.
 *
 * A tier is the highest one any signal reaches. Rising takes effect on the next
 * sample; falling waits until the signal drops a margin below the threshold, so
 * a host idling around a boundary does not flicker between two looks every 15s.
 */
export type FleetHeatTier = "normal" | "warm" | "hot" | "burning";

export const FLEET_HEAT_TIERS: ReadonlyArray<FleetHeatTier> = ["normal", "warm", "hot", "burning"];
