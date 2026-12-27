// GOAT 2 Fleet Analysis tab: telemetry header (running, need you, hottest host, sample time), fluid summary strip,
// Threads overview, and filterable/virtualized Hosts list with CPU sparklines, memory meters, load, relay bytes, and
// overflow host actions.
import { useState, type CSSProperties, type ReactNode } from "react";
import type { EnvironmentId, HostStatusEntry } from "@goat2/contracts";
import type { FleetHeatTier } from "@goat2/client/fleet-rows";
import { cpuPercent, loadPerCore, memoryPercent } from "@goat2/client/host-metrics";
import { useWebLocale, useWebT, webT as translate } from "../i18n/index.ts";
import { formatFleetErrorMessage } from "./fleetErrorFormat";
import { isControlPlaneDegraded } from "./fleetControlMeta.ts";
import {
  fleetHostRows,
  hottestHost,
  hottestReading,
  signalTier,
  sparklinePath,
} from "../components/fleet/fleetTelemetry";
import type { Goat2FleetView } from "./fleetAdapter";
import { FleetFilterBar } from "./FleetFilterBar";
import { FleetHostMenu } from "./FleetHostMenu";
import {
  countHostControlModes,
  FLEET_VIRTUALIZE_THRESHOLD,
  formatRelayBytes,
  machineMatchesQuery,
  machineMatchesStatusFilter,
  pruneReconciledOverrides,
  reconcileHostControls,
  type FleetHostControlState,
  type FleetStatusFilter,
  type PendingHostControlOverrides,
} from "./fleetHelpers";
import { FleetRaftRecoveryBanner } from "./FleetRaftRecoveryBanner";
import { FleetSummaryStrip, HomeHostTag, HostControlTag } from "./FleetSummaryStrip";
import { FleetVirtualList } from "./FleetVirtualList";
import { uiDateTimeFormat } from "../uiDateTime.ts";

const MONO = '"Geist Mono", ui-monospace, monospace';
const SANS = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const DIM = "var(--goat2-muted, #6B7780)";
const RULE = "var(--goat2-analysis-rule, #E6EBEF)";
const ACCENT = "var(--goat2-fleet-accent, #0A84D6)";
const RUNNING = "var(--goat2-fleet-running, #2F80ED)";
const OK = "var(--goat2-fleet-ok, #059669)";
const TIER: Record<FleetHeatTier, string> = {
  normal: ACCENT,
  warm: "var(--goat2-fleet-warm, #D97706)",
  hot: "var(--goat2-fleet-hot, #EA580C)",
  burning: "var(--goat2-danger-strong, #DC2626)",
};
const NEEDS_YOU = "var(--signal-needs)";

const label = (size = 12): CSSProperties => ({
  boxSizing: "border-box",
  color: DIM,
  fontFamily: MONO,
  fontSize: Math.max(12, size),
  letterSpacing: "0.08em",
  lineHeight: "16px",
  whiteSpace: "pre",
});

const mono = (color: string, size = 12): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: MONO,
  fontSize: size,
  lineHeight: "16px",
  whiteSpace: "pre",
});

const CLOCK_OPTIONS: Intl.DateTimeFormatOptions = {
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
};

function Stat(props: {
  readonly dot: string;
  readonly name: string;
  readonly value: number | string;
  readonly line?: string;
}) {
  return (
    <div style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 2 }}>
      <div style={{ alignItems: "center", boxSizing: "border-box", display: "flex", gap: 10 }}>
        <div style={{ backgroundColor: props.dot, borderRadius: 4, flexShrink: 0, height: 7, width: 7 }} />
        <div style={{ ...label(12), color: INK }}>{props.name}</div>
        <div style={{ borderTop: "1px dotted var(--goat2-analysis-dotted, #C9D3DA)", flexGrow: 1, height: 0, marginTop: 2 }} />
        <div
          style={{
            boxSizing: "border-box",
            color: INK,
            fontFamily: MONO,
            fontSize: 34,
            fontVariantNumeric: "tabular-nums",
            fontWeight: 600,
            lineHeight: "36px",
          }}
        >
          {props.value}
        </div>
      </div>
      {props.line === undefined ? null : (
        <div style={{ paddingLeft: 17, color: DIM, fontFamily: SANS, fontSize: 12, lineHeight: "16px" }}>
          {props.line}
        </div>
      )}
    </div>
  );
}

export interface FleetAnalysisProps {
  readonly view: Goat2FleetView;
  readonly live: boolean;
  readonly tabs: ReactNode;
  readonly unavailable: string | null;
  readonly alerts?: ReactNode;
  readonly raftBanner?: ReactNode;
  readonly hostControls?: FleetHostControlState | undefined;
  readonly statusNotice?: string | null | undefined;
  readonly statusNoticeIsError?: boolean | undefined;
  readonly onToggleCordon?: ((machineId: string) => void) | undefined;
  readonly onToggleDrain?: ((machineId: string) => void) | undefined;
  readonly onFinishDrain?: ((machineId: string) => void) | undefined;
  readonly onCordonMachine?: ((machineId: string, cordoned: boolean) => void | Promise<void>) | undefined;
  readonly onDrainMachine?: ((machineId: string, draining: boolean) => void | Promise<void>) | undefined;
  readonly onOpenSettings?: ((machineId: string) => void) | undefined;
}

function errorMessageOf(err: unknown): string {
  if (err instanceof Error && err.message.trim().length > 0) return formatFleetErrorMessage(err.message.trim());
  if (typeof err === "string" && err.trim().length > 0) return formatFleetErrorMessage(err.trim());
  return translate("fleet.analysis.requestFailed");
}

export function FleetAnalysis(props: FleetAnalysisProps) {
  const webT = useWebT();
  const locale = useWebLocale();
  const { view, live } = props;
  const [query, setQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<FleetStatusFilter>("all");
  const [pendingOverrides, setPendingOverrides] = useState<PendingHostControlOverrides>({});
  const [lastViewRef, setLastViewRef] = useState<unknown>(view);
  const [localNotice, setLocalNotice] = useState<string | null>(null);
  const [localNoticeIsError, setLocalNoticeIsError] = useState(false);

  let activeOverrides = pendingOverrides;
  if (lastViewRef !== view) {
    setLastViewRef(view);
    const pruned = pruneReconciledOverrides(view.drainStates, pendingOverrides, view);
    if (pruned !== pendingOverrides) {
      setPendingOverrides(pruned);
      activeOverrides = pruned;
    }
  }

  const hydratedLocalControls = reconcileHostControls(view.drainStates, activeOverrides, view);
  const hostControls = props.hostControls ?? hydratedLocalControls;
  const statusNotice = props.statusNotice !== undefined ? props.statusNotice : localNotice;
  const statusNoticeIsError =
    props.statusNoticeIsError !== undefined ? props.statusNoticeIsError : localNoticeIsError;

  const rollbackOverride = (
    machineId: string,
    overrideRef: PendingHostControlOverrides[string],
    machineLabel: string,
    err: unknown,
  ) => {
    setPendingOverrides((current) => {
      if (current[machineId] !== overrideRef) return current;
      const next = { ...current };
      delete next[machineId];
      return next;
    });
    setLocalNoticeIsError(true);
    setLocalNotice(webT("fleet.controls.errorMutation", { label: machineLabel, reason: errorMessageOf(err) }));
  };

  const cordonHandler: ((machineId: string) => void) | undefined = props.onToggleCordon
    ? props.onToggleCordon
    : props.onCordonMachine
      ? (machineId: string) => {
          const machineLabel = view.snapshot.machines.find((m) => m.id === machineId)?.label ?? machineId;
          const nextCordoned = hostControls[machineId] !== "cordoned";
          const overrideEntry = {
            mode: nextCordoned ? ("cordoned" as const) : ("active" as const),
            baseline: view.drainStates.get(machineId),
            snapshotRef: view,
          };
          setPendingOverrides((current) => ({
            ...current,
            [machineId]: overrideEntry,
          }));
          setLocalNoticeIsError(false);
          setLocalNotice(
            nextCordoned
              ? webT("fleet.controls.noticeCordoned", { label: machineLabel })
              : webT("fleet.controls.noticeUncordoned", { label: machineLabel }),
          );
          try {
            const result = props.onCordonMachine?.(machineId, nextCordoned);
            if (result !== undefined) {
              void Promise.resolve(result).catch((err: unknown) =>
                rollbackOverride(machineId, overrideEntry, machineLabel, err),
              );
            }
          } catch (err: unknown) {
            rollbackOverride(machineId, overrideEntry, machineLabel, err);
          }
        }
      : undefined;

  const drainHandler: ((machineId: string) => void) | undefined = props.onToggleDrain
    ? props.onToggleDrain
    : props.onDrainMachine
      ? (machineId: string) => {
          const machineLabel = view.snapshot.machines.find((m) => m.id === machineId)?.label ?? machineId;
          const currentMode = hostControls[machineId] ?? "active";
          const nextDraining = currentMode !== "draining" && currentMode !== "drained";
          const overrideEntry = {
            mode: nextDraining ? ("draining" as const) : ("active" as const),
            baseline: view.drainStates.get(machineId),
            snapshotRef: view,
          };
          setPendingOverrides((current) => ({
            ...current,
            [machineId]: overrideEntry,
          }));
          setLocalNoticeIsError(false);
          setLocalNotice(
            nextDraining
              ? webT("fleet.controls.noticeDraining", { label: machineLabel })
              : currentMode === "drained"
                ? webT("fleet.controls.noticeResumed", { label: machineLabel })
                : webT("fleet.controls.noticeDrainCancelled", { label: machineLabel }),
          );
          try {
            const result = props.onDrainMachine?.(machineId, nextDraining);
            if (result !== undefined) {
              void Promise.resolve(result).catch((err: unknown) =>
                rollbackOverride(machineId, overrideEntry, machineLabel, err),
              );
            }
          } catch (err: unknown) {
            rollbackOverride(machineId, overrideEntry, machineLabel, err);
          }
        }
      : undefined;

  const reports = new Map<EnvironmentId, ReadonlyArray<HostStatusEntry>>();
  for (const [id, entry] of view.entries) {
    reports.set(id as EnvironmentId, [
      live ? entry : ({ ...entry, reachability: "unreachable", lastKnown: true } as HostStatusEntry),
    ]);
  }

  const history = view.history;
  const rows = fleetHostRows({
    machines: view.snapshot.machines,
    sshAliases: new Map(),
    reports,
    primaryEnvironmentId: view.currentMachineId as EnvironmentId | null,
  });
  const hottest = hottestHost(rows, view.heat);
  const { totals } = view.snapshot;
  const reporting = rows.filter((row) => row.tone === "ok").length;

  const showFilters = rows.length > FLEET_VIRTUALIZE_THRESHOLD;
  const filteredRows = showFilters
    ? rows.filter((row) => {
        const id = row.machineId ?? row.key;
        if (!machineMatchesQuery(row.label, id, query)) return false;
        if (row.machineId === null) return statusFilter === "all";
        return machineMatchesStatusFilter(view, row.machineId, live, statusFilter);
      })
    : rows;

  const { cordoned: cordonedCount, draining: drainingCount, drained: drainedCount } =
    countHostControlModes(hostControls);
  const effectiveRaftBanner =
    props.raftBanner !== undefined
      ? props.raftBanner
      : isControlPlaneDegraded(view.controlPlane)
        ? <FleetRaftRecoveryBanner controlPlane={view.controlPlane} />
        : null;

  return (
    <div
      data-fleet-analysis=""
      role="tabpanel"
      id="fleet-analysis-panel"
      aria-labelledby="fleet-tab-analysis"
      style={{
        boxSizing: "border-box",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        position: "relative",
        width: "100%",
        backgroundColor: "var(--goat2-analysis-bg, var(--goat2-canvas, #FFFFFF))",
      }}
    >
      <header
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-analysis-header, #FAFBFCF2)",
          boxShadow: `${RULE} 0px -1px 0px inset`,
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          flexWrap: "wrap",
          gap: "10px 20px",
          minHeight: 60,
          paddingBlock: 10,
          paddingInline: 28,
          width: "100%",
        }}
      >
        <div style={{ alignItems: "center", display: "flex", gap: 10 }}>
          <div style={{ backgroundColor: ACCENT, borderRadius: 4, height: 7, width: 7 }} />
          <h1 style={{ margin: 0, color: INK, fontFamily: SANS, fontSize: 18, fontWeight: 600, lineHeight: "22px" }}>
            {webT("fleet.title")}
          </h1>
          <div style={{ ...label(12), color: ACCENT }}>{webT("fleet.analysis.telemetryBadge")}</div>
        </div>
        <div role="status" style={mono(DIM)}>
          {props.unavailable !== null ? (
            webT("fleet.status.lastKnownReason", { reason: formatFleetErrorMessage(props.unavailable) })
          ) : (
            <>
              {view.runningKnown
                ? webT("fleet.summary.runningCount", { count: totals.running })
                : webT("fleet.analysis.runningUnknown")}
              {view.attentionKnown && totals.attention > 0 ? (
                <>
                  {" "}
                  · <span style={{ color: NEEDS_YOU }}>{webT("fleet.summary.needYouCount", { count: totals.attention })}</span>
                </>
              ) : null}
            </>
          )}
        </div>
        {hottest === null ? null : (
          <div style={{ alignItems: "baseline", display: "flex", gap: 7 }}>
            <div style={label()}>{webT("fleet.analysis.hottest")}</div>
            <div style={{ color: INK, fontFamily: SANS, fontSize: 12, lineHeight: "16px", whiteSpace: "pre" }}>
              {hottest.row.label}
            </div>
            <div style={mono(TIER[hottest.tier])}>
              {hottest.cpu !== null ? `${webT("fleet.analysis.colCpu")} ${hottestReading(hottest)}` : hottestReading(hottest)}
            </div>
          </div>
        )}
        <div style={{ alignItems: "baseline", display: "flex", gap: 7 }}>
          <div style={label()}>{webT("fleet.analysis.sampled")}</div>
          <div style={{ ...mono(INK), fontVariantNumeric: "tabular-nums" }}>{uiDateTimeFormat(CLOCK_OPTIONS, locale).format(view.observedAt)}</div>
        </div>
        <div style={{ flexGrow: 1 }} />
        {props.tabs}
      </header>

      <div aria-hidden data-fleet-analysis-divider="" style={{ backgroundColor: "var(--goat2-border)", flexShrink: 0, height: 1, width: "100%" }} />

      <FleetSummaryStrip
        view={view}
        cordonedCount={cordonedCount}
        drainingCount={drainingCount}
        drainedCount={drainedCount}
        compact
      />

      {effectiveRaftBanner == null ? null : (
        <div style={{ boxSizing: "border-box", flexShrink: 0, width: "100%", paddingInline: 28, paddingTop: 14 }}>
          {effectiveRaftBanner}
        </div>
      )}

      {props.alerts == null ? null : (
        <div style={{ boxSizing: "border-box", flexShrink: 0, width: "100%", paddingInline: 28, paddingTop: 14 }}>
          {props.alerts}
        </div>
      )}

      <div className="fleet-analysis-grid" data-fleet-analysis-grid="">
        <section
          aria-label={webT("fleet.analysis.threadsAria")}
          className="fleet-analysis-threads"
          style={{
            boxSizing: "border-box",
            display: "flex",
            flexDirection: "column",
            gap: 18,
            minWidth: 0,
            padding: 24,
          }}
        >
          <div style={{ ...label(11), color: INK }}>{webT("fleet.analysis.threadsHeading")}</div>
          <Stat
            dot={RUNNING}
            name={webT("fleet.analysis.statRunning")}
            value={view.runningKnown ? totals.running : "—"}
            line={
              totals.machines === 1
                ? webT("fleet.analysis.onMachineOne", { count: totals.machines })
                : webT("fleet.analysis.onMachineOther", { count: totals.machines })
            }
          />
          <Stat
            dot={NEEDS_YOU}
            name={webT("fleet.analysis.statNeedYou")}
            value={view.attentionKnown ? totals.attention : "—"}
          />
        </section>

        <section
          aria-label={webT("fleet.analysis.hostsAria")}
          style={{
            boxSizing: "border-box",
            display: "flex",
            flexDirection: "column",
            gap: 14,
            minWidth: 0,
            padding: 24,
            width: "100%",
          }}
        >
          <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 12 }}>
            <div style={{ ...label(11), color: INK }}>
              {webT("fleet.analysis.hostsHeading", { reporting, total: totals.machines })}
            </div>
          </div>

          {showFilters ? (
            <FleetFilterBar
              query={query}
              onQueryChange={setQuery}
              statusFilter={statusFilter}
              onStatusFilterChange={setStatusFilter}
              totalCount={rows.length}
              matchedCount={filteredRows.length}
            />
          ) : null}

          {statusNotice !== null && statusNotice.length > 0 ? (
            <div
              role={statusNoticeIsError ? "alert" : "status"}
              aria-live={statusNoticeIsError ? undefined : "polite"}
              data-fleet-action-feedback=""
              style={{
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                borderRadius: "calc(var(--radius-control) - 2px)",
                boxShadow: `${statusNoticeIsError ? "var(--goat2-danger-border, #F2C9C9)" : RULE} 0px 0px 0px 1px inset`,
                color: statusNoticeIsError ? "var(--goat2-danger-text, #b42318)" : DIM,
                fontFamily: SANS,
                fontSize: 12,
                lineHeight: "16px",
                paddingBlock: 6,
                paddingInline: 10,
              }}
            >
              {statusNotice}
            </div>
          ) : null}

          <div
            className="fleet-analysis-host-grid"
            style={{ borderBottom: `1px solid ${RULE}`, paddingBottom: 8 }}
          >
            <div style={label()}>{webT("fleet.analysis.colHost")}</div>
            <div style={label()}>{webT("fleet.analysis.colCpu")}</div>
            <div style={label()}>{webT("fleet.analysis.colMem")}</div>
            <div style={{ ...label(), textAlign: "right" }}>{webT("fleet.analysis.colLoad")}</div>
            <div style={{ ...label(), textAlign: "right" }}>{webT("fleet.analysis.colRelay")}</div>
            <div aria-hidden />
          </div>

          {filteredRows.length === 0 ? (
            <div
              data-fleet-empty-filter=""
              style={{ color: DIM, fontFamily: SANS, fontSize: 12, lineHeight: "17px", paddingBlock: 18, textAlign: "center" }}
            >
              {webT("fleet.table.emptyFilter")}
            </div>
          ) : (
            <FleetVirtualList
              as="ul"
              items={filteredRows}
              rowHeight={56}
              maxViewportHeight={520}
              listStyle={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column" }}
              renderItem={(row) => {
                const metrics = row.entry?.metrics;
                const cpu = metrics ? cpuPercent(metrics) : null;
                const mem = metrics ? memoryPercent(metrics) : null;
                const load = metrics ? loadPerCore(metrics) : null;
                const samples = (row.sourceKey === null ? undefined : history.get(row.sourceKey)) ?? [];
                const stale = row.tone !== "ok";
                const cpuColor = TIER[signalTier("cpu", cpu)];
                const memColor = TIER[signalTier("memory", mem)];
                const current = row.machineId !== null && row.machineId === view.currentMachineId;
                const isHome =
                  row.machineId !== null &&
                  view.homeMachineId !== null &&
                  row.machineId === view.homeMachineId;
                const relayBytes =
                  row.machineId === null ? undefined : view.relayBytesByMachine.get(row.machineId);
                const hostId = row.machineId ?? row.key;
                const controlMode = hostControls[hostId] ?? "active";

                return (
                  <li
                    key={row.key}
                    data-fleet-host={hostId}
                    className="fleet-analysis-host-grid"
                    style={{
                      borderBottom: `1px solid ${RULE}`,
                      boxSizing: "border-box",
                      height: 56,
                      minHeight: 56,
                      overflow: "hidden",
                      opacity: stale ? 0.55 : 1,
                    }}
                  >
                    <div style={{ alignItems: "center", display: "flex", gap: 8, minWidth: 0, overflow: "hidden" }}>
                      <div
                        style={{
                          backgroundColor: stale ? DIM : OK,
                          borderRadius: 3,
                          flexShrink: 0,
                          height: 6,
                          width: 6,
                        }}
                      />
                      <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0, overflow: "hidden" }}>
                        <div
                          style={{
                            alignItems: "center",
                            display: "flex",
                            flexWrap: "nowrap",
                            gap: 6,
                            minWidth: 0,
                            overflow: "hidden",
                          }}
                        >
                          <span
                            style={{
                              color: INK,
                              fontFamily: SANS,
                              fontSize: 13,
                              fontWeight: 500,
                              lineHeight: "17px",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                              minWidth: 0,
                            }}
                          >
                            {row.label}
                          </span>
                          {isHome ? <HomeHostTag /> : null}
                          <HostControlTag mode={controlMode} />
                        </div>
                        <div style={{ ...mono(DIM, 10), lineHeight: "13px" }}>
                          {stale
                            ? webT("fleet.analysis.rowLastKnown")
                            : current
                              ? webT("fleet.analysis.rowThisDevice")
                              : webT("fleet.analysis.rowMachine")}
                        </div>
                      </div>
                    </div>

                    <div style={{ alignItems: "center", display: "flex", gap: 8, minWidth: 0 }}>
                      <svg
                        width="100%"
                        height="24"
                        viewBox="0 0 100 24"
                        preserveAspectRatio="none"
                        aria-hidden
                        style={{ flex: "1 1 0%", minWidth: 48, maxWidth: 120 }}
                      >
                        <line
                          x1="0"
                          y1="20.5"
                          x2="100"
                          y2="20.5"
                          stroke="var(--goat2-analysis-dotted, #C9D3DA)"
                          strokeDasharray="2 3"
                        />
                        <path
                          d={sparklinePath(samples.map((s) => s.cpu), 100, 24, 100)}
                          fill="none"
                          stroke={cpuColor}
                          strokeWidth="1.6"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                        />
                      </svg>
                      <div
                        style={{
                          ...mono(cpuColor),
                          flexShrink: 0,
                          fontVariantNumeric: "tabular-nums",
                          textAlign: "right",
                          width: 38,
                        }}
                      >
                        {cpu === null ? "—" : `${cpu}%`}
                      </div>
                    </div>

                    <div style={{ alignItems: "center", display: "flex", gap: 8, minWidth: 0 }}>
                      <div
                        role="meter"
                        aria-label={webT("fleet.analysis.memoryMeterAria", { name: row.label })}
                        aria-valuemin={0}
                        aria-valuemax={100}
                        aria-valuenow={mem ?? 0}
                        style={{
                          backgroundColor: RULE,
                          borderRadius: 3,
                          display: "flex",
                          flex: "1 1 0%",
                          height: 5,
                          minWidth: 36,
                        }}
                      >
                        <div style={{ backgroundColor: memColor, borderRadius: 3, height: 5, width: `${mem ?? 0}%` }} />
                      </div>
                      <div
                        style={{
                          ...mono(INK),
                          flexShrink: 0,
                          fontVariantNumeric: "tabular-nums",
                          textAlign: "right",
                          width: 34,
                        }}
                      >
                        {mem === null ? "—" : `${mem}%`}
                      </div>
                    </div>

                    <div
                      aria-label={webT("fleet.analysis.loadAria", {
                        value: load === null ? webT("fleet.analysis.unavailable") : load.toFixed(1),
                      })}
                      style={{
                        ...mono(DIM),
                        fontVariantNumeric: "tabular-nums",
                        textAlign: "right",
                      }}
                    >
                      {load === null ? "—" : load.toFixed(1)}
                    </div>

                    <div
                      data-fleet-host-relay={hostId}
                      style={{
                        ...mono(DIM),
                        fontVariantNumeric: "tabular-nums",
                        textAlign: "right",
                      }}
                    >
                      {relayBytes === undefined ? "—" : formatRelayBytes(relayBytes)}
                      {relayBytes !== undefined && view.relay?.deviceWarningBytes != null && relayBytes >= view.relay.deviceWarningBytes ? <span data-fleet-device-relay-warning={hostId} aria-label={webT("relay.deviceWarning", { threshold: formatRelayBytes(view.relay.deviceWarningBytes) })}> · {webT("relay.warningShort")}</span> : null}
                    </div>

                    <div style={{ display: "flex", justifyContent: "flex-end" }}>
                      <FleetHostMenu
                        machineId={hostId}
                        machineLabel={row.label}
                        controlMode={controlMode}
                        onToggleCordon={cordonHandler}
                        onToggleDrain={drainHandler}
                        onFinishDrain={props.onFinishDrain}
                        onOpenSettings={props.onOpenSettings}
                      />
                    </div>
                  </li>
                );
              }}
            />
          )}
        </section>
      </div>
    </div>
  );
}
