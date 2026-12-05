// Usage mode (P6-U #6E + Wave A-3): opens from RailUsage, Cmd+U / Ctrl+U, or CommandPalette "Open usage".
// Mounts V1UsageScreen inside a V1Boundary over live W4-1 ProviderUsage + CLI usage ledger + hostState.cards[*].contextUsage.
import { useCallback, useEffect, type ReactNode } from "react";
import { setV1Location, V1Boundary, V1UsageScreen } from "@v1/surfaces";
import * as P from "../paper/parts.tsx";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { ThreadCard } from "../host/wire.ts";
import { useProviderCall, useProviderEntries, useProvidersRefused } from "../providers/context.tsx";
import { SETTINGS_PROVIDERS_PATH } from "../settings/SettingsMode.tsx";
import type { UiStore } from "../ui-state/uiState.ts";
import type { BotRowData } from "../host/store.ts";
import { localFleetNodeId, useFleetUsage } from "./useFleetUsage.ts";

export function UsageMode(props: {
  readonly setUi: UiStore["set"];
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly bots: ReadonlyArray<BotRowData>;
}) {
  const { setUi, top, rail, cards, bots } = props;
  const client = useClient();
  const usageLedger = useHostSelector((s) => s.usageLedger ?? null, Object.is);
  const entries = useProviderEntries();
  const providersRefused = useProvidersRefused();
  const providerCall = useProviderCall();
  const fleetUsage = useFleetUsage();

  useEffect(() => client.watchUsageLedger(), [client]);

  useEffect(() => {
    setV1Location({ pathname: "/usage", search: {} });
    return () => setV1Location({ pathname: "/settings/providers", search: {} });
  }, []);

  const refreshProviders = useCallback(async () => {
    await providerCall("server.refreshProviders", {});
  }, [providerCall]);

  const refreshUsage = async () => {
    await client.refreshUsageLedger();
  };

  const openThread = useCallback(
    (threadId: string) => {
      const matchBot = bots.find((b) => b.threadId === threadId);
      setUi(
        matchBot
          ? { mode: "bots", botId: matchBot.botId, panelThreadId: null }
          : { mode: "threads", threadId },
      );
    },
    [bots, setUi],
  );

  const openProviderSettings = useCallback(
    (instanceId?: string) => {
      setUi({
        mode: "settings",
        settingsPath: SETTINGS_PROVIDERS_PATH,
        settingsSearch: instanceId ? { instanceId } : {},
      });
    },
    [setUi],
  );

  return (
    <P.Frame
      top={top}
      rail={rail}
      sidebar={null}
      main={
        <V1Boundary
          data-usage-main=""
          style={{
            display: "flex",
            flex: 1,
            flexDirection: "column",
            minHeight: 0,
            height: "100%",
          }}
        >
          <V1UsageScreen
            entries={entries}
            providersRefused={providersRefused}
            fleetMachines={fleetUsage.machines}
            localNodeId={localFleetNodeId(fleetUsage)}
            cards={cards}
            usageLedger={usageLedger}
            onRefreshProviders={refreshProviders}
            onRefreshUsage={refreshUsage}
            onOpenThread={openThread}
            onOpenProviderSettings={openProviderSettings}
          />
        </V1Boundary>
      }
    />
  );
}
