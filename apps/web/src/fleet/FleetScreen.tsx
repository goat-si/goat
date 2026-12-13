// GOAT 2 Fleet screen: header, Table | Analysis tabs, fluid summary strip, FleetGraph with legend, and the filterable,
// virtualized Machines table; plus the Machines sidebar beside it. Data flows through fleetAdapter.ts in one pass over
// machines using host-maintained counters.
import { useState, useSyncExternalStore, type CSSProperties, type ReactNode } from "react";
import type {
  FleetSnapshot as Goat2FleetSnapshot,
  MachineDecommissionOptions,
  MachineDecommissionRecord,
  ThreadCard,
} from "@goat2/contracts-rs";
import { FleetDecommissionDialog } from "./FleetDecommissionDialog.tsx";
import type { DecommissionAction } from "./fleetDecommissionClient.ts";
import type { FleetMachineOf as FleetMachine } from "@goat2/client/fleet-rows";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { fleetUpdateProbe, type FleetProbeSnapshot } from "../host/fleetUpdateProbe.ts";
import type { FleetUpdateCheckResult } from "../host/fleetUpdateRpc.ts";
import { useWebT, webT, type WebTranslationKey, type WebTranslationVars } from "../i18n/index.ts";
import { useProviderEntries } from "../providers/context.tsx";
import {
  isControlPlaneDegraded,
  type HostControlPlaneMetadata,
} from "./fleetControlMeta.ts";
import { createGoat2FleetAdapter, fleetMachineState, type Goat2FleetView } from "./fleetAdapter";
import { FleetAnalysis } from "./FleetAnalysis";
import { FleetGraphCard } from "./FleetGraphCard";
import {
  countHostControlModes,
  pruneReconciledOverrides,
  reconcileHostControls,
  type PendingHostControlOverrides,
} from "./fleetHelpers";
import { FleetMachineSessionsPanel } from "./FleetMachineSessionsPanel";
import { FleetMachinesTable } from "./FleetMachinesTable";
import { FleetRaftRecoveryBanner } from "./FleetRaftRecoveryBanner";
import { FleetLoadingSkeleton, FleetOfflineCard, FleetUnavailableCard } from "./FleetScreenStates";
import { FleetSummaryStrip } from "./FleetSummaryStrip";
import { formatFleetErrorMessage } from "./fleetErrorFormat";
import { fleetMachineVersions } from "./fleetVersions";
import "../motion/microMotion.css";

export type FleetTab = "table" | "devices" | "routing" | "analysis";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";
const text = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: FONT,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

/**
 * Status dots. Inside the Fleet table, machine health uses semantic telemetry tokens; anything asking for the user
 * (an update or blocked state) uses the needs-you blue accent.
 */
const NEEDS_YOU = "var(--goat2-accent-blue, #0169CC)";
const DOT = {
  online: "var(--goat2-fleet-online, #34C759)",
  off: "var(--goat2-disabled-icon, #BDBDBD)",
  update: NEEDS_YOU,
  waiting: "var(--goat2-disabled-icon, #BDBDBD)",
} as const;

export function dotOf(view: Goat2FleetView, id: string, live: boolean): string {
  const state = fleetMachineState(view.records.get(id)?.status);
  if (!live) return DOT.waiting;
  if (state === "online") return DOT.online;
  if (state === "update_needed" || state === "blocked") return DOT.update;
  return DOT.off;
}

/** The sidebar sits outside the Fleet panel: blue for needs-you, grey when away, none when healthy. */
function sidebarDotOf(view: Goat2FleetView, id: string, live: boolean): string | null {
  const state = fleetMachineState(view.records.get(id)?.status);
  if (!live) return DOT.waiting;
  if (state === "online") return null;
  if (state === "update_needed" || state === "blocked") return NEEDS_YOU;
  return DOT.off;
}

function LaptopGlyph({ size, color = INK }: { readonly size: number; readonly color?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0, display: "inline-block" }}>
      <path d="M4 6.5A1.5 1.5 0 0 1 5.5 5h13A1.5 1.5 0 0 1 20 6.5V16H4z" fill="none" stroke={color} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M2 18.5h20" fill="none" stroke={color} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

/** Secondary status line for a machine across the table and sidebar. */
export function machineLine(
  view: Goat2FleetView,
  machine: FleetMachine,
  live: boolean,
  tr: WebTranslate = webT,
): string {
  const state = fleetMachineState(view.records.get(machine.id)?.status);
  if (view.refused) return tr("fleet.status.lastKnown");
  if (!live) return tr("fleet.status.reconnecting");
  if (state === "goat_off" || state === "switched_off") return tr("fleet.status.switchedOff");
  if (state === "offline") return tr("fleet.status.offline");
  if (state === "update_needed") return tr("fleet.status.updateAvailable");
  if (state === "blocked") return tr("fleet.status.needsAttention");
  // A machine in a state this build does not know does not answer: its last counters are no run count (GOAT 1 shows a
  // non-answering machine's connection, "Status unknown", usageFleetRows.tsx:196 / fleetConnection.ts:39 @ 916b5ccc1b2).
  if (state !== "online") return tr("fleet.status.unknown");
  if (!view.runningKnownIds.has(machine.id)) return tr("fleet.status.syncing");
  return tr("fleet.status.runningCount", { count: machine.running });
}

/** The Overview badge: the need-you total only when every counted machine reports it (never a partial sum). */
export function overviewAttention(view: Goat2FleetView | null): number | null {
  if (view === null || !view.attentionKnown) return null;
  return view.snapshot.totals.attention;
}

/** The header line: "1 online · 2 running · 1 need you". */
export function summaryLine(view: Goat2FleetView, live: boolean, tr: WebTranslate = webT): string {
  let online = 0;
  let reconnecting = 0;
  let off = 0;
  for (const machine of view.snapshot.machines) {
    const state = fleetMachineState(view.records.get(machine.id)?.status);
    if (!live) {
      if (!view.refused) reconnecting += 1;
    } else if (state === "online") {
      online += 1;
    } else if (state === "goat_off" || state === "switched_off" || state === "offline") {
      off += 1;
    }
  }
  const parts = [tr("fleet.summary.onlineCount", { count: online })];
  if (reconnecting > 0) parts.push(tr("fleet.summary.reconnectingCount", { count: reconnecting }));
  if (off > 0) parts.push(tr("fleet.summary.offCount", { count: off }));
  if (view.runningKnown) parts.push(tr("fleet.summary.runningCount", { count: view.snapshot.totals.running }));
  if (view.attentionKnown && view.snapshot.totals.attention > 0) {
    parts.push(tr("fleet.summary.needYouCount", { count: view.snapshot.totals.attention }));
  }
  return parts.join(" · ");
}

function Tabs(props: {
  readonly tab: FleetTab;
  readonly onTab: (tab: FleetTab) => void;
  readonly analysis: boolean;
  readonly showDevices: boolean;
  readonly showRouting: boolean;
}) {
  const tr = useWebT();
  const tab = (id: FleetTab, label: string, enabled: boolean) => {
    const active = props.tab === id;
    return (
      <button
        key={id}
        id={`fleet-tab-${id}`}
        type="button"
        role="tab"
        aria-selected={active}
        aria-disabled={!enabled || undefined}
        disabled={!enabled}
        aria-controls={enabled ? `fleet-${id}-panel` : undefined}
        onClick={() => props.onTab(id)}
        style={{
          all: "unset",
          cursor: enabled ? "pointer" : "default",
          borderRadius: 6,
          boxSizing: "border-box",
          paddingBlock: 4,
          paddingInline: 10,
          ...(active
            ? {
                backgroundColor: "var(--goat2-seg-active, #FFFFFF)",
                boxShadow: "var(--goat2-shadow-pill, #0000000F 0px 1px 2px)",
              }
            : {}),
          ...text(12, 17, active ? INK : MUTED, active ? 600 : 500),
          opacity: enabled ? 1 : 0.5,
        }}
      >
        {label}
      </button>
    );
  };
  return (
    <div
      role="tablist"
      aria-label={tr("fleet.tabs.ariaLabel")}
      style={{
        backgroundColor: "var(--goat2-seg-track, #F3F3F3)",
        borderRadius: 8,
        boxSizing: "border-box",
        display: "flex",
        flexWrap: "wrap",
        padding: 2,
      }}
    >
      {tab("table", tr("fleet.tabs.table"), true)}
      {props.showDevices ? tab("devices", tr("fleet.tabs.devices"), true) : null}
      {props.showRouting ? tab("routing", tr("fleet.tabs.routing"), true) : null}
      {tab("analysis", tr("fleet.tabs.analysis"), props.analysis)}
    </div>
  );
}

export interface FleetScreenProps {
  readonly snapshot: Goat2FleetSnapshot | null;
  /** The host refused the feed (its reason), or null. */
  readonly unavailable: string | null;
  /** The connection to this host is open; otherwise the last snapshot shows as last known. */
  readonly live: boolean;
  readonly tab: FleetTab;
  readonly onTab: (tab: FleetTab) => void;
  readonly selectedMachineId: string | null;
  readonly onSelectMachine: (machineId: string | null) => void;
  readonly onOpenSettings: (machineId: string) => void;
  /** Opens a live session thread from the selected machine's sessions panel. */
  readonly onOpenThread?: ((threadKey: string) => void) | undefined;
  /** Live thread cards from the host store (falls back to optional HostProvider when omitted). */
  readonly cards?: Readonly<Record<string, ThreadCard>> | undefined;
  readonly onNewThread?: ((machineId: string) => void) | undefined;
  /** Optional host cordon toggle callback (new runs paused on this host). */
  readonly onCordonMachine?: ((machineId: string, cordoned: boolean) => void | Promise<void>) | undefined;
  /** Optional host drain toggle callback (finish active runs then pause). */
  readonly onDrainMachine?: ((machineId: string, draining: boolean) => void | Promise<void>) | undefined;
  readonly onHideMachine?: ((machineId: string, hidden: boolean) => void | Promise<void>) | undefined;
  readonly fallbackNotices?: Readonly<Record<string, string | undefined>> | undefined;
  /** The host's machine decommissions by device id (#4437). */
  readonly decommissions?: Readonly<Record<string, MachineDecommissionRecord>> | undefined;
  /** Previews, runs or aborts a machine's decommission (#4437); omitted hides the action. */
  readonly onDecommission?:
    | ((machineId: string, options: MachineDecommissionOptions, action: DecommissionAction) => Promise<MachineDecommissionRecord>)
    | undefined;
  /** Optional host finish-drain callback (draining -> drained); rejects with the host's reason while runs remain. */
  readonly onCompleteDrainMachine?: ((machineId: string) => void | Promise<void>) | undefined;
  /** Optional override for host-reported Raft/control-plane health metadata. */
  readonly controlPlane?: HostControlPlaneMetadata | null | undefined;
  /** Optional retry/refresh action for the Raft control-plane recovery banner. */
  readonly onRetryControlPlane?: (() => void) | undefined;
  /** Optional details/settings action for the Raft control-plane recovery banner. */
  readonly onOpenControlPlaneDetails?: (() => void) | undefined;
  /** The host's security alerts (identity), drawn by the caller: above the graph, and under the Analysis header. */
  readonly alerts?: ReactNode;
  /**
   * The fleet update check whose rows give each machine's versions. Omitted: the host client's shared check (the one
   * the Update dialog reads, refreshed every 30 minutes). null: no check yet.
   */
  readonly updateCheck?: FleetUpdateCheckResult | null;
  /** Drawn beside the Table | Devices | Routing | Analysis tabs (Add a machine). */
  readonly headerAction?: ReactNode;
  /** Compact full-width hairline Control Band beneath the Fleet header. */
  readonly controlBand?: ReactNode;
  /** Devices tab panel content (Physical iOS/Android + Paired Mobile Devices). */
  readonly devicesPanel?: ReactNode;
  /** Routing tab panel content (Tailscale Proxy Routing + Runtime Tiers). */
  readonly routingPanel?: ReactNode;
  /** Compact non-table bottom strip beneath FleetMachinesTable. */
  readonly tableFooter?: ReactNode;
}

const NO_SUBSCRIBE = () => () => {};
const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = Object.freeze({});
const NO_PROBE: FleetProbeSnapshot = { answer: null, latest: null, settled: null, checking: false, stopped: false, capability: "unknown", displayedCount: null };
const noProbe = () => NO_PROBE;
const emptyCards = () => EMPTY_CARDS;

function useOptionalHostCards(enabled: boolean): Readonly<Record<string, ThreadCard>> {
  const client = useOptionalHostClient();
  return useSyncExternalStore(
    enabled && client ? client.subscribe : NO_SUBSCRIBE,
    () => (enabled && client ? client.getSnapshot().state.cards : EMPTY_CARDS),
    emptyCards,
  );
}

/** The shared fleet update check, started when Fleet shows (a host that cannot answer it leaves versions as reported). */
function useSharedFleetUpdateCheck(enabled: boolean): FleetUpdateCheckResult | null {
  const client = useOptionalHostClient();
  const probe = enabled && client ? fleetUpdateProbe(client) : null;
  const shared = useSyncExternalStore(probe ? probe.subscribeView : NO_SUBSCRIBE, probe ? probe.getSnapshot : noProbe, noProbe);
  return shared.latest ?? shared.settled;
}

/** One adapter per mounted screen, so heat hysteresis and the cached view follow the screen's life. */
export function useGoat2FleetView(
  snapshot: Goat2FleetSnapshot | null,
  live: boolean,
  refused = false,
): Goat2FleetView | null {
  const [adapt] = useState(() => createGoat2FleetAdapter());
  const tr = useWebT();
  // The host's provider list names each agent row's instance (logo and display name), as v1's fleet provider lookup.
  const providers = useProviderEntries();
  return snapshot === null ? null : adapt(snapshot, live, refused, providers, tr("fleet.graph.viaRelay"));
}

function errorMessageOf(err: unknown): string {
  if (err instanceof Error && err.message.trim().length > 0) return formatFleetErrorMessage(err.message);
  if (typeof err === "string" && err.trim().length > 0) return formatFleetErrorMessage(err);
  return webT("fleet.analysis.requestFailed");
}

export function FleetScreen(props: FleetScreenProps) {
  const tr = useWebT();
  const webT = useWebT();
  const live = props.live && props.unavailable === null;
  const view = useGoat2FleetView(props.snapshot, props.live, props.unavailable !== null);
  // Hidden machines (#4438) leave the graph and analysis (the React Compiler memoizes this).
  const visibleView = view === null ? null : { ...view, snapshot: { ...view.snapshot, machines: view.snapshot.machines.filter((m) => !view.records.get(m.id)?.status?.hidden) } };
  const hostCards = useOptionalHostCards(props.cards === undefined);
  const cards = props.cards ?? hostCards;
  const sharedCheck = useSharedFleetUpdateCheck(props.updateCheck === undefined);
  const updateCheck = props.updateCheck === undefined ? sharedCheck : props.updateCheck;
  const versions =
    view === null
      ? null
      : fleetMachineVersions(
          view.snapshot.machines.map((m) => ({ id: m.id, reportedVersion: view.records.get(m.id)?.status.version ?? null })),
          updateCheck,
          view.currentMachineId,
        );
  const [pendingOverrides, setPendingOverrides] = useState<PendingHostControlOverrides>({});
  const [lastSnapshotRef, setLastSnapshotRef] = useState<unknown>(props.snapshot);
  const [statusNotice, setStatusNotice] = useState<string | null>(null);
  const [statusNoticeIsError, setStatusNoticeIsError] = useState(false);
  const [decommissionTarget, setDecommissionTarget] = useState<string | null>(null);
  const onDecommission = props.onDecommission;

  let activeOverrides = pendingOverrides;
  if (lastSnapshotRef !== props.snapshot) {
    setLastSnapshotRef(props.snapshot);
    const pruned = pruneReconciledOverrides(view?.drainStates, pendingOverrides, props.snapshot);
    if (pruned !== pendingOverrides) {
      setPendingOverrides(pruned);
      activeOverrides = pruned;
    }
  }

  const hostControls = reconcileHostControls(view?.drainStates, activeOverrides, props.snapshot);
  const effectiveControlPlane = props.controlPlane !== undefined ? props.controlPlane : (view?.controlPlane ?? null);

  const toggle = (id: string) => props.onSelectMachine(props.selectedMachineId === id ? null : id);

  const rollbackOverride = (
    machineId: string,
    overrideRef: PendingHostControlOverrides[string],
    label: string,
    err: unknown,
    errorKey: "fleet.controls.errorMutation" | "fleet.controls.errorFinishDrain" = "fleet.controls.errorMutation",
  ) => {
    setPendingOverrides((current) => {
      if (current[machineId] !== overrideRef) return current;
      const next = { ...current };
      delete next[machineId];
      return next;
    });
    setStatusNoticeIsError(true);
    setStatusNotice(webT(errorKey, { label, reason: errorMessageOf(err) }));
  };

  const handleToggleCordon = (machineId: string) => {
    if (!props.onCordonMachine) return;
    const label = view?.snapshot.machines.find((m) => m.id === machineId)?.label ?? machineId;
    const nextCordoned = hostControls[machineId] !== "cordoned";
    const overrideEntry = {
      mode: nextCordoned ? ("cordoned" as const) : ("active" as const),
      baseline: view?.drainStates.get(machineId),
      snapshotRef: props.snapshot,
    };
    setPendingOverrides((current) => ({
      ...current,
      [machineId]: overrideEntry,
    }));
    setStatusNoticeIsError(false);
    setStatusNotice(
      nextCordoned
        ? tr("fleet.controls.noticeCordoned", { label })
        : tr("fleet.controls.noticeUncordoned", { label }),
    );
    try {
      const result = props.onCordonMachine(machineId, nextCordoned);
      if (result !== undefined) {
        void Promise.resolve(result).catch((err: unknown) =>
          rollbackOverride(machineId, overrideEntry, label, err),
        );
      }
    } catch (err: unknown) {
      rollbackOverride(machineId, overrideEntry, label, err);
    }
  };

  const handleToggleDrain = (machineId: string) => {
    if (!props.onDrainMachine) return;
    const label = view?.snapshot.machines.find((m) => m.id === machineId)?.label ?? machineId;
    const currentMode = hostControls[machineId] ?? "active";
    const nextDraining = currentMode !== "draining" && currentMode !== "drained";
    const overrideEntry = {
      mode: nextDraining ? ("draining" as const) : ("active" as const),
      baseline: view?.drainStates.get(machineId),
      snapshotRef: props.snapshot,
    };
    setPendingOverrides((current) => ({
      ...current,
      [machineId]: overrideEntry,
    }));
    setStatusNoticeIsError(false);
    setStatusNotice(
      nextDraining
        ? tr("fleet.controls.noticeDraining", { label })
        : currentMode === "drained"
          ? tr("fleet.controls.noticeResumed", { label })
          : tr("fleet.controls.noticeDrainCancelled", { label }),
    );
    try {
      const result = props.onDrainMachine(machineId, nextDraining);
      if (result !== undefined) {
        void Promise.resolve(result).catch((err: unknown) =>
          rollbackOverride(machineId, overrideEntry, label, err),
        );
      }
    } catch (err: unknown) {
      rollbackOverride(machineId, overrideEntry, label, err);
    }
  };

  const cordonHandler = props.onCordonMachine ? handleToggleCordon : undefined;
  const drainHandler = props.onDrainMachine ? handleToggleDrain : undefined;

  const handleFinishDrain = (machineId: string) => {
    if (!props.onCompleteDrainMachine) return;
    const label = view?.snapshot.machines.find((m) => m.id === machineId)?.label ?? machineId;
    const overrideEntry = {
      mode: "drained" as const,
      baseline: view?.drainStates.get(machineId),
      snapshotRef: props.snapshot,
    };
    setPendingOverrides((current) => ({
      ...current,
      [machineId]: overrideEntry,
    }));
    setStatusNoticeIsError(false);
    setStatusNotice(tr("fleet.controls.noticeDrainFinished", { label }));
    try {
      const result = props.onCompleteDrainMachine(machineId);
      if (result !== undefined) {
        void Promise.resolve(result).catch((err: unknown) =>
          rollbackOverride(machineId, overrideEntry, label, err, "fleet.controls.errorFinishDrain"),
        );
      }
    } catch (err: unknown) {
      rollbackOverride(machineId, overrideEntry, label, err, "fleet.controls.errorFinishDrain");
    }
  };
  const finishDrainHandler = props.onCompleteDrainMachine ? handleFinishDrain : undefined;

  const { cordoned: cordonedCount, draining: drainingCount, drained: drainedCount } =
    countHostControlModes(hostControls);

  const raftBanner = isControlPlaneDegraded(effectiveControlPlane) ? (
    <FleetRaftRecoveryBanner
      controlPlane={effectiveControlPlane}
      onRetry={props.onRetryControlPlane}
      onDetails={props.onOpenControlPlaneDetails}
    />
  ) : null;

  if (props.tab === "analysis" && view !== null) {
    return (
      <div
        data-fleet-screen=""
        data-goat-view-enter=""
        style={{
          boxSizing: "border-box",
          display: "flex",
          flex: "1 1 0%",
          flexDirection: "column",
          minHeight: 0,
          overflow: "hidden",
          width: "100%",
        }}
      >
        <FleetAnalysis
          view={visibleView ?? view}
          live={live}
          unavailable={props.unavailable}
          alerts={props.alerts}
          raftBanner={raftBanner}
          tabs={
            <Tabs
              tab={props.tab}
              onTab={props.onTab}
              analysis
              showDevices={props.devicesPanel !== undefined}
              showRouting={props.routingPanel !== undefined}
            />
          }
          hostControls={hostControls}
          statusNotice={statusNotice}
          statusNoticeIsError={statusNoticeIsError}
          onToggleCordon={cordonHandler}
          onToggleDrain={drainHandler}
          onFinishDrain={finishDrainHandler}
          onOpenSettings={props.onOpenSettings}
        />
      </div>
    );
  }

  return (
    <div
      data-fleet-screen=""
      className="fleet-screen-scroll"
      style={{
        boxSizing: "border-box",
        flex: "1 1 0%",
        minHeight: 0,
        minWidth: 0,
        overflowY: "auto",
        width: "100%",
      }}
    >
      <div
        data-fleet-screen-content=""
        className="fleet-screen-content"
        style={{
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 20,
          width: "100%",
        }}
      >
        <div style={{ alignItems: "end", boxSizing: "border-box", display: "flex", flexWrap: "wrap", gap: 12, width: "100%" }}>
          <div style={{ boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4, minWidth: 200 }}>
            <h1 style={{ ...text(20, 26, INK, 600), margin: 0 }}>{tr("fleet.title")}</h1>
            <div role={view !== null ? "status" : undefined} style={text(13, 18, MUTED)}>
              {view === null
                ? (props.unavailable !== null
                    ? formatFleetErrorMessage(props.unavailable)
                    : (props.live ? tr("fleet.status.checkingMachine") : tr("fleet.status.notConnected")))
                : props.unavailable === null
                  ? summaryLine(view, live, tr)
                  : tr("fleet.status.lastKnownReason", { reason: formatFleetErrorMessage(props.unavailable) })}
            </div>
          </div>
          {props.headerAction}
          <Tabs
            tab={props.tab}
            onTab={props.onTab}
            analysis
            showDevices={props.devicesPanel !== undefined}
            showRouting={props.routingPanel !== undefined}
          />
        </div>

        {props.controlBand}

        {props.tab === "devices" && props.devicesPanel !== undefined ? (
          <div
            key="devices"
            role="tabpanel"
            id="fleet-devices-panel"
            aria-labelledby="fleet-tab-devices"
            data-goat-view-enter=""
            style={{ display: "flex", flexDirection: "column", gap: 20, width: "100%" }}
          >
            {props.devicesPanel}
          </div>
        ) : props.tab === "routing" && props.routingPanel !== undefined ? (
          <div
            key="routing"
            role="tabpanel"
            id="fleet-routing-panel"
            aria-labelledby="fleet-tab-routing"
            data-goat-view-enter=""
            style={{ display: "flex", flexDirection: "column", gap: 20, width: "100%" }}
          >
            {props.routingPanel}
          </div>
        ) : view === null ? (
          <>
            {raftBanner}
            {props.unavailable !== null ? (
              <FleetUnavailableCard reason={props.unavailable} />
            ) : props.live ? (
              <FleetLoadingSkeleton />
            ) : (
              <FleetOfflineCard />
            )}
          </>
        ) : (
          <div
            key="table"
            role="tabpanel"
            id="fleet-table-panel"
            aria-labelledby="fleet-tab-table"
            data-goat-view-enter=""
            style={{ display: "flex", flexDirection: "column", gap: 20, width: "100%" }}
          >
            <FleetSummaryStrip
              view={view}
              cordonedCount={cordonedCount}
              drainingCount={drainingCount}
              drainedCount={drainedCount}
            />
            {raftBanner}
            {props.alerts}
            <FleetGraphCard
              view={visibleView ?? view}
              live={live}
              unavailable={props.unavailable}
              selected={props.selectedMachineId}
              summaryText={summaryLine(view, live, tr)}
              dotOf={dotOf}
              onSelect={toggle}
              onClearSelection={() => props.onSelectMachine(null)}
              onOpenSettings={props.onOpenSettings}
              onNewThread={props.onNewThread}
            />
            {(() => {
              const selectedMachine =
                props.selectedMachineId === null
                  ? undefined
                  : view.snapshot.machines.find((machine) => machine.id === props.selectedMachineId);
              return selectedMachine === undefined ? null : (
                <FleetMachineSessionsPanel
                  view={view}
                  machine={selectedMachine}
                  live={live}
                  cards={cards}
                  dotOf={dotOf}
                  onOpenThread={props.onOpenThread}
                  onOpenSettings={props.onOpenSettings}
                  onClearSelection={() => props.onSelectMachine(null)}
                />
              );
            })()}
            <FleetMachinesTable
              view={view}
              live={live}
              versions={versions}
              selected={props.selectedMachineId}
              hostControls={hostControls}
              statusNotice={statusNotice}
              statusNoticeIsError={statusNoticeIsError}
              onSelect={toggle}
              onClearSelection={() => props.onSelectMachine(null)}
              onOpenSettings={props.onOpenSettings}
              onToggleCordon={cordonHandler}
              onToggleDrain={drainHandler}
              onHideMachine={props.onHideMachine ? (id, hidden) => { void Promise.resolve(props.onHideMachine?.(id, hidden)).catch((err: unknown) => { setStatusNoticeIsError(true); setStatusNotice(errorMessageOf(err)); }); } : undefined}
              fallbackNotices={props.fallbackNotices}
              decommissions={props.decommissions}
              onDecommission={props.onDecommission && live ? setDecommissionTarget : undefined}
              onFinishDrain={finishDrainHandler}
              dotOf={dotOf}
              machineLine={(v, m, isLive) => machineLine(v, m, isLive, tr)}
            />
            {props.tableFooter}
          </div>
        )}
      </div>
      {decommissionTarget !== null && onDecommission !== undefined ? (
        <FleetDecommissionDialog
          machineId={decommissionTarget}
          machineLabel={view?.snapshot.machines.find((m) => m.id === decommissionTarget)?.label ?? decommissionTarget}
          record={props.decommissions?.[decommissionTarget]}
          onRequest={(options, action) => onDecommission(decommissionTarget, options, action)}
          onClose={() => setDecommissionTarget(null)}
        />
      ) : null}
    </div>
  );
}

export interface FleetSidebarProps {
  readonly snapshot: Goat2FleetSnapshot | null;
  readonly live: boolean;
  /** The host refused the feed after a snapshot: machines read as last known. */
  readonly unavailable?: string | null;
  readonly selectedMachineId: string | null;
  readonly onSelectMachine: (machineId: string | null) => void;
  readonly onOpenSettings: () => void;
  readonly onOpenDevices?: (() => void) | undefined;
  readonly devicesActive?: boolean | undefined;
}

/** Machines sidebar: search, Overview with need-you count, This machine, Your machines, Machine settings…. */
export function FleetSidebar(props: FleetSidebarProps) {
  const tr = useWebT();
  const view = useGoat2FleetView(props.snapshot, props.live, (props.unavailable ?? null) !== null);
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const machines = (view?.snapshot.machines ?? []).filter((m) => !view?.records.get(m.id)?.status?.hidden && (q === "" || m.label.toLowerCase().includes(q)));
  const current = machines.filter((m) => m.id === view?.currentMachineId);
  const others = machines.filter((m) => m.id !== view?.currentMachineId);
  const attention = overviewAttention(view) ?? 0;

  const group = (label: string) => (
    <div style={{ boxSizing: "border-box", paddingBottom: 4, paddingInline: 8, paddingTop: 12 }}>
      <div style={text(12, 16, FAINT, 500)}>{label}</div>
    </div>
  );

  const row = (machine: FleetMachine, line: string) => (
    <button
      key={machine.id}
      type="button"
      aria-pressed={props.selectedMachineId === machine.id}
      onClick={() => props.onSelectMachine(machine.id)}
      style={{
        all: "unset",
        cursor: "pointer",
        alignItems: "center",
        borderRadius: 8,
        boxSizing: "border-box",
        display: "flex",
        flexShrink: 0,
        gap: 10,
        height: 48,
        paddingInline: 8,
        backgroundColor:
          props.selectedMachineId === machine.id ? "var(--goat2-row-selected, #ECECEC)" : undefined,
      }}
    >
      <div
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          borderRadius: 8,
          boxShadow: "var(--goat2-border, #E6E6E6) 0px 0px 0px 1px inset",
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          height: 30,
          justifyContent: "center",
          position: "relative",
          width: 30,
        }}
      >
        <LaptopGlyph size={16} />
        {(() => {
          const dot = view ? sidebarDotOf(view, machine.id, props.live && !view.refused) : DOT.waiting;
          return dot === null ? null : (
            <div
              style={{
                backgroundColor: dot,
                border: "2px solid var(--goat2-sidebar, #F7F7F7)",
                borderRadius: 999,
                bottom: -2,
                boxSizing: "border-box",
                height: 10,
                position: "absolute",
                right: -2,
                width: 10,
              }}
            />
          );
        })()}
      </div>
      <div style={{ boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 1, minWidth: 0 }}>
        <div style={{ ...text(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
          {machine.label}
        </div>
        <div style={{ ...text(12, 16, MUTED), whiteSpace: "pre" }}>{line}</div>
      </div>
    </button>
  );

  return (
    <nav aria-label={tr("fleet.sidebar.ariaLabel")} style={{
        backgroundColor: "var(--surface-sidebar)",
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        flexShrink: 0,
        height: "100%",
        minWidth: 0,
        paddingBottom: 10,
        paddingInline: 8,
        paddingTop: 6,
        width: "100%",
      }}>
      <label
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-input-bg, #EDEDED)",
          borderRadius: 8,
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          gap: 8,
          height: 34,
          paddingInline: 10,
        }}
      >
        <svg width="15" height="15" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
          <circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          <path d="m20 20-3.5-3.5" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <input
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder={tr("fleet.sidebar.searchPlaceholder")}
          aria-label={tr("fleet.sidebar.searchPlaceholder")}
          style={{ all: "unset", flex: "1 1 0%", minWidth: 0, ...text(13, 18, INK) }}
        />
      </label>
      <div style={{ boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, overflowY: "auto" }}>
        <button
          type="button"
          aria-pressed={props.selectedMachineId === null}
          onClick={() => props.onSelectMachine(null)}
          style={{
            all: "unset",
            cursor: "pointer",
            alignItems: "center",
            backgroundColor: props.selectedMachineId === null ? "var(--goat2-row-selected, #ECECEC)" : undefined,
            borderRadius: 8,
            boxSizing: "border-box",
            display: "flex",
            flexShrink: 0,
            gap: 10,
            height: 36,
            marginTop: 8,
            paddingInline: 8,
          }}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
            <path d="M3 12h3l3-7 4 14 3-7h5" fill="none" stroke={INK} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          <div style={{ ...text(13, 18, INK, 500), flex: "1 1 0%" }}>{tr("fleet.sidebar.overview")}</div>
          {attention > 0 ? <div style={text(12, 17, NEEDS_YOU, 600)}>{attention}</div> : null}
        </button>
        {view !== null && current.length > 0 ? (
          <>
            {group(tr("fleet.sidebar.thisMachine"))}
            {current.map((m) => row(m, tr("fleet.sidebar.thisMachineLine", { line: machineLine(view, m, props.live, tr) })))}
          </>
        ) : null}
        {view !== null && others.length > 0 ? (
          <>
            {group(tr("fleet.sidebar.yourMachines"))}
            {others.map((m) => row(m, machineLine(view, m, props.live, tr)))}
          </>
        ) : null}
        {props.onOpenDevices ? (
          <>
            {group(tr("fleet.tabs.devices"))}
            <button
              type="button"
              data-fleet-sidebar-devices=""
              aria-pressed={props.devicesActive === true}
              onClick={props.onOpenDevices}
              style={{
                all: "unset",
                cursor: "pointer",
                alignItems: "center",
                backgroundColor: props.devicesActive ? "var(--goat2-row-selected, #ECECEC)" : undefined,
                borderRadius: 8,
                boxSizing: "border-box",
                display: "flex",
                flexShrink: 0,
                gap: 10,
                height: 36,
                paddingInline: 8,
              }}
            >
              <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
                <rect x="6.5" y="2.5" width="11" height="19" rx="2.5" fill="none" stroke={INK} strokeWidth="1.5" />
                <path d="M10.5 18.5h3" fill="none" stroke={INK} strokeWidth="1.5" strokeLinecap="round" />
              </svg>
              <div style={{ ...text(13, 18, INK, 500), flex: "1 1 0%" }}>{tr("fleet.sidebar.devicesEntry")}</div>
            </button>
          </>
        ) : null}
      </div>
      <button
        type="button"
        onClick={props.onOpenSettings}
        style={{
          all: "unset",
          cursor: "pointer",
          alignItems: "center",
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          borderRadius: 8,
          boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          gap: 6,
          height: 34,
          justifyContent: "center",
        }}
      >
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden data-icon="settings" style={{ flexShrink: 0 }}>
          <path d="M4 6h16M4 12h16M4 18h16" fill="none" stroke={INK} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          <circle cx="9" cy="6" r="2" fill="var(--goat2-surface, #FFFFFF)" stroke={INK} strokeWidth="1.5" />
          <circle cx="15" cy="12" r="2" fill="var(--goat2-surface, #FFFFFF)" stroke={INK} strokeWidth="1.5" />
          <circle cx="11" cy="18" r="2" fill="var(--goat2-surface, #FFFFFF)" stroke={INK} strokeWidth="1.5" />
        </svg>
        <div style={text(13, 18, INK, 500)}>{tr("fleet.sidebar.machineSettings")}</div>
      </button>
    </nav>
  );
}
