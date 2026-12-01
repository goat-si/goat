// Settings › Machines (lane R-E, Paper M1 "Machines — this Mac", file 01M8J7ND26Y5SZHT62RK4X71JG; owner 2026-11-30): the
// machine list and the picked machine's header and cards from the host's fleet feed (the same one subscription Fleet
// uses). The board's controls that other lanes own (run agents here, let devices connect, phone notifications, pairing,
// add a machine, details) are drawn where M1 draws them, disabled with the Planned pattern (planned/registry.ts), so the
// owning lanes only wire them. Settings configures; the rail operates (Paper "Rule · Settings configures, rail operates").
import { useState, type CSSProperties, type ReactNode } from "react";
import type { FleetAlert, FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { Planned, plannedProps } from "../planned/Planned.tsx";
import { plannedTooltip, type PlannedId } from "../planned/registry.ts";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { forgetKey, IdentityAlertCard, identityAlerts, SECURITY_RED, useMachineActions, type MachineActions } from "../fleet/machineActions.tsx";
import { useMachineInterest } from "../host/HostProvider.tsx";
import { DevicesSection } from "./DevicesSection.tsx";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../i18n/index.ts";

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export const SETTINGS_MACHINES_PATH = "/settings/machines";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";
const NEEDS_YOU = "var(--goat2-accent-blue, #0169CC)";
const t = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box", color, fontFamily: FONT, fontSize: size, lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});
const GIB = 2 ** 30;

function Laptop({ size, color = INK }: { readonly size: number; readonly color?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
      <path d="M4 6.5A1.5 1.5 0 0 1 5.5 5h13A1.5 1.5 0 0 1 20 6.5V16H4z" fill="none" stroke={color} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M2 18.5h20" fill="none" stroke={color} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
const Plus = () => (
  <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
    <path d="M12 5v14M5 12h14" fill="none" stroke={INK} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
  </svg>
);

/** Status line of a machine (board copy): "Online · This Mac · GOAT <version>". Nothing guessed: no "Up to date" without a check. */
function statusLine(machine: FleetMachine, current: boolean, live: boolean, webT: WebTranslate): string {
  const state = !live
    ? webT("settings.machines.status.reconnecting")
    : machine.status.state === "online"
      ? webT("settings.machines.status.online")
      : machine.status.state === "goat_off"
        ? webT("settings.machines.status.switchedOff")
        : machine.status.state === "update_needed"
          ? webT("settings.machines.status.updateAvailable")
          : machine.status.state === "blocked"
            ? webT("settings.machines.status.needsAttention")
            : webT("settings.machines.status.offline");
  return [state, current ? webT("settings.machines.thisMac") : null, machine.status.version ? `GOAT ${machine.status.version}` : null].filter(Boolean).join(" · ");
}
/** Outside the Fleet panel: blue-only (owner 2026-11-30); a grey dot when away, none when fine. */
function dotOf(machine: FleetMachine, live: boolean): string | null {
  if (!live) return "var(--goat2-disabled-icon, #BDBDBD)";
  if (machine.status.state === "online") return null;
  if (machine.status.state === "update_needed" || machine.status.state === "blocked") return NEEDS_YOU;
  return "var(--goat2-disabled-icon, #BDBDBD)";
}

function Card({ label, value, unit }: { readonly label: string; readonly value: string; readonly unit?: string | undefined }) {
  return (
    <div style={{ backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", borderRadius: 12, boxShadow: "var(--goat2-border, #EFEFEF) 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4, paddingBlock: 12, paddingInline: 14 }}>
      <div style={t(12, 16, MUTED)}>{label}</div>
      <div style={{ alignItems: "baseline", display: "flex", gap: 6 }}>
        <div style={t(20, 24, INK, 600)}>{value}</div>
        {unit === undefined ? null : <div style={t(12, 16, FAINT)}>{unit}</div>}
      </div>
    </div>
  );
}

/** A board toggle that another lane wires: shows today's real behaviour, disabled, with the Planned tooltip. */
function PlannedToggle({ id, on }: { readonly id: PlannedId; readonly on: boolean }) {
  return (
    <div role="switch" aria-checked={on} {...plannedProps(id)}
      style={{ backgroundColor: on ? INK : "var(--goat2-toggle-off, #D9D9D9)", borderRadius: 999, boxSizing: "border-box", display: "flex", flexShrink: 0, height: 20, justifyContent: on ? "end" : "start", padding: 2, width: 32, opacity: 0.5, cursor: "default" }}>
      <div style={{ backgroundColor: "var(--goat2-primary-ink, #FFFFFF)", borderRadius: 999, flexShrink: 0, height: 16, width: 16 }} />
    </div>
  );
}

function Row({ title, line, control, extra, last, planned }: { readonly title: string; readonly line: string; readonly control: ReactNode; readonly extra?: ReactNode; readonly last?: boolean; readonly planned?: PlannedId }) {
  return (
    <div style={{ alignItems: extra ? "start" : "center", borderBottom: last ? undefined : "1px solid var(--goat2-line, #F0F0F0)", boxSizing: "border-box", display: "flex", gap: 12, paddingBlock: 12, paddingInline: 14 }}>
      <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 8, minWidth: 0 }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
            <div style={t(13, 18, INK, 500)}>{title}</div>
            {planned === undefined ? null : <Planned id={planned} />}
          </div>
          <div style={t(12, 16, MUTED)}>{line}</div>
        </div>
        {extra}
      </div>
      {control}
    </div>
  );
}

const Chip = ({ children, faint }: { readonly children: string; readonly faint?: boolean }) => (
  <div style={{ alignItems: "center", backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 6, display: "flex", flexShrink: 0, height: 22, paddingInline: 8, ...t(12, 16, faint ? FAINT : MUTED), whiteSpace: "pre" }}>{children}</div>
);

function PlannedButton({ id, children, framed = true }: { readonly id: PlannedId; readonly children: ReactNode; readonly framed?: boolean }) {
  return (
    <button type="button" disabled {...plannedProps(id)}
      style={{ all: "unset", alignItems: "center", borderRadius: 8, boxShadow: framed ? "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset" : undefined, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 6, height: framed ? 30 : 28, paddingInline: framed ? 12 : 8, opacity: 0.5, cursor: "default" }}>
      {children}
    </button>
  );
}

/** The identity alerts naming this machine as the holder of the device id a refused node claimed. */
const heldAlerts = (alerts: readonly FleetAlert[], id: string) => alerts.filter((alert) => alert.holder?.nodeId === id);

/** "Forget device" on another machine's page (R-D forget_machine): drops its pairing; it pairs again on its next hello. */
function ForgetDevice({ machine, actions }: { readonly machine: FleetMachine; readonly actions: MachineActions }) {
  const webT = useWebT();
  const ref = machine.status.machine;
  const key = forgetKey(ref.nodeId);
  const busy = actions.pending.has(key);
  const error = actions.errors.get(key);
  return (
    <Row title={webT("settings.machines.forgetDevice")} last
      line={error ?? webT("settings.machines.forgetDeviceLine")}
      control={<button type="button" disabled={busy} onClick={() => actions.forget(ref)}
        style={{ all: "unset", alignItems: "center", borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", boxSizing: "border-box", cursor: "pointer", display: "flex", flexShrink: 0, height: 30, paddingInline: 12, opacity: busy ? 0.5 : 1, ...t(13, 16, SECURITY_RED, 500) }}>
        {webT("settings.machines.forgetDeviceAction")}
      </button>} />
  );
}

function Detail({ machine, current, live, alerts, actions }: { readonly machine: FleetMachine; readonly current: boolean; readonly live: boolean; readonly alerts: readonly FleetAlert[]; readonly actions: MachineActions }) {
  const webT = useWebT();
  const sample = machine.sample ?? null;
  const held = heldAlerts(alerts, machine.status.machine.nodeId);
  const dot = held.length > 0 ? SECURITY_RED : dotOf(machine, live);
  const loadPercent = sample?.loadPerCore == null ? null : Math.round(sample.loadPerCore * 100);
  const freeGiB = sample === null ? null : Math.round((sample.memoryTotalBytes - sample.memoryUsedBytes) / GIB);
  const totalGiB = sample === null ? null : Math.round(sample.memoryTotalBytes / GIB);
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 22, maxWidth: 760 }}>
      <div style={{ alignItems: "center", display: "flex", gap: 14 }}>
        <div style={{ alignItems: "center", backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 12, display: "flex", flexShrink: 0, height: 44, justifyContent: "center", width: 44 }}><Laptop size={22} /></div>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <h1 style={{ margin: 0, ...t(20, 26, INK, 600) }}>{machine.status.machine.name}</h1>
          <div style={{ alignItems: "center", display: "flex", gap: 6 }}>
            {dot === null ? null : <div style={{ backgroundColor: dot, borderRadius: 999, flexShrink: 0, height: 7, width: 7 }} />}
            <div role="status" style={t(13, 18, MUTED)}>{statusLine(machine, current, live, webT)}</div>
          </div>
        </div>
      </div>
      <div style={{ display: "flex", gap: 10 }}>
        <Card label={webT("settings.machines.card.running")} value={sample === null ? "—" : String(sample.admission.running)} />
        {/* Unknown until the host sends need-you counts (lane C's FleetMachine.work, R-C3): a dash, not a measured 0. */}
        <Card label={webT("settings.machines.card.waitingOnYou")} value={(() => { const work = (machine as { work?: { attention: number } }).work; return work === undefined ? "—" : String(work.attention); })()} />
        <Card label={webT("settings.machines.card.load")} value={loadPercent === null ? "—" : `${loadPercent}%`} unit={loadPercent === null ? undefined : webT("settings.machines.card.perCore")} />
        <Card label={webT("settings.machines.card.memoryFree")} value={freeGiB === null ? "—" : `${freeGiB} GB`} unit={totalGiB === null ? undefined : webT("settings.machines.card.ofTotalGb", { total: totalGiB })} />
      </div>
      {held.length === 0 ? null : (
        <section aria-label={webT("settings.machines.securityAlerts")} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {held.map((alert) => <IdentityAlertCard key={alert.key} alert={alert} actions={actions} />)}
        </section>
      )}
      {current ? (
        <section aria-label={webT("settings.machines.onThisMac")} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ alignItems: "center", display: "flex", height: 24 }}><div style={t(13, 18, INK, 600)}>{webT("settings.machines.onThisMac")}</div></div>
          <div style={{ borderRadius: 12, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", overflow: "clip" }}>
            <Row title={webT("settings.machines.runAgentsTitle")} line={webT("settings.machines.runAgentsLine")}
              planned="machines-run-agents" control={<PlannedToggle id="machines-run-agents" on />} />
            <Row title={webT("settings.machines.letConnectTitle")} line={webT("settings.machines.letConnectLine")}
              planned="machines-connect" control={<PlannedToggle id="machines-connect" on={false} />}
              extra={<div style={{ alignItems: "center", display: "flex", gap: 6, opacity: 0.5 }} title={plannedTooltip("machines-connect")}>
                <div style={t(12, 16, FAINT)}>{webT("settings.machines.reachableFrom")}</div><Chip>{webT("settings.machines.sameNetwork")}</Chip><Chip>{webT("settings.machines.yourTailnet")}</Chip><Chip faint>{webT("settings.machines.anywhereSoon")}</Chip>
              </div>} />
            <Row title={webT("settings.machines.phoneNotificationsTitle")} line={webT("settings.machines.phoneNotificationsLine")} last
              planned="machines-phone-notifications" control={<PlannedToggle id="machines-phone-notifications" on={false} />} />
          </div>
        </section>
      ) : null}
      {current ? (
        // Live once the host serves phones (host_status.phones); until then the board's section, Planned.
        <DevicesSection planned={<section aria-label={webT("settings.devices.title")} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ alignItems: "center", display: "flex", height: 24, justifyContent: "space-between" }}>
            <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
              <div style={t(13, 18, INK, 600)}>{webT("settings.devices.title")}</div>
              <Planned id="machines-pairing" />
            </div>
            <div style={{ display: "flex", gap: 6 }}>
              <PlannedButton id="machines-pairing" framed={false}><span style={t(13, 16, MUTED)}>{webT("settings.devices.revokeAllOthers")}</span></PlannedButton>
              <PlannedButton id="machines-pairing"><Plus /><span style={t(13, 16, INK, 500)}>{webT("settings.devices.pairDevice")}</span></PlannedButton>
            </div>
          </div>
          <div style={{ borderRadius: 12, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", paddingBlock: 12, paddingInline: 14 }}>
            <div style={t(12, 16, FAINT)}>{webT("settings.devices.plannedLine")}</div>
          </div>
        </section>} />
      ) : null}
      <button type="button" disabled {...plannedProps("machines-details")}
        style={{ all: "unset", alignItems: "center", borderRadius: 12, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", gap: 10, paddingBlock: 12, paddingInline: 14, opacity: 0.5, cursor: "default" }}>
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}><path d="m9 6 6 6-6 6" fill="none" stroke={MUTED} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" /></svg>
        <span style={t(13, 18, INK, 600)}>{webT("settings.machines.details")}</span>
        <Planned id="machines-details" />
        <span style={{ ...t(12, 16, FAINT), flex: "1 1 0%" }}>{webT("settings.machines.detailsSummary")}</span>
      </button>
      {current ? null : (
        <section aria-label={webT("settings.machines.pairing")} style={{ borderRadius: 12, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", overflow: "clip" }}>
          <ForgetDevice machine={machine} actions={actions} />
        </section>
      )}
    </div>
  );
}

/** A refused node's page: the host's fixed text and the one next step (trust with a holder, else forget the replaced device). */
function AlertDetail({ alert, actions }: { readonly alert: FleetAlert; readonly actions: MachineActions }) {
  const webT = useWebT();
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 22, maxWidth: 760 }}>
      <div style={{ alignItems: "center", display: "flex", gap: 14 }}>
        <div style={{ alignItems: "center", backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 12, display: "flex", flexShrink: 0, height: 44, justifyContent: "center", width: 44 }}><Laptop size={22} color={MUTED} /></div>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <h1 style={{ margin: 0, ...t(20, 26, INK, 600) }}>{alert.machine.name}</h1>
          <div role="status" style={t(13, 18, MUTED)}>{webT("settings.machines.notPairedNode", { nodeId: alert.machine.nodeId })}</div>
        </div>
      </div>
      <IdentityAlertCard alert={alert} actions={actions} />
    </div>
  );
}

function MachineList(props: { readonly snapshot: FleetSnapshot | null; readonly live: boolean; readonly selected: string | null; readonly onSelect: (id: string) => void; readonly alerts: readonly FleetAlert[] }) {
  const webT = useWebT();
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const all = props.snapshot?.machines ?? [];
  const matches = (m: FleetMachine) => q === "" || m.status.machine.name.toLowerCase().includes(q);
  // Stage A: the host's own machine first (goat2-fleet this_device).
  const current = all[0] !== undefined && matches(all[0]) ? all[0] : null;
  const others = all.slice(1).filter(matches);
  const row = (machine: FleetMachine, line: string) => {
    const id = machine.status.machine.nodeId;
    const held = heldAlerts(props.alerts, id).length > 0;
    const dot = held ? SECURITY_RED : dotOf(machine, props.live);
    const shown = held ? webT("settings.machines.claimedByUnknown", { line }) : line;
    return (
      <button key={id} type="button" aria-pressed={props.selected === id} onClick={() => props.onSelect(id)}
        style={{ all: "unset", cursor: "pointer", alignItems: "center", backgroundColor: props.selected === id ? "var(--goat2-row-selected, #ECECEC)" : undefined, borderRadius: 8, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 10, height: 48, paddingInline: 8 }}>
        <div style={{ alignItems: "center", backgroundColor: "var(--goat2-surface, #FFFFFF)", borderRadius: 8, boxShadow: "var(--goat2-border, #E6E6E6) 0px 0px 0px 1px inset", display: "flex", flexShrink: 0, height: 30, justifyContent: "center", position: "relative", width: 30 }}>
          <Laptop size={16} />
          {dot === null ? null : <div style={{ backgroundColor: dot, border: "2px solid var(--goat2-canvas, #FFFFFF)", borderRadius: 999, bottom: -2, boxSizing: "border-box", height: 10, position: "absolute", right: -2, width: 10 }} />}
        </div>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 1, minWidth: 0 }}>
          <div style={{ ...t(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{machine.status.machine.name}</div>
          <div style={{ ...t(12, 16, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "pre" }}>{shown}</div>
        </div>
      </button>
    );
  };
  // No sample yet: say so, never a measured 0.
  const running = (m: FleetMachine) => (
    !props.live
      ? webT("settings.machines.status.reconnecting")
      : m.status.state !== "online"
        ? (statusLine(m, false, true, webT).split(" · ")[0] ?? webT("settings.machines.status.offline"))
        : m.sample == null
          ? webT("settings.machines.reading")
          : webT("settings.machines.runningCount", { count: m.sample.admission.running })
  );
  const group = (label: string) => <div style={{ paddingBottom: 4, paddingInline: 8, paddingTop: 12 }}><div style={t(12, 16, FAINT, 500)}>{label}</div></div>;
  return (
    <nav aria-label={webT("settings.machines.navAria")} style={{ backgroundColor: "var(--goat2-canvas, #FFFFFF)", borderRight: "1px solid var(--goat2-border, #ECECEC)", boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, height: "100%", paddingBottom: 10, paddingInline: 8, paddingTop: 6, width: 280 }}>
      <label style={{ alignItems: "center", backgroundColor: "var(--goat2-input-bg, #EDEDED)", borderRadius: 8, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 8, height: 34, paddingInline: 10 }}>
        <svg width="15" height="15" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
          <circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          <path d="m20 20-3.5-3.5" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <input value={query} onChange={(event) => setQuery(event.target.value)} placeholder={webT("settings.machines.searchPlaceholder")} aria-label={webT("settings.machines.searchPlaceholder")}
          style={{ all: "unset", flex: "1 1 0%", minWidth: 0, ...t(13, 18, INK) }} />
      </label>
      <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, overflowY: "auto" }}>
        {current === null ? null : <>{group(webT("settings.machines.thisMac"))}{row(current, `${webT("settings.machines.thisMac")} · ${running(current)}`)}</>}
        {others.length > 0 ? <>{group(webT("settings.machines.yourMachines"))}{others.map((m) => row(m, running(m)))}</> : null}
        {props.alerts.length > 0 ? <>{group(webT("settings.machines.refused"))}{props.alerts.map((alert) => (
          <button key={alert.key} type="button" aria-pressed={props.selected === alert.machine.nodeId} onClick={() => props.onSelect(alert.machine.nodeId)}
            style={{ all: "unset", cursor: "pointer", alignItems: "center", backgroundColor: props.selected === alert.machine.nodeId ? "var(--goat2-row-selected, #ECECEC)" : undefined, borderRadius: 8, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 10, height: 48, paddingInline: 8 }}>
            <div style={{ alignItems: "center", backgroundColor: "var(--goat2-surface, #FFFFFF)", borderRadius: 8, boxShadow: "var(--goat2-border, #E6E6E6) 0px 0px 0px 1px inset", display: "flex", flexShrink: 0, height: 30, justifyContent: "center", position: "relative", width: 30 }}>
              <Laptop size={16} color={MUTED} />
              <div style={{ backgroundColor: SECURITY_RED, border: "2px solid var(--goat2-canvas, #FFFFFF)", borderRadius: 999, bottom: -2, boxSizing: "border-box", height: 10, position: "absolute", right: -2, width: 10 }} />
            </div>
            <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 1, minWidth: 0 }}>
              <div style={{ ...t(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{alert.label}</div>
              <div style={{ ...t(12, 16, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{alert.holder === undefined ? webT("settings.machines.refused") : webT("settings.machines.saysItIs", { name: alert.holder.name })}</div>
            </div>
          </button>
        ))}</> : null}
      </div>
      <button type="button" disabled {...plannedProps("machines-add")}
        style={{ all: "unset", alignItems: "center", borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 6, height: 34, justifyContent: "center", opacity: 0.5, cursor: "default" }}>
        <Plus /><span style={t(13, 18, INK, 500)}>{webT("settings.machines.addMachine")}</span>
        <Planned id="machines-add" style={{ marginLeft: 4 }} />
      </button>
    </nav>
  );
}

/** Settings › Machines main area: the list column and the picked machine (search `machine` = node id; else this Mac). */
export function MachinesSettingsMain({ machineId, onSelect }: { readonly machineId: string | null; readonly onSelect: (machineId: string) => void }) {
  const webT = useWebT();
  const feed = useFleetFeed();
  const live = feed.live && feed.unavailable === null;
  const machines = feed.snapshot?.machines ?? [];
  const alerts = identityAlerts(feed.snapshot);
  const actions = useMachineActions();
  // A refused node is picked by its Pen node id (Fleet's alert opens it); a machine by its device id; else this Mac.
  const pickedAlert = machines.some((m) => m.status.machine.nodeId === machineId) ? null : alerts.find((a) => a.machine.nodeId === machineId) ?? null;
  const picked = machines.find((m) => m.status.machine.nodeId === machineId) ?? machines[0] ?? null;
  const pickedRemoteMachine = pickedAlert === null && picked !== null && picked !== machines[0] ? picked.status.machine : null;
  useMachineInterest(pickedRemoteMachine, "focus", { open: true });
  return (
    <div data-settings-page="machines" style={{ backgroundColor: "var(--goat2-canvas, #FFFFFF)", display: "flex", flex: "1 1 0%", minHeight: 0, minWidth: 0 }}>
      <MachineList snapshot={feed.snapshot} live={live} alerts={alerts} selected={pickedAlert?.machine.nodeId ?? picked?.status.machine.nodeId ?? null} onSelect={onSelect} />
      <div style={{ flex: "1 1 0%", minWidth: 0, overflowY: "auto", paddingBottom: 24, paddingInline: 40, paddingTop: 28 }}>
        {pickedAlert !== null ? <AlertDetail alert={pickedAlert} actions={actions} />
          : picked === null
          ? <div role="status" style={t(13, 18, MUTED)}>{feed.unavailable ?? (feed.live ? webT("settings.machines.readingMachine") : webT("settings.machines.notConnected"))}</div>
          : <Detail machine={picked} current={picked === machines[0]} live={live} alerts={alerts} actions={actions} />}
      </div>
    </div>
  );
}
