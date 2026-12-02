// @v1/surfaces/fleet type declarations: lazy subpath for lifted v1 Fleet screen and sidebar.
import type { ComponentType, ReactNode } from "react";

export type V1FleetTab = "table" | "analysis";

export declare const V1FleetScreen: ComponentType<{
  readonly snapshot: import("@goat2/contracts-rs").FleetSnapshot | null;
  readonly unavailable: string | null;
  readonly live: boolean;
  readonly tab: V1FleetTab;
  readonly onTab: (tab: V1FleetTab) => void;
  readonly selectedMachineId: string | null;
  readonly onSelectMachine: (machineId: string | null) => void;
  /** A machine row's "Settings…": Settings › Machines on that machine. */
  readonly onOpenSettings: (machineId: string) => void;
  /** Optional host cordon toggle callback. */
  readonly onCordonMachine?: ((machineId: string, cordoned: boolean) => void) | undefined;
  /** Optional host drain toggle callback. */
  readonly onDrainMachine?: ((machineId: string, draining: boolean) => void) | undefined;
  /** The host's security alerts (identity alerts), drawn above the graph and under the Analysis header. */
  readonly alerts?: ReactNode;
}>;

export declare const V1FleetSidebar: ComponentType<{
  readonly snapshot: import("@goat2/contracts-rs").FleetSnapshot | null;
  readonly live: boolean;
  readonly unavailable?: string | null;
  readonly selectedMachineId: string | null;
  readonly onSelectMachine: (machineId: string | null) => void;
  readonly onOpenSettings: () => void;
}>;
