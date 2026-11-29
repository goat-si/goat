// Settings › Machines (lane R-E, Paper M1 "Machines — this Mac", file 01M8J7ND26Y5SZHT62RK4X71JG; owner 2026-11-30): the
// machine list and the picked machine's header and cards from the host's fleet feed (the same one subscription Fleet
// uses). The board's controls that other lanes own (run agents here, let devices connect, phone notifications, pairing,
// add a machine, details) are drawn where M1 draws them, disabled with the Planned pattern (planned/registry.ts), so the
// owning lanes only wire them. Settings configures; the rail operates (Paper "Rule · Settings configures, rail operates").
import { useState, type CSSProperties, type ReactNode } from "react";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { Planned, plannedProps } from "../planned/Planned.tsx";
import { plannedTooltip, type PlannedId } from "../planned/registry.ts";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";

export const SETTINGS_MACHINES_PATH = "/settings/machines";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "#0D0D0D";
const MUTED = "#5D5D5D";
const FAINT = "#8F8F8F";
const NEEDS_YOU = "#0169CC";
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
function statusLine(machine: FleetMachine, current: boolean, live: boolean): string {
  const state = !live ? "Reconnecting…" : machine.status.state === "online" ? "Online" : machine.status.state === "goat_off" ? "Switched off"
    : machine.status.state === "update_needed" ? "Update available" : machine.status.state === "blocked" ? "Needs attention" : "Offline";
  return [state, current ? "This Mac" : null, machine.status.version ? `GOAT ${machine.status.version}` : null].filter(Boolean).join(" · ");
}
/** Outside the Fleet panel: blue-only (owner 2026-11-30); a grey dot when away, none when fine. */
function dotOf(machine: FleetMachine, live: boolean): string | null {
  if (!live) return "#BDBDBD";
  if (machine.status.state === "online") return null;
  if (machine.status.state === "update_needed" || machine.status.state === "blocked") return NEEDS_YOU;
  return "#BDBDBD";
}

function Card({ label, value, unit }: { readonly label: string; readonly value: string; readonly unit?: string | undefined }) {
  return (
    <div style={{ backgroundColor: "#FAFAFA", borderRadius: 12, boxShadow: "#EFEFEF 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4, paddingBlock: 12, paddingInline: 14 }}>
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
      style={{ backgroundColor: on ? INK : "#D9D9D9", borderRadius: 999, boxSizing: "border-box", display: "flex", flexShrink: 0, height: 20, justifyContent: on ? "end" : "start", padding: 2, width: 32, opacity: 0.5, cursor: "default" }}>
      <div style={{ backgroundColor: "#FFFFFF", borderRadius: 999, flexShrink: 0, height: 16, width: 16 }} />
    </div>
  );
}

function Row({ title, line, control, extra, last, planned }: { readonly title: string; readonly line: string; readonly control: ReactNode; readonly extra?: ReactNode; readonly last?: boolean; readonly planned?: PlannedId }) {
  return (
    <div style={{ alignItems: extra ? "start" : "center", borderBottom: last ? undefined : "1px solid #F0F0F0", boxSizing: "border-box", display: "flex", gap: 12, paddingBlock: 12, paddingInline: 14 }}>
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
  <div style={{ alignItems: "center", backgroundColor: "#F3F3F3", borderRadius: 6, display: "flex", flexShrink: 0, height: 22, paddingInline: 8, ...t(12, 16, faint ? FAINT : MUTED), whiteSpace: "pre" }}>{children}</div>
);

function PlannedButton({ id, children, framed = true }: { readonly id: PlannedId; readonly children: ReactNode; readonly framed?: boolean }) {
  return (
    <button type="button" disabled {...plannedProps(id)}
      style={{ all: "unset", alignItems: "center", borderRadius: 8, boxShadow: framed ? "#DFDFDF 0px 0px 0px 1px inset" : undefined, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 6, height: framed ? 30 : 28, paddingInline: framed ? 12 : 8, opacity: 0.5, cursor: "default" }}>
      {children}
    </button>
  );
}

function Detail({ machine, current, live }: { readonly machine: FleetMachine; readonly current: boolean; readonly live: boolean }) {
  const sample = machine.sample ?? null;
  const dot = dotOf(machine, live);
  const loadPercent = sample?.loadPerCore == null ? null : Math.round(sample.loadPerCore * 100);
  const freeGiB = sample === null ? null : Math.round((sample.memoryTotalBytes - sample.memoryUsedBytes) / GIB);
  const totalGiB = sample === null ? null : Math.round(sample.memoryTotalBytes / GIB);
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 22, maxWidth: 760 }}>
      <div style={{ alignItems: "center", display: "flex", gap: 14 }}>
        <div style={{ alignItems: "center", backgroundColor: "#F3F3F3", borderRadius: 12, display: "flex", flexShrink: 0, height: 44, justifyContent: "center", width: 44 }}><Laptop size={22} /></div>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <h1 style={{ margin: 0, ...t(20, 26, INK, 600) }}>{machine.status.machine.name}</h1>
          <div style={{ alignItems: "center", display: "flex", gap: 6 }}>
            {dot === null ? null : <div style={{ backgroundColor: dot, borderRadius: 999, flexShrink: 0, height: 7, width: 7 }} />}
            <div role="status" style={t(13, 18, MUTED)}>{statusLine(machine, current, live)}</div>
          </div>
        </div>
      </div>
      <div style={{ display: "flex", gap: 10 }}>
        <Card label="Running" value={sample === null ? "—" : String(sample.admission.running)} />
        {/* Unknown until the host sends need-you counts (lane C's FleetMachine.work, R-C3): a dash, not a measured 0. */}
        <Card label="Waiting on you" value={(() => { const work = (machine as { work?: { attention: number } }).work; return work === undefined ? "—" : String(work.attention); })()} />
        <Card label="Load" value={loadPercent === null ? "—" : `${loadPercent}%`} unit={loadPercent === null ? undefined : "per core"} />
        <Card label="Memory free" value={freeGiB === null ? "—" : `${freeGiB} GB`} unit={totalGiB === null ? undefined : `of ${totalGiB} GB`} />
      </div>
      {current ? (
        <section aria-label="On this Mac" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ alignItems: "center", display: "flex", height: 24 }}><div style={t(13, 18, INK, 600)}>On this Mac</div></div>
          <div style={{ borderRadius: 12, boxShadow: "#ECECEC 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", overflow: "clip" }}>
            <Row title="Run agents on this Mac" line="Turn off to only use your other machines. GOAT restarts to apply it."
              planned="machines-run-agents" control={<PlannedToggle id="machines-run-agents" on />} />
            <Row title="Let other devices connect" line="Phones and computers on your network or Tailscale can pair with this Mac. GOAT restarts to apply it."
              planned="machines-connect" control={<PlannedToggle id="machines-connect" on={false} />}
              extra={<div style={{ alignItems: "center", display: "flex", gap: 6, opacity: 0.5 }} title={plannedTooltip("machines-connect")}>
                <div style={t(12, 16, FAINT)}>Reachable from</div><Chip>Same network</Chip><Chip>Your tailnet</Chip><Chip faint>Anywhere · GOAT Connect, soon</Chip>
              </div>} />
            <Row title="Phone notifications" line="Send bot activity to your phone as notifications and Live Activities." last
              planned="machines-phone-notifications" control={<PlannedToggle id="machines-phone-notifications" on={false} />} />
          </div>
        </section>
      ) : null}
      {current ? (
        <section aria-label="Devices that can connect" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ alignItems: "center", display: "flex", height: 24, justifyContent: "space-between" }}>
            <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
              <div style={t(13, 18, INK, 600)}>Devices that can connect</div>
              <Planned id="machines-pairing" />
            </div>
            <div style={{ display: "flex", gap: 6 }}>
              <PlannedButton id="machines-pairing" framed={false}><span style={t(13, 16, MUTED)}>Revoke all others</span></PlannedButton>
              <PlannedButton id="machines-pairing"><Plus /><span style={t(13, 16, INK, 500)}>Pair a device</span></PlannedButton>
            </div>
          </div>
          <div style={{ borderRadius: 12, boxShadow: "#ECECEC 0px 0px 0px 1px inset", paddingBlock: 12, paddingInline: 14 }}>
            <div style={t(12, 16, FAINT)}>Pairing phones and computers comes with a later GOAT 2 update.</div>
          </div>
        </section>
      ) : null}
      <button type="button" disabled {...plannedProps("machines-details")}
        style={{ all: "unset", alignItems: "center", borderRadius: 12, boxShadow: "#ECECEC 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", gap: 10, paddingBlock: 12, paddingInline: 14, opacity: 0.5, cursor: "default" }}>
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}><path d="m9 6 6 6-6 6" fill="none" stroke={MUTED} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" /></svg>
        <span style={t(13, 18, INK, 600)}>Details</span>
        <Planned id="machines-details" />
        <span style={{ ...t(12, 16, FAINT), flex: "1 1 0%" }}>Port · Tailscale HTTPS · GOAT Connect · held webhooks · worktree checkouts · copy MCP URL / trace ID</span>
      </button>
    </div>
  );
}

function MachineList(props: { readonly snapshot: FleetSnapshot | null; readonly live: boolean; readonly selected: string | null; readonly onSelect: (id: string) => void }) {
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const all = props.snapshot?.machines ?? [];
  const matches = (m: FleetMachine) => q === "" || m.status.machine.name.toLowerCase().includes(q);
  // Stage A: the host's own machine first (goat2-fleet this_device).
  const current = all[0] !== undefined && matches(all[0]) ? all[0] : null;
  const others = all.slice(1).filter(matches);
  const row = (machine: FleetMachine, line: string) => {
    const id = machine.status.machine.nodeId;
    const dot = dotOf(machine, props.live);
    return (
      <button key={id} type="button" aria-pressed={props.selected === id} onClick={() => props.onSelect(id)}
        style={{ all: "unset", cursor: "pointer", alignItems: "center", backgroundColor: props.selected === id ? "#ECECEC" : undefined, borderRadius: 8, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 10, height: 48, paddingInline: 8 }}>
        <div style={{ alignItems: "center", backgroundColor: "#FFFFFF", borderRadius: 8, boxShadow: "#E6E6E6 0px 0px 0px 1px inset", display: "flex", flexShrink: 0, height: 30, justifyContent: "center", position: "relative", width: 30 }}>
          <Laptop size={16} />
          {dot === null ? null : <div style={{ backgroundColor: dot, border: "2px solid #FFFFFF", borderRadius: 999, bottom: -2, boxSizing: "border-box", height: 10, position: "absolute", right: -2, width: 10 }} />}
        </div>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 1, minWidth: 0 }}>
          <div style={{ ...t(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{machine.status.machine.name}</div>
          <div style={{ ...t(12, 16, MUTED), whiteSpace: "pre" }}>{line}</div>
        </div>
      </button>
    );
  };
  // No sample yet: say so, never a measured 0.
  const running = (m: FleetMachine) => (!props.live ? "Reconnecting…" : m.sample == null ? "Reading…" : `${m.sample.admission.running} running`);
  const group = (label: string) => <div style={{ paddingBottom: 4, paddingInline: 8, paddingTop: 12 }}><div style={t(12, 16, FAINT, 500)}>{label}</div></div>;
  return (
    <nav aria-label="Machines" style={{ backgroundColor: "#FFFFFF", borderRight: "1px solid #ECECEC", boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, height: "100%", paddingBottom: 10, paddingInline: 8, paddingTop: 6, width: 280 }}>
      <label style={{ alignItems: "center", backgroundColor: "#EDEDED", borderRadius: 8, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 8, height: 34, paddingInline: 10 }}>
        <svg width="15" height="15" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
          <circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          <path d="m20 20-3.5-3.5" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <input value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Search machines" aria-label="Search machines"
          style={{ all: "unset", flex: "1 1 0%", minWidth: 0, ...t(13, 18, INK) }} />
      </label>
      <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, overflowY: "auto" }}>
        {current === null ? null : <>{group("This Mac")}{row(current, `This Mac · ${running(current)}`)}</>}
        {others.length > 0 ? <>{group("Your machines")}{others.map((m) => row(m, running(m)))}</> : null}
        {group("Cloud")}
        <div style={{ alignItems: "center", display: "flex", gap: 10, height: 40, paddingInline: 8 }}>
          <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}><path d="M7 18a4.5 4.5 0 0 1-.6-8.96A6 6 0 0 1 18 9.5a4 4 0 0 1-.5 8.5z" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" /></svg>
          <div style={t(12, 16, FAINT)}>Cloud machines · coming soon</div>
        </div>
      </div>
      <button type="button" disabled {...plannedProps("machines-add")}
        style={{ all: "unset", alignItems: "center", borderRadius: 8, boxShadow: "#DFDFDF 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 6, height: 34, justifyContent: "center", opacity: 0.5, cursor: "default" }}>
        <Plus /><span style={t(13, 18, INK, 500)}>Add a machine</span>
        <Planned id="machines-add" style={{ marginLeft: 4 }} />
      </button>
    </nav>
  );
}

/** Settings › Machines main area: the list column and the picked machine (search `machine` = node id; else this Mac). */
export function MachinesSettingsMain({ machineId, onSelect }: { readonly machineId: string | null; readonly onSelect: (machineId: string) => void }) {
  const feed = useFleetFeed();
  const live = feed.live && feed.unavailable === null;
  const machines = feed.snapshot?.machines ?? [];
  const picked = machines.find((m) => m.status.machine.nodeId === machineId) ?? machines[0] ?? null;
  return (
    <div data-settings-page="machines" style={{ backgroundColor: "#FFFFFF", display: "flex", flex: "1 1 0%", minHeight: 0, minWidth: 0 }}>
      <MachineList snapshot={feed.snapshot} live={live} selected={picked?.status.machine.nodeId ?? null} onSelect={onSelect} />
      <div style={{ flex: "1 1 0%", minWidth: 0, overflowY: "auto", paddingBottom: 24, paddingInline: 40, paddingTop: 28 }}>
        {picked === null
          ? <div role="status" style={t(13, 18, MUTED)}>{feed.unavailable ?? (feed.live ? "Reading this machine…" : "Not connected to GOAT host.")}</div>
          : <Detail machine={picked} current={picked === machines[0]} live={live} />}
      </div>
    </div>
  );
}
