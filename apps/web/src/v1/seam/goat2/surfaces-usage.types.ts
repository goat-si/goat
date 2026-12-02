// @v1/surfaces/usage type declarations: lazy subpath for lifted v1 Usage dashboard screen.
import type { ComponentType } from "react";

/** P6-U (#6E) + Wave A-3: Live Usage Dashboard over GOAT 2 W4-1 ProviderUsage + local CLI usage ledger + active thread token snapshots. */
export declare const V1UsageScreen: ComponentType<{
  readonly entries: ReadonlyArray<import("@goat2/contracts-rs").ServerProviderEntry> | null;
  readonly providersRefused: string | null;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly onRefreshProviders: () => Promise<void>;
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenProviderSettings?: (instanceId?: string) => void;
  readonly usageLedger?: import("@goat2/usage-model").UsageLedgerSnapshot | null;
  readonly onRefreshUsage?: () => Promise<void>;
  readonly now?: number;
}>;
