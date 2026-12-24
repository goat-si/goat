import { HostMachineConnection } from "../fleet/MachineConnection.tsx";
import { localizeHostError } from "../i18n/hostErrors";
// Settings › Machines: fleet machine list, Home & Relay summary rows with breadcrumb detail subpages,
// host-wired machine controls, capability-gated device pairing, and live diagnostics disclosure.
import { useEffect, useRef, useState } from "react";
import type { FleetAlert, FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { summarizeFleetHub } from "@goat2/client";
import { V1Boundary } from "../surfaces.ts";
import { ProviderUpdatesAction } from "../surfaces.settings.ts";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { useFleetControlSync, type FleetControlSyncResult } from "../fleet/fleetControlClient.ts";
import { machineLoadPercent } from "../fleet/hostMetrics";
import { fleetMachineState, machineOnline } from "../fleet/machineState.ts";
import { readHostRelayMetadata, shouldShowDeviceRelayWarning, formatRelayBytes } from "../fleet/fleetControlMeta.ts";
import {
  commandMessage,
  forgetKey,
  IdentityAlertCard,
  identityAlerts,
  SECURITY_RED,
  useMachineActions,
  type MachineActions,
} from "../fleet/machineActions.tsx";
import { useClient, useMachineInterest, useMachineOpenState } from "../host/HostProvider.tsx";
import { addMachineFleet, prefetchAddMachineDialog, useAddMachine } from "../fleet/useAddMachine.tsx";
import { dispatchToMachine } from "../fleet/dispatchToMachine.ts";
import { DevicesSection } from "./DevicesSection.tsx";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../i18n/index.ts";
import { SettingsBackToList, SettingsListDetail } from "./SettingsListDetail.tsx";
import {
  FAINT,
  INK,
  Laptop,
  MachineDetailsDisclosure,
  MachineSchedulingSection,
  MetricCard,
  MUTED,
  NEEDS_YOU,
  OnThisMachineSection,
  Plus,
  Row,
  mText,
} from "./machines/MachineControls.tsx";
import {
  HubBadge,
  HubRecoveryBanner,
  HubRoleSection,
  type SetHomeHandler,
  type StepDownHandler,
} from "./machines/HubRoleControls.tsx";
import type { SetVotersHandler } from "./machines/HubVoterControls.tsx";
import { MachineAvailabilityBadge } from "./machines/MachineAvailabilityBadge.tsx";
import {
  FleetTopologySummaryCard,
  MachinesHomeSubpage,
  MachinesRelaySubpage,
  parseMachinesSubpage,
  type MachinesSubpage,
} from "./machines/MachinesSubpages.tsx";
import { CARD_SURFACE, STRIP_SURFACE } from "../cardSurface.ts";

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export const SETTINGS_MACHINES_PATH = "/settings/machines";
export type { MachinesSubpage };

const GIB = 2 ** 30;

function formatOnlineCounts(machine: FleetMachine, webT: WebTranslate): string | null {
  if (machine.work === undefined) return null;
  const threadCount = machine.work.running + machine.work.attention;
  const agentCount = machine.work.agents.length;
  const threads =
    threadCount === 1
      ? webT("settings.machines.status.threadCountOne")
      : webT("settings.machines.status.threadCountOther", { count: threadCount });
  const agents =
    agentCount === 1
      ? webT("settings.machines.status.agentCountOne")
      : webT("settings.machines.status.agentCountOther", { count: agentCount });
  return webT("settings.machines.status.onlineCounts", { threads, agents });
}

function machineStateText(machine: FleetMachine, current: boolean, live: boolean, webT: WebTranslate): string {
  if (!live) return webT("settings.machines.status.reconnecting");
  // A machine switched Off here still arrives as online while Pen sees it (#4778): it reads as switched off.
  const state = fleetMachineState(machine.status);
  if (state === "online") {
    if (!current) {
      const counts = formatOnlineCounts(machine, webT);
      if (counts !== null) return counts;
    }
    return webT("settings.machines.status.online");
  }
  if (state === "goat_off" || state === "switched_off") {
    return webT("settings.machines.status.switchedOff");
  }
  if (state === "offline") {
    return webT("settings.machines.status.offline");
  }
  if (state === "update_needed") return webT("settings.machines.status.updateAvailable");
  if (state === "blocked") return webT("settings.machines.status.needsAttention");
  return webT("settings.machines.status.offline");
}

function statusLine(machine: FleetMachine, current: boolean, live: boolean, webT: WebTranslate): string {
  const state = machineStateText(machine, current, live, webT);
  return [
    state,
    current ? webT("settings.machines.thisMac") : null,
    machine.status.version ? `GOAT ${machine.status.version}` : null,
  ]
    .filter(Boolean)
    .join(" · ");
}

function dotOf(machine: FleetMachine, live: boolean): string | null {
  if (!live) return "var(--goat2-disabled-icon, #BDBDBD)";
  const state = fleetMachineState(machine.status);
  if (state === "online") return null;
  if (state === "update_needed" || state === "blocked") return NEEDS_YOU;
  return "var(--goat2-disabled-icon, #BDBDBD)";
}

const heldAlerts = (alerts: readonly FleetAlert[], id: string) =>
  alerts.filter((alert) => alert.holder?.nodeId === id);

function ForgetDevice({ machine, actions }: { readonly machine: FleetMachine; readonly actions: MachineActions }) {
  const webT = useWebT();
  const ref = machine.status.machine;
  const key = forgetKey(ref.nodeId);
  const busy = actions.pending.has(key);
  const error = actions.errors.get(key);
  return (
    <Row
      title={webT("settings.machines.forgetDevice")}
      last
      line={error ? localizeHostError(error) : webT("settings.machines.forgetDeviceLine")}
      control={
        <button
          type="button"
          disabled={busy}
          onClick={() => actions.forget(ref)}
          style={{
            all: "unset",
            alignItems: "center",
            borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
            boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
            boxSizing: "border-box",
            cursor: busy ? "default" : "pointer",
            display: "flex",
            flexShrink: 0,
            height: 30,
            opacity: busy ? 0.5 : 1,
            paddingInline: 12,
            ...mText(13, 16, SECURITY_RED, 500),
          }}
        >
          {webT("settings.machines.forgetDeviceAction")}
        </button>
      }
    />
  );
}

/** How long a Connect that the host accepted may wait for the machine's live sample before the button frees up again. */
const PEER_CONNECT_SAMPLE_WAIT_MS = 15_000;

/**
 * Quiet Connect button for online remote peers that are not yet streaming live telemetry; dials `open_machine` and holds
 * focus interest. It never stays disabled: a refusal frees it at once (the page shows the host's message), and an accepted
 * open frees it as "Try again" when no live sample arrives within PEER_CONNECT_SAMPLE_WAIT_MS. A live sample unmounts it.
 */
function PeerConnectButton({ machine }: { readonly machine: FleetMachine }) {
  const webT = useWebT();
  const client = useClient();
  const [phase, setPhase] = useState<"idle" | "requested" | "stalled">("idle");
  const requested = phase === "requested";
  const releaseRef = useRef<(() => void) | null>(null);
  const mountedRef = useRef(true);
  const sampleWaitRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- release held machine interest and the sample wait cleanly on unmount or machine change
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (sampleWaitRef.current !== null) clearTimeout(sampleWaitRef.current);
      sampleWaitRef.current = null;
      releaseRef.current?.();
      releaseRef.current = null;
    };
  }, [client, machine.status.machine.nodeId]);

  const handleConnect = () => {
    if (requested) return;
    setPhase("requested");
    if (sampleWaitRef.current !== null) clearTimeout(sampleWaitRef.current);
    sampleWaitRef.current = null;
    if (releaseRef.current === null) {
      releaseRef.current = client.holdMachineInterest(machine.status.machine, "focus", { open: false });
    }
    void client.openMachine(machine.status.machine).then((result) => {
      if (!mountedRef.current) return;
      if (!result.ok) {
        setPhase("idle");
        return;
      }
      sampleWaitRef.current = setTimeout(() => {
        sampleWaitRef.current = null;
        if (mountedRef.current) setPhase("stalled");
      }, PEER_CONNECT_SAMPLE_WAIT_MS);
    });
  };

  const label =
    phase === "requested"
      ? webT("settings.machines.peerConnecting")
      : phase === "stalled"
        ? webT("settings.machines.peerConnectRetry")
        : webT("settings.machines.peerConnect");

  return (
    <button
      type="button"
      data-peer-connect={machine.status.machine.nodeId}
      data-peer-connect-phase={phase}
      disabled={requested}
      onClick={handleConnect}
      style={{
        all: "unset",
        alignItems: "center",
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
        boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
        boxSizing: "border-box",
        cursor: requested ? "default" : "pointer",
        display: "flex",
        flexShrink: 0,
        height: 30,
        opacity: requested ? 0.65 : 1,
        paddingInline: 12,
        ...mText(12, 16, INK, 500),
      }}
    >
      {label}
    </button>
  );
}

/** The path to a remote machine as the host named it (TS-2): Tailnet direct (Pen's direct route over a Tailscale
 * address), LAN direct, or Relay. A path the host only assumed (direct with no route named, an older Pen) gets none. */
function routeKind(machine: FleetMachine): "tailnet" | "lan" | "relay" | null {
  if (machine.status.path === "relay") return "relay";
  if (machine.status.path !== "direct") return null;
  if (machine.status.directRoute === "tailscale") return "tailnet";
  if (machine.status.directRoute === "lan") return "lan";
  return null;
}

function RouteBadge({ machine }: { readonly machine: FleetMachine }) {
  const webT = useWebT();
  const kind = routeKind(machine);
  if (kind === null) return null;
  return (
    <span
      data-machine-route-badge={kind}
      style={{
        ...mText(12, 16, MUTED),
        flexShrink: 0,
      }}
    >
      {webT(`settings.machines.route.${kind}`)}
    </span>
  );
}

function Detail({
  machine,
  snapshot,
  current,
  live,
  alerts,
  actions,
  scheduling,
  onOpenSubpage,
  onSetHome,
  onStepDown,
}: {
  readonly machine: FleetMachine;
  readonly snapshot: FleetSnapshot | null;
  readonly current: boolean;
  readonly live: boolean;
  readonly alerts: readonly FleetAlert[];
  readonly actions: MachineActions;
  readonly scheduling: FleetControlSyncResult;
  readonly onOpenSubpage: (subpage: Exclude<MachinesSubpage, null>) => void;
  readonly onSetHome?: SetHomeHandler | undefined;
  readonly onStepDown?: StepDownHandler | undefined;
  readonly onSetVoters?: SetVotersHandler | undefined;
}) {
  const webT = useWebT();
  const client = useClient();
  const hubOverview = summarizeFleetHub(snapshot, live);
  const isCurrentHub =
    !hubOverview.singleMachineQuiet &&
    hubOverview.hubNodeId !== null &&
    hubOverview.hubNodeId === machine.status.machine.nodeId;
  // Switched Off here: its sample and work are from before the switch, so none of them are drawn (as in Fleet, #4778).
  const switchedOff = fleetMachineState(machine.status) === "switched_off";
  const sample = switchedOff ? null : (machine.sample ?? null);
  const relay = readHostRelayMetadata(snapshot);
  const held = heldAlerts(alerts, machine.status.machine.nodeId);
  const dot = held.length > 0 ? SECURITY_RED : dotOf(machine, live);
  const loadPercent = sample === null ? null : machineLoadPercent(sample);
  const freeGiB = sample === null ? null : Math.round((sample.memoryTotalBytes - sample.memoryUsedBytes) / GIB);
  const totalGiB = sample === null ? null : Math.round(sample.memoryTotalBytes / GIB);
  const waitingOnYou = switchedOff || machine.work === undefined ? "—" : String(machine.work.attention);
  const showPeerConnect =
    !current && live && machineOnline(machine.status) && (machine.sample == null || machine.cached === true);
  const openState = useMachineOpenState(current ? null : machine.status.machine.nodeId);
  const openError =
    !current && openState.status === "error"
      ? commandMessage({ type: "command_result", reqId: "", ok: false, error: openState.error })
      : null;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 22, marginInline: "auto", maxWidth: 1180, width: "100%" }}>
      <FleetTopologySummaryCard snapshot={snapshot} live={live} onOpenSubpage={onOpenSubpage} />
      <HubRecoveryBanner
        snapshot={snapshot}
        live={live}
        onSetHome={onSetHome}
        onOpenHomeSubpage={() => onOpenSubpage("home")}
      />
      {relay?.deviceWarningBytes != null && shouldShowDeviceRelayWarning(relay, machine.status.machine.nodeId) ? <div data-machine-relay-warning="">{webT("relay.deviceWarning", { threshold: formatRelayBytes(relay.deviceWarningBytes) })}</div> : null}

      <div style={{ alignItems: "center", display: "flex", gap: 14 }}>
        <div
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            borderRadius: "var(--radius-row)",
            display: "flex",
            flexShrink: 0,
            height: 44,
            justifyContent: "center",
            width: 44,
          }}
        >
          <Laptop size={22} />
        </div>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
            <h1 style={{ margin: 0, ...mText(20, 26, INK, 600) }}>{machine.status.machine.name}</h1>
            {isCurrentHub ? <HubBadge /> : null}
          </div>
          <div style={{ alignItems: "center", display: "flex", gap: 6 }}>
            {dot === null ? null : (
              <div style={{ backgroundColor: dot, borderRadius: 999, flexShrink: 0, height: 7, width: 7 }} />
            )}
            <div role="status" style={{ ...mText(13, 18, MUTED), fontVariantNumeric: "tabular-nums" }}>
              {statusLine(machine, current, live, webT)}
            </div>
            {current ? null : <RouteBadge machine={machine} />}
            <MachineAvailabilityBadge availability={sample?.availability} />
          </div>
        </div>
        {!current && live && machineOnline(machine.status) ? (
          <button
            type="button"
            data-machine-new-thread={machine.status.machine.nodeId}
            onClick={() => dispatchToMachine(machine.status.machine, { client })}
            style={{
              all: "unset",
              alignItems: "center",
              backgroundColor: "var(--fg-primary, #0F0F10)",
              borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
              boxSizing: "border-box",
              cursor: "pointer",
              display: "flex",
              flexShrink: 0,
              height: 30,
              paddingInline: 12,
              ...mText(12, 16, "var(--fg-on-primary, #FFFFFF)", 500),
            }}
          >
            {webT("fleet.add.newThreadShort")}
          </button>
        ) : null}
        {!current && live && !alerts.some((alert) => alert.machine.nodeId === machine.status.machine.nodeId) ? <HostMachineConnection key={machine.status.machine.nodeId} status={machine.status} live={live} /> : null}
        {showPeerConnect ? <PeerConnectButton key={`connect:${machine.status.machine.nodeId}`} machine={machine} /> : null}
      </div>

      {openError !== null ? (
        <div
          role="alert"
          data-peer-connect-error={machine.status.machine.nodeId}
          style={{
            ...STRIP_SURFACE,
            paddingBlock: 8,
            paddingInline: 12,
            ...mText(12, 16, "var(--goat2-danger-text, #B42318)"),
          }}
        >
          {openError}
        </div>
      ) : null}

      <div style={{ display: "flex", flexWrap: "wrap", gap: 10 }}>
        <MetricCard
          label={webT("settings.machines.card.running")}
          value={sample === null ? "—" : String(sample.admission.running)}
        />
        <MetricCard label={webT("settings.machines.card.waitingOnYou")} value={waitingOnYou} />
        <MetricCard
          label={sample?.loadPerCore === null ? webT("fleet.analysis.colCpu") : webT("settings.machines.card.load")}
          value={loadPercent === null ? "—" : `${loadPercent}%`}
          unit={sample?.loadPerCore == null ? undefined : webT("settings.machines.card.perCore")}
        />
        <MetricCard
          label={webT("settings.machines.card.memoryAvailable")}
          value={freeGiB === null ? "—" : `${freeGiB} GB`}
          unit={totalGiB === null ? undefined : webT("settings.machines.card.ofTotalGb", { total: totalGiB })}
        />
      </div>

      <HubRoleSection
        key={`hub:${machine.status.machine.nodeId}`}
        machine={machine}
        snapshot={snapshot}
        live={live}
        onSetHome={onSetHome}
        onStepDown={onStepDown}
      />

      {held.length === 0 ? null : (
        <section aria-label={webT("settings.machines.securityAlerts")} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {held.map((alert) => (
            <IdentityAlertCard key={alert.key} alert={alert} actions={actions} />
          ))}
        </section>
      )}

      {current ? <OnThisMachineSection /> : null}
      <MachineSchedulingSection key={`scheduling:${machine.status.machine.nodeId}`} machine={machine} control={scheduling} />
      {/* A host without a phone list shows no Devices section here; System › Devices says why. */}
      {current ? <DevicesSection unavailable={null} /> : null}

      <MachineDetailsDisclosure machine={machine} current={current} />

      {current ? null : (
        <section
          aria-label={webT("settings.machines.pairing")}
          style={{
            ...CARD_SURFACE,
            display: "flex",
            flexDirection: "column",
            overflow: "clip",
          }}
        >
          <ForgetDevice machine={machine} actions={actions} />
        </section>
      )}
    </div>
  );
}

function AlertDetail({ alert, actions }: { readonly alert: FleetAlert; readonly actions: MachineActions }) {
  const webT = useWebT();
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 22, marginInline: "auto", maxWidth: 1180, width: "100%" }}>
      <div style={{ alignItems: "center", display: "flex", gap: 14 }}>
        <div
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            borderRadius: "var(--radius-row)",
            display: "flex",
            flexShrink: 0,
            height: 44,
            justifyContent: "center",
            width: 44,
          }}
        >
          <Laptop size={22} color={MUTED} />
        </div>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <h1 style={{ margin: 0, ...mText(20, 26, INK, 600) }}>{alert.machine.name}</h1>
          <div role="status" style={mText(13, 18, MUTED)}>
            {webT("settings.machines.notPairedNode", { nodeId: alert.machine.nodeId })}
          </div>
        </div>
      </div>
      <IdentityAlertCard alert={alert} actions={actions} />
    </div>
  );
}

function MachineList(props: {
  readonly snapshot: FleetSnapshot | null;
  readonly live: boolean;
  readonly selected: string | null;
  readonly onSelect: (id: string) => void;
  readonly alerts: readonly FleetAlert[];
  readonly canAddMachine: boolean;
  readonly onAddMachine: () => void;
}) {
  const webT = useWebT();
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const all = props.snapshot?.machines ?? [];
  const matches = (m: FleetMachine) => q === "" || m.status.machine.name.toLowerCase().includes(q);
  const current = all[0] !== undefined && matches(all[0]) ? all[0] : null;
  const others = all.slice(1).filter(matches);
  const relay = readHostRelayMetadata(props.snapshot);
  const hubOverview = summarizeFleetHub(props.snapshot, props.live);

  const row = (machine: FleetMachine, line: string) => {
    const id = machine.status.machine.nodeId;
    const isHubRow = !hubOverview.singleMachineQuiet && hubOverview.hubNodeId === id;
    const held = heldAlerts(props.alerts, id).length > 0;
    const dot = held ? SECURITY_RED : dotOf(machine, props.live);
    const shown = held ? webT("settings.machines.claimedByUnknown", { line }) : line;
    return (
      <button
        key={id}
        type="button"
        aria-pressed={props.selected === id}
        onClick={() => props.onSelect(id)}
        style={{
          all: "unset",
          cursor: "pointer",
          alignItems: "center",
          backgroundColor: props.selected === id ? "var(--goat2-row-selected, #ECECEC)" : undefined,
          borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          gap: 10,
          height: 48,
          paddingInline: 8,
        }}
      >
        <div
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-surface, #FFFFFF)",
            borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
            boxShadow: "var(--goat2-border, #E6E6E6) 0px 0px 0px 1px inset",
            display: "flex",
            flexShrink: 0,
            height: 30,
            justifyContent: "center",
            position: "relative",
            width: 30,
          }}
        >
          <Laptop size={16} />
          {dot === null ? null : (
            <div
              style={{
                backgroundColor: dot,
                border: "2px solid var(--goat2-canvas, #FFFFFF)",
                borderRadius: 999,
                bottom: -2,
                boxSizing: "border-box",
                height: 10,
                position: "absolute",
                right: -2,
                width: 10,
              }}
            />
          )}
        </div>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 1, minWidth: 0 }}>
          <div style={{ alignItems: "center", display: "flex", gap: 6, minWidth: 0 }}>
            <span style={{ ...mText(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
              {machine.status.machine.name}
            </span>
            {isHubRow ? <HubBadge /> : null}
          </div>
          <div
            style={{
              ...mText(12, 16, MUTED),
              fontVariantNumeric: "tabular-nums",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "pre",
            }}
          >
            {shown}{relay?.deviceWarningBytes != null && shouldShowDeviceRelayWarning(relay, id) ? ` · ${webT("relay.deviceWarning", { threshold: formatRelayBytes(relay.deviceWarningBytes) })}` : ""}
          </div>
        </div>
      </button>
    );
  };
  const remoteSubtitle = (m: FleetMachine) => {
    if (!props.live) return webT("settings.machines.status.reconnecting");
    if (!machineOnline(m.status)) return machineStateText(m, false, true, webT);
    const counts = formatOnlineCounts(m, webT);
    if (counts !== null) return counts;
    // A remote machine whose route Pen has not named yet has no path; its live sample still counts.
    if (m.sample != null) {
      return webT("settings.machines.runningCount", { count: m.sample.admission.running });
    }
    return webT("settings.machines.status.online");
  };

  const localSubtitle = (m: FleetMachine) => {
    if (!props.live) return webT("settings.machines.status.reconnecting");
    if (!machineOnline(m.status)) return machineStateText(m, true, true, webT);
    const tail =
      m.sample == null
        ? webT("settings.machines.reading")
        : webT("settings.machines.runningCount", { count: m.sample.admission.running });
    return `${webT("settings.machines.thisMac")} · ${tail}`;
  };

  const group = (label: string) => (
    <div style={{ paddingBottom: 4, paddingInline: 8, paddingTop: 12 }}>
      <div style={mText(12, 16, FAINT, 500)}>{label}</div>
    </div>
  );

  return (
    <nav
      aria-label={webT("settings.machines.navAria")}
      data-settings-ld-list=""
      style={{
        borderRight: "1px solid var(--goat2-border, #ECECEC)",
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        flexShrink: 0,
        height: "100%",
        paddingBottom: 10,
        paddingInline: 8,
        paddingTop: 6,
        width: 280,
      }}
    >
      <label
        style={{
          alignItems: "center",
          backgroundColor: "var(--surface-row-hover)",
          borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          gap: 8,
          height: 34,
          paddingInline: 10,
        }}
      >
        <svg width="15" height="15" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
          <circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
          <path d="m20 20-3.5-3.5" fill="none" stroke={FAINT} strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <input
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder={webT("settings.machines.searchPlaceholder")}
          aria-label={webT("settings.machines.searchPlaceholder")}
          style={{ all: "unset", flex: "1 1 0%", minWidth: 0, ...mText(13, 18, INK) }}
        />
      </label>
      <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, overflowY: "auto" }}>
        {current === null ? null : (
          <>
            {group(webT("settings.machines.thisMac"))}
            {row(current, localSubtitle(current))}
          </>
        )}
        {others.length > 0 ? (
          <>
            {group(webT("settings.machines.yourMachines"))}
            {others.map((m) => row(m, remoteSubtitle(m)))}
          </>
        ) : null}
        {props.alerts.length > 0 ? (
          <>
            {group(webT("settings.machines.refused"))}
            {props.alerts.map((alert) => (
              <button
                key={alert.key}
                type="button"
                aria-pressed={props.selected === alert.machine.nodeId}
                onClick={() => props.onSelect(alert.machine.nodeId)}
                style={{
                  all: "unset",
                  cursor: "pointer",
                  alignItems: "center",
                  backgroundColor: props.selected === alert.machine.nodeId ? "var(--goat2-row-selected, #ECECEC)" : undefined,
                  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                  boxSizing: "border-box",
                  display: "flex",
                  flexShrink: 0,
                  gap: 10,
                  height: 48,
                  paddingInline: 8,
                }}
              >
                <div
                  style={{
                    alignItems: "center",
                    backgroundColor: "var(--goat2-surface, #FFFFFF)",
                    borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                    boxShadow: "var(--goat2-border, #E6E6E6) 0px 0px 0px 1px inset",
                    display: "flex",
                    flexShrink: 0,
                    height: 30,
                    justifyContent: "center",
                    position: "relative",
                    width: 30,
                  }}
                >
                  <Laptop size={16} color={MUTED} />
                  <div
                    style={{
                      backgroundColor: SECURITY_RED,
                      border: "2px solid var(--goat2-canvas, #FFFFFF)",
                      borderRadius: 999,
                      bottom: -2,
                      boxSizing: "border-box",
                      height: 10,
                      position: "absolute",
                      right: -2,
                      width: 10,
                    }}
                  />
                </div>
                <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 1, minWidth: 0 }}>
                  <div style={{ ...mText(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                    {alert.label}
                  </div>
                  <div style={{ ...mText(12, 16, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                    {alert.holder === undefined
                      ? webT("settings.machines.refused")
                      : webT("settings.machines.saysItIs", { name: alert.holder.name })}
                  </div>
                </div>
              </button>
            ))}
          </>
        ) : null}
      </div>
      <V1Boundary style={{ marginBottom: 6 }}>
        <ProviderUpdatesAction variant="machines" className="w-full justify-center" />
      </V1Boundary>
      {props.canAddMachine ? (
        <button
          type="button"
          data-machines-add=""
          onClick={props.onAddMachine}
          onPointerEnter={() => void prefetchAddMachineDialog()}
          onFocus={() => void prefetchAddMachineDialog()}
          style={{
            all: "unset",
            alignItems: "center",
            borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
            boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
            boxSizing: "border-box",
            cursor: "pointer",
            display: "flex",
            flexShrink: 0,
            gap: 6,
            height: 34,
            justifyContent: "center",
          }}
        >
          <Plus />
          <span style={mText(13, 18, INK, 500)}>{webT("settings.machines.addMachine")}</span>
        </button>
      ) : null}
    </nav>
  );
}

export interface MachinesSettingsMainProps {
  readonly machineId: string | null;
  readonly onSelect: (machineId: string) => void;
  readonly subpage?: MachinesSubpage | undefined;
  readonly hash?: string | undefined;
  readonly onSubpageChange?: ((subpage: MachinesSubpage) => void) | undefined;
  readonly onSetHome?: SetHomeHandler | undefined;
  readonly onStepDown?: StepDownHandler | undefined;
  readonly onSetVoters?: SetVotersHandler | undefined;
  readonly onOpenFleetControlCenter?: (() => void) | undefined;
  /** Narrow pages drill down (SettingsListDetail): back from a machine or subpage to the full-width list. */
  readonly onShowList?: (() => void) | undefined;
  /** Back was pressed: the list shows while the picked machine stays selected (and focused in the list). */
  readonly listShown?: boolean | undefined;
}

/** Settings › Machines main area: machine list, Home & Relay subpages, and picked-machine detail. */
export function MachinesSettingsMain({
  machineId,
  onSelect,
  subpage,
  hash,
  onSubpageChange,
  onSetHome,
  onStepDown,
  onSetVoters,
  onOpenFleetControlCenter,
  onShowList,
  listShown = false,
}: MachinesSettingsMainProps) {
  const webT = useWebT();
  const feed = useFleetFeed();
  const live = feed.live && feed.unavailable === null;
  const machines = feed.snapshot?.machines ?? [];
  const alerts = identityAlerts(feed.snapshot);
  const actions = useMachineActions();
  // The host's cordon and drain (POST /api/fleet/*), as Fleet uses them; no handlers on a host without that surface.
  const scheduling = useFleetControlSync(feed.snapshot, live);

  const routeKey = `${subpage ?? ""}|${hash ?? ""}`;
  const [prevRouteKey, setPrevRouteKey] = useState(routeKey);
  const [localSubpage, setLocalSubpage] = useState<MachinesSubpage>(() => parseMachinesSubpage(subpage, hash));
  if (prevRouteKey !== routeKey) {
    setPrevRouteKey(routeKey);
    setLocalSubpage(parseMachinesSubpage(subpage, hash));
  }
  const activeSubpage: MachinesSubpage = subpage !== undefined ? subpage : localSubpage;

  const setSubpage = (next: MachinesSubpage) => {
    setLocalSubpage(next);
    onSubpageChange?.(next);
  };

  const handleSelectMachine = (nextId: string) => {
    setSubpage(null);
    onSelect(nextId);
  };
  const addMachine = useAddMachine({ fleet: addMachineFleet(machines, handleSelectMachine) });

  const pickedAlert = machines.some((m) => m.status.machine.nodeId === machineId)
    ? null
    : alerts.find((a) => a.machine.nodeId === machineId) ?? null;
  const picked = machines.find((m) => m.status.machine.nodeId === machineId) ?? machines[0] ?? null;
  const pickedRemoteMachine = pickedAlert === null && picked !== null && picked !== machines[0] && picked.status.enabled !== false && !alerts.some((alert) => alert.machine.nodeId === picked.status.machine.nodeId) ? picked.status.machine : null;
  useMachineInterest(pickedRemoteMachine, "focus", { open: true });

  return (
    <div
      data-settings-page="machines"
      style={{ display: "flex", flex: "1 1 0%", minHeight: 0, minWidth: 0 }}
    >
      {/* With nothing to list, the detail holds the status (reading, not connected, unavailable): it opens first, and Back
          still shows the list with its Add a machine control. */}
      <SettingsListDetail open={!listShown && ((machines.length === 0 && alerts.length === 0) || machineId !== null || activeSubpage !== null || hash === "#machines-labs")}>
      <MachineList
        snapshot={feed.snapshot}
        live={live}
        alerts={alerts}
        selected={activeSubpage === null ? (pickedAlert?.machine.nodeId ?? picked?.status.machine.nodeId ?? null) : null}
        onSelect={handleSelectMachine}
        canAddMachine={addMachine.available}
        onAddMachine={addMachine.open}
      />
      <div data-settings-ld-detail="" data-settings-ld-pad="" style={{ flex: "1 1 0%", minWidth: 0, overflowY: "auto", paddingBottom: 32, paddingInline: 36, paddingTop: 28 }}>
        {onShowList ? <SettingsBackToList list={webT("settings.machines.navAria")} onBack={onShowList} /> : null}
        {onOpenFleetControlCenter ? (
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "flex-end",
              marginInline: "auto",
              marginBottom: 14,
              maxWidth: 1180,
              width: "100%",
            }}
          >
            <button
              type="button"
              data-settings-open-fleet-control-center=""
              onClick={onOpenFleetControlCenter}
              style={{
                backgroundColor: "var(--goat2-surface, #FFFFFF)",
                border: "1px solid var(--goat2-border, #ECECEC)",
                borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                cursor: "pointer",
                padding: "6px 12px",
                ...mText(12, 16, INK, 500),
              }}
            >
              {webT("fleet.openControlCenter")}
            </button>
          </div>
        ) : null}
        {activeSubpage === "home" ? (
          <MachinesHomeSubpage
            snapshot={feed.snapshot}
            live={live}
            onBack={() => setSubpage(null)}
            onSetHome={onSetHome}
            onStepDown={onStepDown}
            onSetVoters={onSetVoters}
          />
        ) : activeSubpage === "relay" ? (
          <MachinesRelaySubpage snapshot={feed.snapshot} onBack={() => setSubpage(null)} />
        ) : pickedAlert !== null ? (
          <AlertDetail alert={pickedAlert} actions={actions} />
        ) : picked === null ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 18, marginInline: "auto", maxWidth: 1180, width: "100%" }}>
            <div role="status" style={mText(13, 18, MUTED)}>
              {feed.unavailable ?? (feed.live ? webT("settings.machines.readingMachine") : webT("settings.machines.notConnected"))}
            </div>
            <OnThisMachineSection />
          </div>
        ) : (
          <Detail
            machine={picked}
            snapshot={feed.snapshot}
            current={picked === machines[0]}
            live={live}
            alerts={alerts}
            actions={actions}
            scheduling={scheduling}
            onOpenSubpage={(next) => setSubpage(next)}
            onSetHome={onSetHome}
            onStepDown={onStepDown}
          />
        )}
      </div>
      </SettingsListDetail>
      {addMachine.dialog}
    </div>
  );
}
