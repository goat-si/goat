// GOAT 2 Fleet Analysis tab (lane R-E slice D2, Paper M7a-W "Fleet — Analysis tab, light theme", file
// 01M8J7ND26Y5SZHT62RK4X71JG): the telemetry header (running · need you, hottest host, sample time), Threads and Hosts
// with CPU sparklines. Data logic is v1's, lifted verbatim (apps/web/src/components/fleet/fleetTelemetry.ts
// @916b5ccc1b2: fleetHostRows, hottestHost, hottestReading, signalTier, recordHostSamples, sparklinePath); the look is
// the board's values (GOAT 2 renders light only, so M7a-W). Sections the board shows without a GOAT 2 source yet (mesh
// row, 1h throughput, quota, alerts, OpenCodex Home, events) are not drawn until their hosts' data exists.
import { useMemo, type CSSProperties, type ReactNode } from "react";
import type { EnvironmentId, HostStatusEntry } from "@goat/contracts";
import { cpuPercent, loadPerCore, memoryPercent } from "@goat/client-runtime/state/host-metrics";
import type { FleetHeatTier } from "@goat/client-runtime/state/fleet-heat";
import {
  fleetHostRows,
  hottestHost,
  hottestReading,
  signalTier,
  sparklinePath,
} from "../../../components/fleet/fleetTelemetry";
import type { Goat2FleetView } from "./fleetAdapter";

const MONO = '"Geist Mono", ui-monospace, monospace';
const SANS = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const DIM = "var(--goat2-muted, #6B7780)";
const RULE = "var(--goat2-analysis-rule, #E6EBEF)";
const ACCENT = "var(--goat2-fleet-accent, #0A84D6)";
const ACCENT_TRANSPARENT = `rgb(from ${ACCENT} r g b / 0)`;
const RUNNING = "var(--goat2-fleet-running, #2F80ED)";
const OK = "var(--goat2-fleet-ok, #059669)";
/** The board's tones per v1 heat tier (normal, warm, hot, burning). */
const TIER: Record<FleetHeatTier, string> = {
  normal: ACCENT,
  warm: "var(--goat2-fleet-warm, #D97706)",
  hot: "var(--goat2-fleet-hot, #EA580C)",
  burning: "var(--goat2-danger-strong, #DC2626)",
};
const NEEDS_YOU = "var(--goat2-accent-blue, #0169CC)";

const label = (size = 10): CSSProperties => ({ boxSizing: "border-box", color: DIM, fontFamily: MONO, fontSize: size, letterSpacing: "0.12em", lineHeight: "14px", whiteSpace: "pre" });
const mono = (color: string, size = 12): CSSProperties => ({ boxSizing: "border-box", color, fontFamily: MONO, fontSize: size, lineHeight: "16px", whiteSpace: "pre" });

/** v1 FleetConsole's sample clock (FleetConsole.tsx clock: hour, minute, second). */
const clock = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit" });

function Bracket({ at }: { readonly at: "tl" | "tr" | "bl" | "br" }) {
  const side = (v: boolean) => (v ? `2px solid ${ACCENT}` : undefined);
  return <div aria-hidden style={{ position: "absolute", width: 18, height: 18, boxSizing: "border-box",
    top: at[0] === "t" ? 10 : undefined, bottom: at[0] === "b" ? 10 : undefined, left: at[1] === "l" ? 10 : undefined, right: at[1] === "r" ? 10 : undefined,
    borderTop: side(at[0] === "t"), borderBottom: side(at[0] === "b"), borderLeft: side(at[1] === "l"), borderRight: side(at[1] === "r") }} />;
}

function Stat(props: { readonly dot: string; readonly name: string; readonly value: number | string; readonly line?: string }) {
  return (
    <div style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 2 }}>
      <div style={{ alignItems: "center", boxSizing: "border-box", display: "flex", gap: 10 }}>
        <div style={{ backgroundColor: props.dot, borderRadius: 4, flexShrink: 0, height: 7, width: 7 }} />
        <div style={{ ...label(11), color: INK }}>{props.name}</div>
        <div style={{ borderTop: "1px dotted var(--goat2-analysis-dotted, #C9D3DA)", flexGrow: 1, height: 0, marginTop: 2 }} />
        <div style={{ boxSizing: "border-box", color: INK, fontFamily: MONO, fontSize: 34, fontWeight: 600, lineHeight: "36px" }}>{props.value}</div>
      </div>
      {props.line === undefined ? null : <div style={{ paddingLeft: 17, color: DIM, fontFamily: SANS, fontSize: 11, lineHeight: "15px" }}>{props.line}</div>}
    </div>
  );
}

export function FleetAnalysis(props: { readonly view: Goat2FleetView; readonly live: boolean; readonly tabs: ReactNode; readonly unavailable: string | null; readonly alerts?: ReactNode }) {
  const { view, live } = props;
  // One report per machine (its own host entry), last known while the feed is not live, as v1's reads are.
  const reports = useMemo(() => {
    const map = new Map<EnvironmentId, ReadonlyArray<HostStatusEntry>>();
    for (const [id, entry] of view.entries)
      map.set(id as EnvironmentId, [live ? entry : ({ ...entry, reachability: "unreachable", lastKnown: true } as HostStatusEntry)]);
    return map;
  }, [view.entries, live]);
  // Recorded by the adapter (fleetAdapter.ts history), so it survives switching to Table and back.
  const history = view.history;
  const rows = useMemo(() => fleetHostRows({
    machines: view.snapshot.machines,
    sshAliases: new Map(),
    reports,
    primaryEnvironmentId: view.currentMachineId as EnvironmentId | null,
  }), [view.snapshot.machines, reports, view.currentMachineId]);
  const hottest = hottestHost(rows, view.heat);
  const { totals } = view.snapshot;
  const reporting = rows.filter((row) => row.tone === "ok").length;
  return (
    <div data-fleet-analysis="" role="tabpanel" id="fleet-analysis-panel" aria-labelledby="fleet-tab-analysis"
      style={{ boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, position: "relative",
        background: "var(--goat2-analysis-bg)" }}>
      <header style={{ alignItems: "center", backgroundColor: "var(--goat2-analysis-header, #FAFBFCF2)", boxShadow: `${RULE} 0px -1px 0px inset`, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 20, height: 60, paddingInline: 28 }}>
        <div style={{ alignItems: "center", display: "flex", gap: 10 }}>
          <div style={{ backgroundColor: ACCENT, borderRadius: 4, height: 7, width: 7 }} />
          <h1 style={{ margin: 0, color: INK, fontFamily: SANS, fontSize: 18, fontWeight: 600, lineHeight: "22px" }}>Fleet</h1>
          <div style={{ ...label(11), color: ACCENT }}>TELEMETRY</div>
        </div>
        <div role="status" style={mono(DIM)}>
          {props.unavailable !== null ? `Last known · ${props.unavailable}` : <>{view.runningKnown ? `${totals.running} running` : "running —"}{view.attentionKnown && totals.attention > 0 ? <> · <span style={{ color: NEEDS_YOU }}>{totals.attention} need you</span></> : null}</>}
        </div>
        {hottest === null ? null : (
          <div style={{ alignItems: "baseline", display: "flex", gap: 7 }}>
            <div style={label()}>HOTTEST</div>
            <div style={{ color: INK, fontFamily: SANS, fontSize: 12, lineHeight: "16px", whiteSpace: "pre" }}>{hottest.row.label}</div>
            <div style={mono(TIER[hottest.tier])}>{hottest.cpu !== null ? `CPU ${hottestReading(hottest)}` : hottestReading(hottest)}</div>
          </div>
        )}
        <div style={{ alignItems: "baseline", display: "flex", gap: 7 }}>
          <div style={label()}>SAMPLED</div>
          <div style={mono(INK)}>{clock.format(view.observedAt)}</div>
        </div>
        <div style={{ flexGrow: 1 }} />
        {props.tabs}
      </header>
      <div aria-hidden style={{ backgroundImage: `linear-gradient(in oklab 90deg, ${ACCENT_TRANSPARENT} 0%, ${ACCENT} 50%, ${ACCENT_TRANSPARENT} 100%)`, flexShrink: 0, height: 1 }} />
      {props.alerts == null ? null : <div style={{ boxSizing: "border-box", flexShrink: 0, maxWidth: 760, paddingInline: 28, paddingTop: 14 }}>{props.alerts}</div>}
      <Bracket at="tl" /><Bracket at="tr" /><Bracket at="bl" /><Bracket at="br" />
      <div style={{ boxSizing: "border-box", display: "flex", flexGrow: 1, minHeight: 0 }}>
        <section aria-label="Threads" style={{ boxShadow: `${RULE} -1px 0px 0px inset`, boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, gap: 18, padding: 22, width: 300 }}>
          <div style={{ ...label(11), color: INK }}>THREADS</div>
          <Stat dot={RUNNING} name="RUNNING" value={view.runningKnown ? totals.running : "—"} line={`on ${totals.machines} ${totals.machines === 1 ? "machine" : "machines"}`} />
          {/* Unknown until the host sends need-you counts (R-C3): a dash, not a measured 0. */}
          <Stat dot={NEEDS_YOU} name="NEED YOU" value={view.attentionKnown ? totals.attention : "—"} />
        </section>
        <section aria-label="Hosts" style={{ boxShadow: `${RULE} -1px 0px 0px inset`, boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, gap: 18, padding: 22, width: 540 }}>
          <div style={{ alignItems: "center", display: "flex", gap: 12 }}>
            <div style={{ ...label(11), color: INK }}>{`HOSTS ${reporting}/${totals.machines}`}</div>
            <div style={{ flexGrow: 1 }} />
            <div style={{ ...label(), width: 150, flexShrink: 0 }}>CPU</div>
            <div style={{ ...label(), width: 116, flexShrink: 0 }}>MEM</div>
            <div style={{ ...label(), width: 52, flexShrink: 0, textAlign: "right" }}>LOAD 1M</div>
          </div>
          <ul style={{ listStyle: "none", margin: "-8px 0 0", padding: 0, display: "flex", flexDirection: "column" }}>
            {rows.map((row) => {
              const metrics = row.entry?.metrics;
              const cpu = metrics ? cpuPercent(metrics) : null;
              const mem = metrics ? memoryPercent(metrics) : null;
              const load = metrics ? loadPerCore(metrics) : null;
              const samples = (row.sourceKey === null ? undefined : history.get(row.sourceKey)) ?? [];
              const stale = row.tone !== "ok";
              const cpuColor = TIER[signalTier("cpu", cpu)];
              const memColor = TIER[signalTier("memory", mem)];
              const current = row.machineId !== null && row.machineId === view.currentMachineId;
              return (
                <li key={row.key} data-fleet-host="" style={{ boxShadow: `${RULE} 0px -1px 0px inset`, display: "flex", flexDirection: "column", justifyContent: "center", height: 50, opacity: stale ? 0.55 : 1 }}>
                  <div style={{ alignItems: "center", display: "flex", gap: 10 }}>
                    <div style={{ alignItems: "center", display: "flex", flexShrink: 0, gap: 7, width: 160, minWidth: 0 }}>
                      <div style={{ backgroundColor: stale ? DIM : OK, borderRadius: 3, flexShrink: 0, height: 6, width: 6 }} />
                      <div style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
                        <div style={{ color: INK, fontFamily: SANS, fontSize: 13, fontWeight: 500, lineHeight: "17px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{row.label}</div>
                        <div style={{ ...mono(DIM, 10), lineHeight: "13px" }}>{stale ? "LAST KNOWN" : current ? "THIS MAC" : "MACHINE"}</div>
                      </div>
                    </div>
                    <svg width="100" height="24" viewBox="0 0 100 24" aria-hidden style={{ flexShrink: 0 }}>
                      <line x1="0" y1="20.5" x2="100" y2="20.5" stroke="var(--goat2-analysis-dotted, #C9D3DA)" strokeDasharray="2 3" />
                      <path d={sparklinePath(samples.map((s) => s.cpu), 100, 24, 100)} fill="none" stroke={cpuColor} strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
                    </svg>
                    <div style={{ ...mono(cpuColor), flexShrink: 0, textAlign: "right", width: 40 }}>{cpu === null ? "—" : `${cpu}%`}</div>
                    <div role="meter" aria-label={`${row.label} memory used`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={mem ?? 0}
                      style={{ backgroundColor: RULE, borderRadius: 3, display: "flex", flexShrink: 0, height: 5, width: 70 }}>
                      <div style={{ backgroundColor: memColor, borderRadius: 3, height: 5, width: `${mem ?? 0}%` }} />
                    </div>
                    <div style={{ ...mono(INK), flexShrink: 0, textAlign: "right", width: 36 }}>{mem === null ? "—" : `${mem}%`}</div>
                    <div title="One-minute load per core" style={{ ...mono(DIM), flexShrink: 0, textAlign: "right", width: 52 }}>{load === null ? "—" : load.toFixed(1)}</div>
                  </div>
                </li>
              );
            })}
          </ul>
        </section>
      </div>
    </div>
  );
}

