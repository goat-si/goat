// Settings › Machines: fleet machine list, Home & Relay summary rows with breadcrumb detail subpages,
// live machine controls, paired devices, diagnostics disclosure, and Add-a-machine drawer.
import { useState } from "react";
import type { FleetAlert, FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import {
  forgetKey,
  IdentityAlertCard,
  identityAlerts,
  SECURITY_RED,
  useMachineActions,
  type MachineActions,
} from "../fleet/machineActions.tsx";
import { useClient, useMachineInterest } from "../host/HostProvider.tsx";
import { DevicesSection } from "./DevicesSection.tsx";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../i18n/index.ts";
import {
  AddMachineDrawer,
  FAINT,
  INK,
  Laptop,
  MachineDetailsDisclosure,
  MetricCard,
  MUTED,
  NEEDS_YOU,
  OnThisMachineSection,
  Plus,
  Row,
  mText,
} from "./machines/MachineControls.tsx";
import {
  FleetTopologySummaryCard,
  MachinesHomeSubpage,
  MachinesRelaySubpage,
} from "./machines/MachinesSubpages.tsx";
import {
  onlinePeerWorkCounts,
  parseMachinesSubpage,
  type MachinesSubpage,
  type RelayUsageOverride,
} from "./machines/machinePrefs.ts";

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export const SETTINGS_MACHINES_PATH = "/settings/machines";
export type { MachinesSubpage, RelayUsageOverride };

const GIB = 2 ** 30;

function machineStateText(machine: FleetMachine, current: boolean, live: boolean, webT: WebTranslate): string {
  if (!live) return webT("settings.machines.status.reconnecting");
  if (machine.status.state === "online") {
    if (!current) {
      const counts = onlinePeerWorkCounts(machine);
      if (counts !== null) {
        return webT("settings.machines.status.onlineCounts", {
          threads: counts.threads,
          agents: counts.agents,
        });
      }
    }
    return webT("settings.machines.status.online");
  }
  if (machine.status.state === "goat_off" || machine.status.state === "offline") {
    return webT("settings.machines.status.switchedOff");
  }
  if (machine.status.state === "update_needed") return webT("settings.machines.status.updateAvailable");
  if (machine.status.state === "blocked") return webT("settings.machines.status.needsAttention");
  return webT("settings.machines.status.switchedOff");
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
  if (machine.status.state === "online") return null;
  if (machine.status.state === "update_needed" || machine.status.state === "blocked") return NEEDS_YOU;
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
      line={error ?? webT("settings.machines.forgetDeviceLine")}
      control={
        <button
          type="button"
          disabled={busy}
          onClick={() => actions.forget(ref)}
          style={{
            all: "unset",
            alignItems: "center",
            borderRadius: 8,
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

function PeerConnectButton({ machine }: { readonly machine: FleetMachine }) {
  const webT = useWebT();
  const client = useClient();
  const [state, setState] = useState<"idle" | "connecting" | "connected" | "error">("idle");
  const [errorText, setErrorText] = useState<string | null>(null);

  const handleConnect = () => {
    if (state === "connecting") return;
    setState("connecting");
    setErrorText(null);
    const ref = machine.status.machine;
    void Promise.all([
      client.openMachine(ref),
      client.setMachineInterest(ref, "focus"),
    ])
      .then(([openRes, interestRes]) => {
        if (openRes.ok && interestRes.ok) {
          setState("connected");
          return;
        }
        setState("error");
        setErrorText(openRes.error?.message ?? interestRes.error?.message ?? webT("app.hostRefused"));
      })
      .catch(() => {
        setState("error");
        setErrorText(webT("app.hostRefused"));
      });
  };

  return (
    <div style={{ alignItems: "flex-end", display: "flex", flexDirection: "column", gap: 4, flexShrink: 0 }}>
      <button
        type="button"
        data-peer-connect={machine.status.machine.nodeId}
        disabled={state === "connecting"}
        onClick={handleConnect}
        style={{
          all: "unset",
          alignItems: "center",
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          borderRadius: 8,
          boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
          boxSizing: "border-box",
          cursor: state === "connecting" ? "default" : "pointer",
          display: "flex",
          height: 30,
          opacity: state === "connecting" ? 0.6 : 1,
          paddingInline: 12,
          ...mText(12, 16, INK, 500),
        }}
      >
        {state === "connecting"
          ? webT("settings.machines.peerConnecting")
          : state === "connected"
            ? webT("settings.machines.peerConnected")
            : webT("settings.machines.peerConnect")}
      </button>
      {errorText ? (
        <span role="alert" style={mText(11, 14, SECURITY_RED)}>
          {errorText}
        </span>
      ) : null}
    </div>
  );
}

function Detail({
  machine,
  machines,
  current,
  live,
  alerts,
  actions,
  relayUsage,
  addDrawerOpen,
  onCloseAddDrawer,
  onOpenSubpage,
}: {
  readonly machine: FleetMachine;
  readonly machines: readonly FleetMachine[];
  readonly current: boolean;
  readonly live: boolean;
  readonly alerts: readonly FleetAlert[];
  readonly actions: MachineActions;
  readonly relayUsage?: RelayUsageOverride;
  readonly addDrawerOpen: boolean;
  readonly onCloseAddDrawer: () => void;
  readonly onOpenSubpage: (subpage: Exclude<MachinesSubpage, null>) => void;
}) {
  const webT = useWebT();
  const sample = machine.sample ?? null;
  const held = heldAlerts(alerts, machine.status.machine.nodeId);
  const dot = held.length > 0 ? SECURITY_RED : dotOf(machine, live);
  const loadPercent = sample?.loadPerCore == null ? null : Math.round(sample.loadPerCore * 100);
  const freeGiB = sample === null ? null : Math.round((sample.memoryTotalBytes - sample.memoryUsedBytes) / GIB);
  const totalGiB = sample === null ? null : Math.round(sample.memoryTotalBytes / GIB);
  const waitingOnYou = machine.work === undefined ? "—" : String(machine.work.attention);
  const showPeerConnect = !current && machine.status.state === "online";

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 22, marginInline: "auto", maxWidth: 1180, width: "100%" }}>
      {addDrawerOpen ? <AddMachineDrawer onClose={onCloseAddDrawer} /> : null}

      <FleetTopologySummaryCard
        machines={machines}
        alerts={alerts}
        live={live}
        {...(relayUsage ? { relayUsage } : {})}
        onOpenSubpage={onOpenSubpage}
      />

      <div style={{ alignItems: "center", display: "flex", gap: 14 }}>
        <div
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            borderRadius: 12,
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
          <h1 style={{ margin: 0, ...mText(20, 26, INK, 600) }}>{machine.status.machine.name}</h1>
          <div style={{ alignItems: "center", display: "flex", gap: 6 }}>
            {dot === null ? null : (
              <div style={{ backgroundColor: dot, borderRadius: 999, flexShrink: 0, height: 7, width: 7 }} />
            )}
            <div role="status" style={{ ...mText(13, 18, MUTED), fontVariantNumeric: "tabular-nums" }}>
              {statusLine(machine, current, live, webT)}
            </div>
          </div>
        </div>
        {showPeerConnect ? <PeerConnectButton key={machine.status.machine.nodeId} machine={machine} /> : null}
      </div>

      <div style={{ display: "flex", flexWrap: "wrap", gap: 10 }}>
        <MetricCard
          label={webT("settings.machines.card.running")}
          value={sample === null ? "—" : String(sample.admission.running)}
        />
        <MetricCard label={webT("settings.machines.card.waitingOnYou")} value={waitingOnYou} />
        <MetricCard
          label={webT("settings.machines.card.load")}
          value={loadPercent === null ? "—" : `${loadPercent}%`}
          unit={loadPercent === null ? undefined : webT("settings.machines.card.perCore")}
        />
        <MetricCard
          label={webT("settings.machines.card.memoryFree")}
          value={freeGiB === null ? "—" : `${freeGiB} GB`}
          unit={totalGiB === null ? undefined : webT("settings.machines.card.ofTotalGb", { total: totalGiB })}
        />
      </div>

      {held.length === 0 ? null : (
        <section aria-label={webT("settings.machines.securityAlerts")} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {held.map((alert) => (
            <IdentityAlertCard key={alert.key} alert={alert} actions={actions} />
          ))}
        </section>
      )}

      {current ? <OnThisMachineSection machine={machine} /> : null}
      {current ? <DevicesSection /> : null}

      <MachineDetailsDisclosure machine={machine} current={current} />

      {current ? null : (
        <section
          aria-label={webT("settings.machines.pairing")}
          style={{
            borderRadius: 12,
            boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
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
            borderRadius: 12,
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
  readonly onOpenAdd: () => void;
  readonly addOpen: boolean;
  readonly alerts: readonly FleetAlert[];
}) {
  const webT = useWebT();
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const all = props.snapshot?.machines ?? [];
  const matches = (m: FleetMachine) => q === "" || m.status.machine.name.toLowerCase().includes(q);
  const current = all[0] !== undefined && matches(all[0]) ? all[0] : null;
  const others = all.slice(1).filter(matches);

  const row = (machine: FleetMachine, line: string) => {
    const id = machine.status.machine.nodeId;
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
          borderRadius: 8,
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
            borderRadius: 8,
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
          <div style={{ ...mText(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
            {machine.status.machine.name}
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
            {shown}
          </div>
        </div>
      </button>
    );
  };

  const remoteSubtitle = (m: FleetMachine) => {
    if (!props.live) return webT("settings.machines.status.reconnecting");
    if (m.status.state !== "online") return machineStateText(m, false, true, webT);
    const counts = onlinePeerWorkCounts(m);
    if (counts !== null) {
      return webT("settings.machines.status.onlineCounts", {
        threads: counts.threads,
        agents: counts.agents,
      });
    }
    return webT("settings.machines.status.online");
  };

  const localSubtitle = (m: FleetMachine) => {
    if (!props.live) return webT("settings.machines.status.reconnecting");
    if (m.status.state !== "online") return machineStateText(m, true, true, webT);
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
      style={{
        backgroundColor: "var(--goat2-canvas, #FFFFFF)",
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
        <svg width="15" height="15" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
          <circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          <path d="m20 20-3.5-3.5" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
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
                  borderRadius: 8,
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
                    borderRadius: 8,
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
      <button
        type="button"
        data-machines-add-button=""
        aria-expanded={props.addOpen}
        onClick={props.onOpenAdd}
        style={{
          all: "unset",
          alignItems: "center",
          backgroundColor: props.addOpen ? "var(--goat2-row-selected, #ECECEC)" : "var(--goat2-surface, #FFFFFF)",
          borderRadius: 8,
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
    </nav>
  );
}

export interface MachinesSettingsMainProps {
  readonly machineId: string | null;
  readonly onSelect: (machineId: string) => void;
  readonly subpage?: MachinesSubpage | undefined;
  readonly hash?: string | undefined;
  readonly onSubpageChange?: ((subpage: MachinesSubpage) => void) | undefined;
  readonly relayUsage?: RelayUsageOverride | undefined;
}

/** Settings › Machines main area: machine list, Home & Relay subpages, and live picked-machine detail. */
export function MachinesSettingsMain({
  machineId,
  onSelect,
  subpage,
  hash,
  onSubpageChange,
  relayUsage,
}: MachinesSettingsMainProps) {
  const webT = useWebT();
  const feed = useFleetFeed();
  const live = feed.live && feed.unavailable === null;
  const machines = feed.snapshot?.machines ?? [];
  const alerts = identityAlerts(feed.snapshot);
  const actions = useMachineActions();

  const routeKey = `${subpage ?? ""}|${hash ?? ""}`;
  const [prevRouteKey, setPrevRouteKey] = useState(routeKey);
  const [localSubpage, setLocalSubpage] = useState<MachinesSubpage>(() => parseMachinesSubpage(subpage, hash));
  if (prevRouteKey !== routeKey) {
    setPrevRouteKey(routeKey);
    setLocalSubpage(parseMachinesSubpage(subpage, hash));
  }
  const activeSubpage: MachinesSubpage = subpage !== undefined ? subpage : localSubpage;

  const [addDrawerOpen, setAddDrawerOpen] = useState(false);

  const setSubpage = (next: MachinesSubpage) => {
    setLocalSubpage(next);
    onSubpageChange?.(next);
  };

  const handleSelectMachine = (nextId: string) => {
    setSubpage(null);
    onSelect(nextId);
  };

  const pickedAlert = machines.some((m) => m.status.machine.nodeId === machineId)
    ? null
    : alerts.find((a) => a.machine.nodeId === machineId) ?? null;
  const picked = machines.find((m) => m.status.machine.nodeId === machineId) ?? machines[0] ?? null;
  const pickedRemoteMachine = pickedAlert === null && picked !== null && picked !== machines[0] ? picked.status.machine : null;
  useMachineInterest(pickedRemoteMachine, "focus", { open: true });

  return (
    <div
      data-settings-page="machines"
      style={{ backgroundColor: "var(--goat2-canvas, #FFFFFF)", display: "flex", flex: "1 1 0%", minHeight: 0, minWidth: 0 }}
    >
      <MachineList
        snapshot={feed.snapshot}
        live={live}
        alerts={alerts}
        selected={activeSubpage === null ? (pickedAlert?.machine.nodeId ?? picked?.status.machine.nodeId ?? null) : null}
        onSelect={handleSelectMachine}
        addOpen={addDrawerOpen}
        onOpenAdd={() => {
          setSubpage(null);
          setAddDrawerOpen((open) => !open);
        }}
      />
      <div style={{ flex: "1 1 0%", minWidth: 0, overflowY: "auto", paddingBottom: 32, paddingInline: 36, paddingTop: 28 }}>
        {activeSubpage === "home" ? (
          <MachinesHomeSubpage machines={machines} alerts={alerts} live={live} onBack={() => setSubpage(null)} />
        ) : activeSubpage === "relay" ? (
          <MachinesRelaySubpage
            machines={machines}
            {...(relayUsage ? { relayUsage } : {})}
            onBack={() => setSubpage(null)}
          />
        ) : pickedAlert !== null ? (
          <AlertDetail alert={pickedAlert} actions={actions} />
        ) : picked === null ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 18, marginInline: "auto", maxWidth: 1180, width: "100%" }}>
            {addDrawerOpen ? <AddMachineDrawer onClose={() => setAddDrawerOpen(false)} /> : null}
            <div role="status" style={mText(13, 18, MUTED)}>
              {feed.unavailable ?? (feed.live ? webT("settings.machines.readingMachine") : webT("settings.machines.notConnected"))}
            </div>
          </div>
        ) : (
          <Detail
            machine={picked}
            machines={machines}
            current={picked === machines[0]}
            live={live}
            alerts={alerts}
            actions={actions}
            {...(relayUsage ? { relayUsage } : {})}
            addDrawerOpen={addDrawerOpen}
            onCloseAddDrawer={() => setAddDrawerOpen(false)}
            onOpenSubpage={(next) => setSubpage(next)}
          />
        )}
      </div>
    </div>
  );
}
