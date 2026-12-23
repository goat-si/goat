// Shared React context and types for the machine-scoped settings selector.
// Kept separate from settingsScope.tsx so entry/host-feed modules (scopedHostSettings.ts,
// providerOrder.ts) can read the active scope without pulling SettingsScopeProvider,
// SettingsScopeSentence, or settingsNavIcons.tsx into the first-frame bundle.
import { createContext, useContext } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { FleetMachineState } from "../fleet/machineState.ts";

export interface SettingsScopeMachine {
  readonly nodeId: string;
  readonly name: string;
  readonly ref: MachineRef;
  readonly isLocal: boolean;
  readonly online: boolean;
  readonly state: FleetMachineState;
}

export type ResolvedSettingsMachineScope =
  | {
      readonly kind: "all";
      readonly label: string;
      readonly machines: readonly SettingsScopeMachine[];
      readonly onlineMachines: readonly SettingsScopeMachine[];
      readonly localMachine: SettingsScopeMachine | null;
    }
  | {
      readonly kind: "environment";
      readonly label: string;
      readonly machine: SettingsScopeMachine | null;
      readonly isLocal: boolean;
      readonly online: boolean;
      readonly remoteMachine: MachineRef | null;
    }
  | {
      readonly kind: "loading";
      readonly label: string;
      readonly pendingMachineId: string;
    }
  | {
      readonly kind: "unavailable";
      readonly label: string;
      readonly message: string;
      readonly missingMachineId: string;
    };

export interface SettingsMachineScopeContextValue {
  readonly pathname: string;
  readonly tab?: string | undefined;
  readonly visible: boolean;
  readonly remoteSettingsSupported: boolean | null;
  readonly singleEnvironment: boolean;
  readonly deviceOnly: boolean;
  readonly machines: readonly SettingsScopeMachine[];
  readonly selectedMachineId: string | null;
  readonly scope: ResolvedSettingsMachineScope;
  readonly selectMachine: (nodeId: string | null) => void;
}

export const SettingsMachineScopeContext = createContext<SettingsMachineScopeContextValue | null>(null);

export function useSettingsMachineScope(): SettingsMachineScopeContextValue | null {
  return useContext(SettingsMachineScopeContext);
}
