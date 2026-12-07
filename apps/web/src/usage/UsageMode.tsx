// Usage mode (P6-U #6E + Wave A-3 + Multi-Machine Account Quota Sidebar):
// Opens from RailUsage, Cmd+U / Ctrl+U, or CommandPalette "Open usage".
// Renders a unified resizable Left Sidebar alongside the floating rounded V1UsageScreen well,
// aggregating sanctioned per-machine provider quota metadata across the local host + Pen 2 fleet.
import { useEffect, useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import {
  setV1Location,
  SidebarResizeHandle,
  useThreadSidebarWidth,
  V1Boundary,
  V1UsageScreen,
} from "@v1/surfaces";
import * as P from "../paper/parts.tsx";
import { RAIL_WIDTH, TITLEBAR_INSET_LEFT } from "../shell/TopBar.tsx";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { ProviderFeedState } from "../host/client.ts";
import type { ThreadCard } from "../host/wire.ts";
import type { BotRowData } from "../host/store.ts";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { useProviderCall, useProviderEntries, useProvidersRefused } from "../providers/context.tsx";
import { SETTINGS_PROVIDERS_PATH } from "../settings/SettingsMode.tsx";
import type { UiStore } from "../ui-state/uiState.ts";
import { useWebT } from "../i18n/index.ts";
import {
  buildFleetAccountQuotaView,
  type FleetMachineFeedStatus,
  type FleetMachineProviderSource,
  type UsageProviderKind,
} from "./fleetAccountQuota.ts";
import { UsageSidebar } from "./UsageSidebar.tsx";
import {
  UsageScopeContext,
  type UsageScopeContextValue,
  type UsageScopeTab,
} from "./usageScopeContext.tsx";

const USAGE_PREFS_STORAGE_KEY = "goat:usage-page-preferences.v1";

function readInitialUsageTab(): UsageScopeTab {
  if (typeof window === "undefined") return "remaining";
  try {
    const raw = window.localStorage.getItem(USAGE_PREFS_STORAGE_KEY);
    if (!raw) return "remaining";
    const parsed = JSON.parse(raw) as { metric?: unknown };
    return parsed.metric === "tokens" || parsed.metric === "cost" ? "tokens" : "remaining";
  } catch {
    return "remaining";
  }
}

function remoteFeedStatus(feed: ProviderFeedState | undefined, online: boolean): FleetMachineFeedStatus {
  if (!online) return "offline";
  if (!feed || feed.status === "idle" || feed.status === "connecting") return "loading";
  if (feed.status === "refused") return "refused";
  if (feed.status === "live") return "live";
  return "offline";
}

export function UsageMode(props: {
  readonly setUi: UiStore["set"];
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly bots: ReadonlyArray<BotRowData>;
  readonly wrapSidebar?: ((content: ReactNode) => ReactNode) | undefined;
}) {
  const { setUi, top, rail, cards, bots, wrapSidebar } = props;
  const t = useWebT();
  const client = useClient();
  const fleet = useFleetFeed();
  const usageLedger = useHostSelector((s) => s.usageLedger ?? null, Object.is);
  const usageLedgerUnavailable = useHostSelector((s) => s.usageLedgerUnavailable === true, Object.is);
  const entries = useProviderEntries();
  const providersRefused = useProvidersRefused();
  const providerCall = useProviderCall();

  const [tab, setTab] = useState<UsageScopeTab>(readInitialUsageTab);
  const [selectedProvider, setSelectedProvider] = useState<UsageProviderKind | null>(null);
  const [selectedMachineId, setSelectedMachineId] = useState<string | null>(null);
  const [remoteFeeds, setRemoteFeeds] = useState<Readonly<Record<string, ProviderFeedState>>>({});
  const [quotaClockNow, setQuotaClockNow] = useState<number>(() => Date.now());

  const sidebarWidth = useThreadSidebarWidth({ insetLeft: TITLEBAR_INSET_LEFT, railWidth: RAIL_WIDTH });

  // ratchet-allow react-effect-hooks -- subscribes to the host's CLI usage ledger feed while UsageMode is mounted
  useEffect(() => client.watchUsageLedger(), [client]);

  // ratchet-allow react-effect-hooks -- syncs lifted v1 location to /usage while UsageMode is mounted
  useEffect(() => {
    setV1Location({ pathname: "/usage", search: {} });
    return () => setV1Location({ pathname: "/settings/providers", search: {} });
  }, []);

  const fleetMachines = fleet.snapshot?.machines ?? [];
  const localFleetMachine = findLocalFleetMachine(fleet.snapshot);
  const localNodeId = localFleetMachine?.status.machine.nodeId ?? "local";
  const localMachineRef: MachineRef = localFleetMachine?.status.machine ?? {
    nodeId: localNodeId,
    name: t("usage.fleet.thisMachine"),
  };

  // Stable list of online, enabled remote machines to watch for sanctioned read-only provider usage snapshots.
  const remoteOnlineMachines: MachineRef[] = [];
  for (const m of fleetMachines) {
    if (m.status.machine.nodeId === localNodeId) continue;
    if (m.status.enabled === false) continue;
    if (m.status.state !== "online") continue;
    remoteOnlineMachines.push(m.status.machine);
  }
  const remoteOnlineKey = remoteOnlineMachines
    .map((m) => `${m.nodeId}:${m.name}`)
    .sort()
    .join("|");

  // ratchet-allow react-effect-hooks -- subscribes to authenticated Pen 2 remote machines' read-only provider feeds
  useEffect(() => {
    if (remoteOnlineMachines.length === 0) {
      setRemoteFeeds({});
      return;
    }
    const activeIds = new Set(remoteOnlineMachines.map((m) => m.nodeId));
    setRemoteFeeds((prev) => {
      const next: Record<string, ProviderFeedState> = {};
      for (const [id, value] of Object.entries(prev)) {
        if (activeIds.has(id)) next[id] = value;
      }
      return next;
    });
    const stops = remoteOnlineMachines.map((machine) =>
      client.watchMachineProviderState(machine, (state) => {
        setRemoteFeeds((prev) => {
          if (prev[machine.nodeId] === state) return prev;
          return { ...prev, [machine.nodeId]: state };
        });
      }),
    );
    return () => {
      for (const stop of stops) stop();
    };
  }, [client, remoteOnlineKey]);

  // Build fleet provider sources: always include local host, plus every enabled machine in the fleet snapshot.
  const sources: FleetMachineProviderSource[] = [
    {
      machine: localMachineRef,
      isLocal: true,
      state: localFleetMachine?.status.state ?? "online",
      lastSeenAt: localFleetMachine?.status.lastSeenAt ?? null,
      feedStatus: providersRefused ? "refused" : entries === null ? "loading" : "live",
      refusal: providersRefused,
      entries,
    },
  ];
  const seenNodeIds = new Set<string>([localNodeId]);
  for (const m of fleetMachines) {
    const nodeId = m.status.machine.nodeId;
    if (seenNodeIds.has(nodeId) || m.status.enabled === false) continue;
    seenNodeIds.add(nodeId);
    const online = m.status.state === "online";
    const remoteFeed = remoteFeeds[nodeId];
    sources.push({
      machine: m.status.machine,
      isLocal: false,
      state: m.status.state,
      lastSeenAt: m.status.lastSeenAt ?? null,
      feedStatus: remoteFeedStatus(remoteFeed, online),
      refusal: remoteFeed?.refusal ?? null,
      entries: online ? (remoteFeed?.providers ?? null) : null,
    });
  }

  // If the selected machine disappeared from the fleet snapshot, fall back to All machines cleanly.
  const effectiveMachineId =
    selectedMachineId !== null && seenNodeIds.has(selectedMachineId)
      ? selectedMachineId
      : null;

  // Compute provider hidden set from single-provider sidebar selection so fleetView respects sidebar filtering.
  const allFleetView = buildFleetAccountQuotaView({
    sources,
    now: quotaClockNow,
  });
  const hiddenProviders = new Set<UsageProviderKind>();
  if (selectedProvider !== null) {
    for (const item of allFleetView.sidebarProviders) {
      if (item.kind !== selectedProvider) hiddenProviders.add(item.kind);
    }
  }
  const fleetView =
    hiddenProviders.size === 0
      ? allFleetView
      : buildFleetAccountQuotaView({
          sources,
          now: quotaClockNow,
          hiddenProviders,
        });

  const selectedSource =
    effectiveMachineId === null
      ? null
      : (sources.find((s) => s.machine.nodeId === effectiveMachineId) ?? null);
  const selectedMachine =
    effectiveMachineId === null
      ? null
      : (fleetView.machines.find((m) => m.nodeId === effectiveMachineId) ?? null);
  const selectedMachineIsRemote = selectedSource !== null && !selectedSource.isLocal;

  const handleTabChange = (nextTab: UsageScopeTab) => {
    if (nextTab === "remaining") setQuotaClockNow(Date.now());
    setTab(nextTab);
  };

  const refreshProviders = async () => {
    setQuotaClockNow(Date.now());
    if (selectedSource !== null && !selectedSource.isLocal) {
      if (selectedSource.state !== "online") return;
      const result = await client.command(
        { type: "refresh_providers", machine: selectedSource.machine },
        undefined,
        { readOnly: true },
      );
      if (!result.ok) {
        throw new Error(result.error?.message ?? t("usage.fleet.refreshRemoteError"));
      }
      return;
    }
    if (effectiveMachineId === null && remoteOnlineMachines.length > 0) {
      const tasks: Array<Promise<unknown>> = [
        providerCall("server.refreshProviders", {}),
        ...remoteOnlineMachines.map((machine) =>
          client.command({ type: "refresh_providers", machine }, undefined, { readOnly: true }),
        ),
      ];
      const results = await Promise.allSettled(tasks);
      const localResult = results[0];
      if (localResult && localResult.status === "rejected") {
        throw localResult.reason;
      }
      return;
    }
    await providerCall("server.refreshProviders", {});
  };

  const refreshUsage = async () => {
    await client.refreshUsageLedger();
  };

  const openThread = (threadId: string) => {
    const matchBot = bots.find((b) => b.threadId === threadId);
    setUi(
      matchBot
        ? { mode: "bots", botId: matchBot.botId, panelThreadId: null }
        : { mode: "threads", threadId },
    );
  };

  const openProviderSettings = (instanceId?: string, machineId?: string) => {
    const targetMachineId =
      machineId ?? (selectedSource && !selectedSource.isLocal ? selectedSource.machine.nodeId : null);
    const scopeSearch =
      targetMachineId !== null && targetMachineId !== localNodeId
        ? { scopeMachine: targetMachineId }
        : {};
    setUi({
      mode: "settings",
      settingsPath: SETTINGS_PROVIDERS_PATH,
      settingsSearch: instanceId ? { ...scopeSearch, instanceId } : scopeSearch,
    });
  };

  const scopeValue: UsageScopeContextValue = {
    hasSidebar: true,
    tab,
    onTabChange: handleTabChange,
    selectedProvider,
    onSelectProvider: setSelectedProvider,
    selectedMachineId: effectiveMachineId,
    onSelectMachine: setSelectedMachineId,
    fleetView,
    selectedMachine,
    selectedMachineEntries: selectedSource ? selectedSource.entries : entries,
    selectedMachineRefused: selectedSource ? (selectedSource.refusal ?? null) : providersRefused,
    selectedMachineIsRemote,
  };

  const sidebarContent = (
    <UsageSidebar
      tab={tab}
      onTabChange={handleTabChange}
      providers={fleetView.sidebarProviders}
      selectedProvider={selectedProvider}
      onSelectProvider={setSelectedProvider}
      machines={fleetView.machines}
      selectedMachineId={effectiveMachineId}
      onSelectMachine={setSelectedMachineId}
      onOpenProviderSettings={() => openProviderSettings()}
    />
  );

  const sidebar = wrapSidebar ? (
    wrapSidebar(sidebarContent)
  ) : (
    <div data-resizable-sidebar="">
      {sidebarContent}
      <SidebarResizeHandle
        width={sidebarWidth.width}
        minWidth={sidebarWidth.minWidth}
        maxWidth={sidebarWidth.maxWidth}
        onCommitWidth={sidebarWidth.setWidth}
        onReset={sidebarWidth.resetWidth}
      />
    </div>
  );

  return (
    <UsageScopeContext.Provider value={scopeValue}>
      <P.Frame
        top={top}
        rail={rail}
        sidebar={sidebar}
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
              entries={selectedSource ? selectedSource.entries : entries}
              providersRefused={selectedSource ? (selectedSource.refusal ?? null) : providersRefused}
              cards={cards}
              usageLedger={usageLedger}
              usageLedgerUnavailable={usageLedgerUnavailable}
              onRefreshProviders={refreshProviders}
              onRefreshUsage={refreshUsage}
              onOpenThread={openThread}
              onOpenProviderSettings={openProviderSettings}
            />
          </V1Boundary>
        }
      />
    </UsageScopeContext.Provider>
  );
}
