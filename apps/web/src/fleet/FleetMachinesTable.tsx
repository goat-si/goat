import { HostMachineConnection, MachineConnectionStatus } from "./MachineConnection.tsx";
import { useState, type CSSProperties } from "react";
import type { MachineDecommissionRecord, MachineStatus } from "@goat2/contracts-rs";
import type { FleetMachineOf as FleetMachine } from "@goat2/client/fleet-rows";
import { useWebT } from "../i18n/index.ts";
import { knownMachinePath } from "./machinePath.ts";
import { decommissionPill } from "./fleetDecommissionClient.ts";
import { machineLoadPercent } from "./hostMetrics";
import { fleetMachineState, type Goat2FleetView } from "./fleetAdapter";
import { FleetFilterBar } from "./FleetFilterBar";
import { FleetHostMenu } from "./FleetHostMenu";
import { FleetMachineSshRecovery } from "./FleetMachineSshRecovery";
import {
  FLEET_VIRTUALIZE_THRESHOLD,
  fleetTableOrder,
  formatRelayBytes,
  machineMatchesQuery,
  machineMatchesStatusFilter,
  type FleetHostControlState,
  type FleetStatusFilter,
} from "./fleetHelpers";
import { HomeHostTag, HostControlTag } from "./FleetSummaryStrip";
import { FleetVirtualList } from "./FleetVirtualList";
import { formatGoatVersion, type FleetMachineVersions } from "./fleetVersions";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { isImeComposingEvent } from "../ui-state/ime.ts";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";
const NEEDS_YOU = "var(--goat2-accent-blue, #0169CC)";

const text = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: FONT,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

/** A machine's decommission progress on its row (#4437): waiting on runs, running, stopped, done or aborted. */
function DecommissionPillTag({ record }: { readonly record: MachineDecommissionRecord | undefined }) {
  const webT = useWebT();
  const pill = decommissionPill(record);
  if (pill === null) return null;
  const label =
    pill.key === "fleet.decommission.pill.waiting"
      ? webT(pill.key, { count: pill.count })
      : pill.key === "fleet.decommission.pill.failed"
        ? webT(pill.key, { reason: pill.reason })
        : webT(pill.key);
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <span
            role="status"
            data-decommission-pill={record?.state}
            style={{
              ...text(12, 16, pill.key === "fleet.decommission.pill.failed" ? "var(--signal-danger, var(--goat2-danger, #D83A3A))" : MUTED, 500),
              borderRadius: 6,
              boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
              // Shrinks before the machine's name does; the tooltip shows the whole line.
              flexShrink: 4,
              maxWidth: 96,
              minWidth: 0,
              overflow: "hidden",
              paddingInline: 6,
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
          />
        }
      >
        {label}
      </TooltipTrigger>
      <TooltipPopup>{label}</TooltipPopup>
    </Tooltip>
  );
}

function LaptopGlyph({ size, color = INK }: { readonly size: number; readonly color?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0, display: "inline-block" }}>
      <path d="M4 6.5A1.5 1.5 0 0 1 5.5 5h13A1.5 1.5 0 0 1 20 6.5V16H4z" fill="none" stroke={color} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M2 18.5h20" fill="none" stroke={color} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

const percent = (used: number, total: number) =>
  total > 0 ? Math.min(100, Math.max(0, Math.round((used / total) * 100))) : null;

const ROW_HEIGHT = 50;

function Bar({ value, dim }: { readonly value: number | null; readonly dim: boolean }) {
  return (
    <div style={{ alignItems: "center", boxSizing: "border-box", display: "flex", gap: 6, minWidth: 0, width: "100%", opacity: dim ? 0.55 : 1 }}>
      <div style={{ backgroundColor: "var(--goat2-surface-muted, #EEEEEE)", borderRadius: 999, boxSizing: "border-box", flex: "1 1 0%", height: 4, maxWidth: 44, minWidth: 24, overflow: "clip" }}>
        <div style={{ backgroundColor: INK, boxSizing: "border-box", height: 4, width: `${value ?? 0}%` }} />
      </div>
      <div
        data-fleet-percent=""
        style={{
          ...text(12, 16, MUTED),
          flexShrink: 0,
          fontVariantNumeric: "tabular-nums",
          textAlign: "right",
          whiteSpace: "nowrap",
          width: 32,
        }}
      >
        {value === null ? "—" : `${value}%`}
      </div>
    </div>
  );
}

const line: CSSProperties = { overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", minWidth: 0 };

const compactGoatVersion = (version: string) =>
  formatGoatVersion(version.trim().replace(/^goat2-(?=v?\d)/i, ""));

/**
 * How the host reaches a machine right now: "Relay", or "Direct" with its route (GOAT 1 names the same two routes,
 * HubLinkLines.tsx:14-26 @ 916b5ccc1b2), with the relay bytes the host reports. "direct" without a route is the host's
 * fallback, not a measurement (fleet/machinePath.ts), so such a machine reads "Connected". The host sets the path only
 * while a remote is connected, so this machine and a machine that is away show a dash.
 */
function ConnectionCell({
  machineId,
  status,
  relayBytes,
  warningThreshold,
}: {
  readonly machineId: string;
  readonly status: MachineStatus | null;
  readonly relayBytes: number | undefined;
  readonly warningThreshold: number | null;
}) {
  const webT = useWebT();
  const known = status === null || fleetMachineState(status) !== "online" ? null : knownMachinePath(status);
  const pathLabel =
    known === "relay"
      ? webT("fleet.table.pathRelay")
      : known === "lan"
        ? webT("fleet.table.pathDirectLan")
        : known === "tailscale"
          ? webT("fleet.table.pathDirectTailscale")
          : status !== null && fleetMachineState(status) === "online" && status.path != null
            ? webT("fleet.table.pathConnected")
            : null;
  const bytes = relayBytes === undefined ? null : formatRelayBytes(relayBytes);
  return (
    <div
      role="cell"
      data-fleet-host-relay={machineId}
      data-fleet-path={known ?? (status !== null && fleetMachineState(status) === "online" && status.path != null ? "connected" : undefined)}
      style={{
        ...text(12, 16, MUTED),
        ...line,
        fontVariantNumeric: "tabular-nums",
        textAlign: "right",
        width: "100%",
      }}
    >
      {status && status.enabled !== false && (status.link?.phase === "reconnecting" || status.link?.phase === "connecting" || status.link?.reason) ? (
        <Tooltip>
          <TooltipTrigger
            render={
              <button
                type="button"
                onClick={(event) => event.stopPropagation()}
                style={{
                  ...line,
                  background: "transparent",
                  border: "none",
                  color: "inherit",
                  cursor: "pointer",
                  display: "block",
                  font: "inherit",
                  padding: 0,
                  textAlign: "right",
                  width: "100%",
                }}
              />
            }
          >
            <MachineConnectionStatus status={status} />
          </TooltipTrigger>
          <TooltipPopup><MachineConnectionStatus status={status} /></TooltipPopup>
        </Tooltip>
      ) : null}
      {pathLabel !== null && bytes !== null
        ? webT("fleet.table.pathWithBytes", { path: pathLabel, bytes })
        : (pathLabel ?? bytes ?? "—")}
      {relayBytes !== undefined && warningThreshold !== null && relayBytes >= warningThreshold ? <span data-fleet-device-relay-warning={machineId} aria-label={webT("relay.deviceWarning", { threshold: formatRelayBytes(warningThreshold) })}> · {webT("relay.warningShort")}</span> : null}
    </div>
  );
}

/** "GOAT <v>" and, once the update check answered, whether a newer GOAT is out (v1 versionSkew.ts:47-75). */
function VersionCell({ versions }: { readonly versions: FleetMachineVersions | undefined }) {
  const webT = useWebT();
  const goat = versions?.goat ?? null;
  const latest = versions?.goatState === "behind" ? versions.goatLatest : null;
  const currentLabel = goat === null ? "—" : webT("fleet.table.goatVersion", { version: compactGoatVersion(goat) });
  const latestLabel = latest === null ? null : webT("fleet.table.versionAvailable", { version: compactGoatVersion(latest) });
  return (
    <div role="cell" data-fleet-version="" style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", minWidth: 0 }}>
      <div style={{ ...text(12, 16, INK), ...line }}>{currentLabel}</div>
      {latestLabel !== null ? (
        <div style={{ ...text(12, 16, NEEDS_YOU), ...line }}>{latestLabel}</div>
      ) : versions?.goatState === "current" ? (
        <div style={{ ...text(12, 16, FAINT), ...line }}>{webT("fleet.table.upToDate")}</div>
      ) : null}
    </div>
  );
}

/** Installed provider runtimes and how many are behind their latest release (v1 provider behind_latest). */
function ProvidersCell({ versions }: { readonly versions: FleetMachineVersions | undefined }) {
  const webT = useWebT();
  const providers = versions?.providers ?? [];
  if (providers.length === 0) {
    return <div role="cell" data-fleet-providers="" style={text(12, 16, FAINT)}>—</div>;
  }
  const behind = providers.filter((p) => p.latest !== null).length;
  const summary = [...providers]
    .sort((a, b) => Number(b.latest !== null) - Number(a.latest !== null))
    .map((p) => (p.latest === null ? `${p.label} ${p.current}` : `${p.label} ${p.current} → ${p.latest}`))
    .join(" · ");
  return (
    <div role="cell" data-fleet-providers="" style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", minWidth: 0 }}>
      {/* Behind runtimes first, each with the version it can update to, so a narrow column still shows them. */}
      <div style={{ ...text(12, 16, INK), ...line }}>
        {summary}
      </div>
      <div style={{ ...text(12, 16, behind > 0 ? NEEDS_YOU : FAINT), ...line }}>
        {behind > 0
          ? webT(behind === 1 ? "fleet.table.providerUpdates.one" : "fleet.table.providerUpdates.other", { count: behind })
          : webT("fleet.table.upToDate")}
      </div>
    </div>
  );
}

export interface FleetMachinesTableProps {
  readonly view: Goat2FleetView;
  readonly live: boolean;
  /** Each machine's GOAT and provider versions (fleetVersions.ts), or null before the fleet view exists. */
  readonly versions?: ReadonlyMap<string, FleetMachineVersions> | null | undefined;
  readonly selected: string | null;
  readonly hostControls: FleetHostControlState;
  readonly statusNotice: string | null;
  readonly statusNoticeIsError?: boolean | undefined;
  readonly onSelect: (id: string) => void;
  readonly onClearSelection?: (() => void) | undefined;
  readonly onOpenSettings: (machineId: string) => void;
  readonly onToggleCordon?: ((machineId: string) => void) | undefined;
  readonly onToggleDrain?: ((machineId: string) => void) | undefined;
  readonly onHideMachine?: ((machineId: string, hidden: boolean) => void) | undefined;
  /** Decommissions by device id (#4437): a row shows its progress pill. */
  readonly decommissions?: Readonly<Record<string, MachineDecommissionRecord>> | undefined;
  /** Opens the decommission dialog for a remote machine (#4437). */
  readonly onDecommission?: ((machineId: string) => void) | undefined;
  readonly fallbackNotices?: Readonly<Record<string, string | undefined>> | undefined;
  readonly onFinishDrain?: ((machineId: string) => void) | undefined;
  readonly dotOf: (view: Goat2FleetView, id: string, live: boolean) => string;
  readonly machineLine: (view: Goat2FleetView, machine: FleetMachine, live: boolean) => string;
}

export function FleetMachinesTable(props: FleetMachinesTableProps) {
  const webT = useWebT();
  const { view, live, hostControls, statusNotice } = props;
  const [recovery, setRecovery] = useState<{ name: string; lastSeen: string | null } | null>(null);
  const [query, setQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<FleetStatusFilter>("all");
  const [showHidden, setShowHidden] = useState(false);

  const isHidden = (id: string) => view.records.get(id)?.status?.hidden === true;
  const hiddenCount = view.snapshot.machines.filter((machine) => isHidden(machine.id)).length;
  const allMachines = view.snapshot.machines.filter((machine) => showHidden || !isHidden(machine.id));
  const showFilters = allMachines.length > FLEET_VIRTUALIZE_THRESHOLD;
  const ordered = fleetTableOrder(allMachines, view.currentMachineId);
  const hasExplicitFilter = showFilters && (query.trim() !== "" || statusFilter !== "all");
  const selectedRow =
    props.selected === null || hasExplicitFilter
      ? undefined
      : ordered.find((machine) => machine.id === props.selected);
  const scopedToSelected = selectedRow !== undefined && allMachines.length > 1;
  const filteredMachines = hasExplicitFilter
    ? ordered.filter(
        (machine) =>
          machineMatchesQuery(machine.label, machine.id, query) &&
          machineMatchesStatusFilter(view, machine.id, live, statusFilter),
      )
    : scopedToSelected
      ? [selectedRow]
      : ordered;

  const hasCpu = filteredMachines.some((machine) => view.samples.get(machine.id)?.loadPerCore === null);
  const hasLoad = filteredMachines.some((machine) => view.samples.get(machine.id)?.loadPerCore != null);
  const cpuLabel = webT("fleet.analysis.colCpu");
  const loadLabel = webT("fleet.table.colLoad");
  const columnLabel = !hasCpu ? loadLabel : hasLoad ? `${webT("settings.machines.card.load")} / ${cpuLabel}` : cpuLabel;

  const renderRow = (machine: FleetMachine) => {
    const sample = view.samples.get(machine.id);
    const versions = props.versions?.get(machine.id);
    const answering = machine.answering && live;
    const isHome = view.homeMachineId !== null && machine.id === view.homeMachineId;
    const relayBytes = view.relayBytesByMachine.get(machine.id);
    const controlMode = hostControls[machine.id] ?? "active";
    const record = view.records.get(machine.id);
    const identityBlocked = view.identityBlockedIds.has(machine.id);

    return (
      <div
        key={machine.id}
        role="row"
        data-fleet-machine-row={machine.id}
        aria-current={props.selected === machine.id || undefined}
        tabIndex={0}
        className="fleet-machines-grid"
        onClick={() => props.onSelect(machine.id)}
        onKeyDown={(event) => {
          if (event.target === event.currentTarget && !isImeComposingEvent(event) && (event.key === "Enter" || event.key === " ")) {
            event.preventDefault();
            props.onSelect(machine.id);
          }
        }}
        style={{
          borderBottom: "1px solid var(--goat2-line, #F0F0F0)",
          boxSizing: "border-box",
          height: ROW_HEIGHT,
          minHeight: ROW_HEIGHT,
          cursor: "pointer",
          opacity: isHidden(machine.id) ? 0.6 : 1,
          backgroundColor:
            props.selected === machine.id ? "var(--goat2-surface-subtle, #FAFAFA)" : undefined,
        }}
      >
        <div
          role="cell"
          style={{
            alignItems: "center",
            boxSizing: "border-box",
            display: "flex",
            flexWrap: "nowrap",
            gap: 6,
            minWidth: 0,
            overflow: "hidden",
          }}
        >
          <div style={{ backgroundColor: props.dotOf(view, machine.id, live), borderRadius: 999, flexShrink: 0, height: 7, width: 7 }} />
          <LaptopGlyph size={15} />
          <div
            style={{ ...text(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", minWidth: 0 }}
          >
            {machine.label}
          </div>
          {isHome ? <HomeHostTag /> : null}
          {isHidden(machine.id) ? <span>{webT("fleet.visibility.hidden")}</span> : null}
          <DecommissionPillTag record={props.decommissions?.[machine.id]} />
          <HostControlTag mode={controlMode} />
        </div>

        <div
          role="cell"
          data-fleet-running=""
          style={{
            ...text(13, 18, INK),
            fontVariantNumeric: "tabular-nums",
            opacity: answering ? 1 : 0.55,
            textAlign: "right",
            whiteSpace: "nowrap",
          }}
        >
          {machine.answering && view.runningKnownIds.has(machine.id) ? machine.running : "—"}
        </div>

        {sample === undefined ? (
          <>
            <div role="cell" style={{ ...text(12, 16, FAINT), ...line }}>
              {props.machineLine(view, machine, live)}
            </div>
            <div role="cell" />
            <div role="cell" />
          </>
        ) : (
          <>
            <Tooltip>
              <TooltipTrigger render={<div role="cell" style={{ minWidth: 0 }} />}>
                <Bar value={Math.min(100, machineLoadPercent(sample))} dim={!answering} />
              </TooltipTrigger>
              <TooltipPopup>{sample.loadPerCore == null ? cpuLabel : loadLabel}</TooltipPopup>
            </Tooltip>
            <div role="cell" style={{ minWidth: 0 }}>
              <Bar value={percent(sample.memoryUsedBytes, sample.memoryTotalBytes)} dim={!answering} />
            </div>
            <div role="cell" style={{ minWidth: 0 }}>
              <Bar value={percent(sample.disk.totalBytes - sample.disk.availableBytes, sample.disk.totalBytes)} dim={!answering} />
            </div>
          </>
        )}

        <VersionCell versions={versions} />
        <ProvidersCell versions={versions} />

        <ConnectionCell
          machineId={machine.id}
          status={live ? (view.records.get(machine.id)?.status ?? null) : null}
          relayBytes={relayBytes}
          warningThreshold={view.relay?.deviceWarningBytes ?? null}
        />

        <div
          role="cell"
          data-fleet-machine-actions={machine.id}
          style={{
            alignItems: "center",
            boxSizing: "border-box",
            display: "flex",
            flexWrap: "nowrap",
            gap: 5,
            justifyContent: "flex-end",
            minWidth: 0,
            whiteSpace: "nowrap",
          }}
        >
          {live && machine.id !== view.currentMachineId && record && (record.status.enabled !== undefined || record.status.link !== undefined) && !identityBlocked ? <HostMachineConnection status={record.status} live={live} compact /> : null}
          {isHidden(machine.id) && props.onHideMachine ? <button type="button" className="hover:bg-[var(--surface-hover)]" style={{ color: "var(--fg-muted)" }} onClick={(event) => { event.stopPropagation(); props.onHideMachine?.(machine.id, false); }}>{webT("fleet.visibility.show")}</button> : null}
          <button
            type="button"
            onClick={(event) => {
              event.stopPropagation();
              props.onOpenSettings(machine.id);
            }}
            className="bg-transparent transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)]"
            style={{
              all: "unset",
              alignItems: "center",
              borderRadius: 6,
              boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
              boxSizing: "border-box",
              cursor: "pointer",
              display: "inline-flex",
              flexShrink: 0,
              height: 26,
              justifyContent: "center",
              paddingInline: 8,
              whiteSpace: "nowrap",
              ...text(12, 16, MUTED),
            }}
          >
            {webT("fleet.table.settings")}
          </button>
          <FleetHostMenu
            machineId={machine.id}
            machineLabel={machine.label}
            controlMode={controlMode}
            onSshRecovery={record?.status && fleetMachineState(record.status) === "offline" ? () => setRecovery({ name: machine.label, lastSeen: record.status.lastSeenAt ?? null }) : undefined}
            onToggleCordon={props.onToggleCordon}
            onToggleDrain={props.onToggleDrain}
            onFinishDrain={props.onFinishDrain}
            onOpenSettings={props.onOpenSettings}
            hidden={isHidden(machine.id)}
            onHideMachine={machine.id !== view.currentMachineId ? props.onHideMachine : undefined}
            onDecommission={machine.id !== view.currentMachineId ? props.onDecommission : undefined}
          />
          {props.fallbackNotices?.[machine.id] ? <span role="status">{webT(props.fallbackNotices[machine.id] === "older" ? "fleet.visibility.older" : props.fallbackNotices[machine.id] === "local_resume" ? "fleet.visibility.localResume" : props.fallbackNotices[machine.id] === "local_kept" ? "fleet.visibility.localKept" : "fleet.visibility.unreachable", { name: machine.label })}</span> : null}
        </div>
      </div>
    );
  };

  return (
    <section
      aria-label={webT("fleet.table.sectionAria")}
      style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 10, minWidth: 0, width: "100%" }}
    >
      {recovery && <FleetMachineSshRecovery name={recovery.name} lastSeen={recovery.lastSeen} onClose={() => setRecovery(null)} />}
      <div style={{ alignItems: "center", boxSizing: "border-box", display: "flex", flexShrink: 0, flexWrap: "wrap", gap: 8, justifyContent: "space-between" }}>
        <div style={text(13, 18, INK, 600)}>{webT("fleet.table.heading")}</div>
        {scopedToSelected ? (
          <div
            data-fleet-table-scoped=""
            style={{ alignItems: "center", display: "inline-flex", gap: 8, ...text(12, 17, MUTED) }}
          >
            <span style={{ fontVariantNumeric: "tabular-nums" }}>
              {webT("fleet.table.showingScoped", { total: allMachines.length })}
            </span>
            {props.onClearSelection ? (
              <>
                <span aria-hidden style={{ color: FAINT }}>·</span>
                <button
                  type="button"
                  data-fleet-table-show-all=""
                  onClick={props.onClearSelection}
                  className="bg-transparent transition-colors hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  style={{
                    background: "none",
                    border: "none",
                    borderRadius: 4,
                    cursor: "pointer",
                    paddingBlock: 1,
                    paddingInline: 2,
                    ...text(12, 17, INK, 500),
                  }}
                >
                  {webT("fleet.graph.showAll")}
                </button>
              </>
            ) : null}
          </div>
        ) : (
          <div style={text(12, 17, FAINT)}>{webT("fleet.table.subtitle")}</div>
        )}
      </div>

      {showFilters ? (
        <FleetFilterBar
          query={query}
          onQueryChange={setQuery}
          statusFilter={statusFilter}
          onStatusFilterChange={setStatusFilter}
          totalCount={allMachines.length}
          matchedCount={filteredMachines.length}
        />
      ) : null}

      {hiddenCount > 0 ? <button type="button" aria-pressed={showHidden} onClick={() => setShowHidden(!showHidden)} className="hover:bg-[var(--surface-hover)]" style={{ color: "var(--fg-muted)" }}>{webT(showHidden ? "fleet.visibility.hideHidden" : "fleet.visibility.showHidden", { count: hiddenCount })}</button> : null}
      {statusNotice ? (
        <div
          role={props.statusNoticeIsError ? "alert" : "status"}
          aria-live={props.statusNoticeIsError ? undefined : "polite"}
          data-fleet-action-feedback=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            borderRadius: 8,
            boxShadow: `${props.statusNoticeIsError ? "var(--goat2-danger-border, #F2C9C9)" : "var(--goat2-border, #ECECEC)"} 0px 0px 0px 1px inset`,
            paddingBlock: 6,
            paddingInline: 10,
            ...text(12, 16, props.statusNoticeIsError ? "var(--goat2-danger-text, #b42318)" : MUTED),
          }}
        >
          {statusNotice}
        </div>
      ) : null}

      <div data-fleet-machines-scroll="" style={{ minWidth: 0, overflowX: "auto" }}>
      <div
        role="table"
        data-fleet-machines-table=""
        style={{
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          borderRadius: 12,
          boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          minHeight: 0,
          minWidth: filteredMachines.length > FLEET_VIRTUALIZE_THRESHOLD ? 1020 : 1000,
          width: "100%",
        }}
      >
        <div role="rowgroup" style={filteredMachines.length > FLEET_VIRTUALIZE_THRESHOLD ? { overflowY: "auto", scrollbarGutter: "stable" } : undefined}>
          <div
            role="row"
            className="fleet-machines-grid"
            style={{
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              borderBottom: "1px solid var(--goat2-line, #F0F0F0)",
              paddingBlock: 8,
            }}
          >
            <div role="columnheader" style={{ ...text(12, 16, FAINT), ...line }}>{webT("fleet.table.colMachine")}</div>
            <div role="columnheader" style={{ ...text(12, 16, FAINT), ...line, textAlign: "right" }}>{webT("fleet.table.colRunning")}</div>
            <div role="columnheader" style={{ ...text(12, 16, FAINT), ...line }}>{columnLabel}</div>
            <div role="columnheader" style={{ ...text(12, 16, FAINT), ...line }}>{webT("fleet.table.colMemory")}</div>
            <div role="columnheader" style={{ ...text(12, 16, FAINT), ...line }}>{webT("fleet.table.colDisk")}</div>
            <div role="columnheader" style={{ ...text(12, 16, FAINT), ...line }}>{webT("fleet.table.colVersion")}</div>
            <div role="columnheader" style={{ ...text(12, 16, FAINT), ...line }}>{webT("fleet.table.colProviders")}</div>
            <div role="columnheader" style={{ ...text(12, 16, FAINT), ...line, textAlign: "right" }}>{webT("fleet.table.colConnection")}</div>
            <div role="columnheader" aria-label={webT("fleet.table.colActionsAria")} />
          </div>
        </div>

        {filteredMachines.length === 0 ? (
          <div role="rowgroup">
            <div
              role="row"
              data-fleet-empty-filter=""
              style={{ paddingBlock: 22, paddingInline: 14, textAlign: "center", ...text(12, 17, MUTED) }}
            >
              <div role="cell">{webT("fleet.table.emptyFilter")}</div>
            </div>
          </div>
        ) : (
          <FleetVirtualList
            items={filteredMachines}
            rowHeight={ROW_HEIGHT}
            maxViewportHeight={520}
            listRole="rowgroup"
            renderItem={(machine) => renderRow(machine)}
          />
        )}
      </div>
      </div>
    </section>
  );
}
