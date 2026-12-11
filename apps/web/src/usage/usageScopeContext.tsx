// Shared scope context between UsageMode (Left Sidebar + fleet subscriptions) and V1UsageScreen (Main Well).
// Keeps V1UsageScreen backward-compatible when rendered standalone in tests while enabling unified sidebar
// navigation, provider scoping, and multi-machine account-grouped quota views without modifying surfaces.types.ts.
import { createContext, useContext } from "react";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import type {
  FleetMachineSummary,
  FleetQuotaView,
  UsageProviderKind,
} from "./fleetAccountQuota.ts";
import type { ScopedUsageLedgerState } from "./useScopedUsageLedger.ts";

export type UsageScopeTab = "remaining" | "tokens";

export interface UsageScopeContextValue {
  readonly hasSidebar: boolean;
  readonly tab: UsageScopeTab;
  readonly onTabChange: (tab: UsageScopeTab) => void;
  /** Single-provider filter selected from the Left Sidebar (null = All providers). */
  readonly selectedProvider: UsageProviderKind | null;
  readonly onSelectProvider: (provider: UsageProviderKind | null) => void;
  /** Selected fleet machine nodeId (null = All machines). */
  readonly selectedMachineId: string | null;
  readonly onSelectMachine: (nodeId: string | null) => void;
  /** Multi-machine account-grouped quota view across the fleet (built from sanctioned host metadata). */
  readonly fleetView: FleetQuotaView | null;
  /** Summary for the currently scoped single machine, if any. */
  readonly selectedMachine: FleetMachineSummary | null;
  /** Entries for the currently scoped single machine (null while loading or offline). */
  readonly selectedMachineEntries: ReadonlyArray<ServerProviderEntry> | null;
  readonly selectedMachineRefused: string | null;
  /** True when the selected machine is a remote machine (local CLI token ledger does not belong to it). */
  readonly selectedMachineIsRemote: boolean;
  /** Tokens & cost of the selected remote machine, or of All machines merged; absent where the host's own feed applies. */
  readonly scopedLedger?: ScopedUsageLedgerState;
}

export const UsageScopeContext = createContext<UsageScopeContextValue | null>(null);

export function useUsageScope(): UsageScopeContextValue | null {
  return useContext(UsageScopeContext);
}
