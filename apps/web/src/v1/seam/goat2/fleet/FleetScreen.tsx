// GOAT 2 Fleet screen (lane R-E, Paper M7 "Fleet — graph on top · Table tab", file 01M8J7ND26Y5SZHT62RK4X71JG): the
// header, Table | Analysis tabs, v1's FleetGraph (lifted verbatim, apps/web/src/components/fleet/FleetGraph.tsx
// @916b5ccc1b2) with the graph legend, and the Machines table; the Machines sidebar beside it. Style values are the
// board's (docs/PAPER.md: values from the export). Data is the host's fleet feed through fleetAdapter.ts: one pass
// over machines with the host's counters, nothing per thread.
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import type { FleetSnapshot as Goat2FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import type { FleetMachine } from "@goat/client-runtime/state/fleet";
import { FleetGraph } from "../../../components/fleet/FleetGraph";
import { FleetConnectionIcon } from "../../../components/fleet/FleetConnectionGlyph";
import { fleetConnectionLegend } from "../../../components/fleet/fleetConnection";
import { MaximizeIcon, MinimizeIcon, XIcon } from "../../../components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { useNativeTitlebarHeight } from "../../../lib/windowControlsOverlay";
import { v1PortalRoot } from "../../base-ui/portalRoot.ts";
import { isImeComposingEvent } from "../../../../ui-state/ime.ts";
import { createGoat2FleetAdapter, type Goat2FleetView } from "./fleetAdapter";
import { FleetAnalysis } from "./FleetAnalysis";

export type FleetTab = "table" | "analysis";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";
const text = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box", color, fontFamily: FONT, fontSize: size, lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

/**
 * Status dots. Inside the Fleet panel (table) machine health keeps the board's / v1's telemetry colours; anything that
 * asks for the person (an update to run) is GOAT's needs-you blue (owner 2026-11-30).
 */
const NEEDS_YOU = "var(--goat2-accent-blue, #0169CC)";
const DOT = { online: "var(--goat2-fleet-online, #34C759)", off: "var(--goat2-disabled-icon, #BDBDBD)", update: NEEDS_YOU, waiting: "var(--goat2-disabled-icon, #BDBDBD)" } as const;

function dotOf(view: Goat2FleetView, id: string, live: boolean): string {
  const state = view.records.get(id)?.status.state;
  if (!live) return DOT.waiting;
  if (state === "online") return DOT.online;
  // Anything that asks for the person is needs-you blue (owner 2026-11-30), here as in the sidebar.
  if (state === "update_needed" || state === "blocked") return DOT.update;
  return DOT.off;
}

/** The sidebar is outside the Fleet panel, so the blue-only rule applies there: blue for needs-you, grey when away, none when fine. */
function sidebarDotOf(view: Goat2FleetView, id: string, live: boolean): string | null {
  const state = view.records.get(id)?.status.state;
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

/** "11 running", "Switched off", ... the second line of a machine everywhere (board copy). */
export function machineLine(view: Goat2FleetView, machine: FleetMachine, live: boolean): string {
  const state = view.records.get(machine.id)?.status.state;
  if (view.refused) return "Last known";
  if (!live) return "Reconnecting…";
  if (state === "goat_off") return "Switched off";
  if (state === "offline") return "Offline";
  if (state === "update_needed") return "Update available";
  if (state === "blocked") return "Needs attention";
  // Neither the host's counters nor a sample yet: unknown, never a measured 0.
  if (!view.runningKnownIds.has(machine.id)) return "Reading…";
  return `${machine.running} running`;
}

/** The Overview badge: the need-you total only when every counted machine reports it (never a partial sum). */
export function overviewAttention(view: Goat2FleetView | null): number | null {
  if (view === null || !view.attentionKnown) return null;
  return view.snapshot.totals.attention;
}

/** The header line: "1 online · 2 running · 1 need you" (board: online · reconnecting · off · running · need you). */
function summaryLine(view: Goat2FleetView, live: boolean): string {
  let online = 0, reconnecting = 0, off = 0;
  for (const machine of view.snapshot.machines) {
    const state = view.records.get(machine.id)?.status.state;
    if (!live) { if (!view.refused) reconnecting += 1; }
    else if (state === "online") online += 1;
    else if (state === "goat_off" || state === "offline") off += 1;
  }
  const parts = [`${online} online`];
  if (reconnecting > 0) parts.push(`${reconnecting} reconnecting`);
  if (off > 0) parts.push(`${off} off`);
  // Unknown totals are left out, never shown as a measured 0.
  if (view.runningKnown) parts.push(`${view.snapshot.totals.running} running`);
  if (view.attentionKnown && view.snapshot.totals.attention > 0) parts.push(`${view.snapshot.totals.attention} need you`);
  return parts.join(" · ");
}

const percent = (used: number, total: number) => (total > 0 ? Math.min(100, Math.max(0, Math.round((used / total) * 100))) : null);
/** v1 FLEET_HEAT load reads per core; the bar shows it as a share of one core per core (100% = 1.0). */
const loadPercent = (sample: HostSample) => (sample.loadPerCore === null ? null : Math.min(100, Math.round(sample.loadPerCore * 100)));

function Bar({ value, dim }: { readonly value: number | null; readonly dim: boolean }) {
  return (
    <div style={{ alignItems: "center", boxSizing: "border-box", display: "flex", gap: 8, width: "100%", opacity: dim ? 0.55 : 1 }}>
      <div style={{ backgroundColor: "var(--goat2-surface-muted, #EEEEEE)", borderRadius: 999, boxSizing: "border-box", flex: "1 1 0%", height: 4, minWidth: 0, overflow: "clip" }}>
        <div style={{ backgroundColor: INK, boxSizing: "border-box", height: 4, width: `${value ?? 0}%` }} />
      </div>
      {/* G27: "100%" fits on one line (the board's 30px held two digits only); tabular figures keep the three bars aligned. */}
      <div data-fleet-percent="" style={{ ...text(12, 17, MUTED), flexShrink: 0, fontVariantNumeric: "tabular-nums", textAlign: "right", whiteSpace: "nowrap", width: 36 }}>{value === null ? "—" : `${value}%`}</div>
    </div>
  );
}

const GRID: CSSProperties = { alignItems: "center", boxSizing: "border-box", display: "grid", gap: 14, gridTemplateColumns: "200px 64px 1fr 1fr 1fr 168px", paddingInline: 14 };

function MachinesTable(props: {
  readonly view: Goat2FleetView; readonly live: boolean;
  readonly selected: string | null; readonly onSelect: (id: string) => void; readonly onOpenSettings: (machineId: string) => void;
}) {
  const { view, live } = props;
  return (
    <section aria-label="Machines" style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 8 }}>
      <div style={{ alignItems: "center", boxSizing: "border-box", display: "flex", flexShrink: 0, height: 24, justifyContent: "space-between" }}>
        <div style={text(13, 18, INK, 600)}>Machines</div>
        <div style={text(12, 17, FAINT)}>Each machine reports on its own; rows update as they answer</div>
      </div>
      <div role="table" style={{ borderRadius: 12, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", flexDirection: "column", minHeight: 0, overflow: "clip" }}>
        <div role="row" style={{ ...GRID, backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", borderBottom: "1px solid var(--goat2-line, #F0F0F0)", paddingBlock: 8 }}>
          {["Machine", "Running", "Load (1 min)", "Memory", "Disk"].map((label) => <div key={label} role="columnheader" style={text(12, 16, FAINT)}>{label}</div>)}
          <div role="columnheader" aria-label="Actions" />
        </div>
        {view.snapshot.machines.map((machine) => {
          const sample = view.samples.get(machine.id);
          const answering = machine.answering && live;
          return (
            <div key={machine.id} role="row" aria-current={props.selected === machine.id || undefined} tabIndex={0}
              onClick={() => props.onSelect(machine.id)}
              onKeyDown={(event) => { if (event.target === event.currentTarget && (event.key === "Enter" || event.key === " ")) { event.preventDefault(); props.onSelect(machine.id); } }}
              style={{ ...GRID, borderBottom: "1px solid var(--goat2-line, #F0F0F0)", paddingBlock: 10, cursor: "pointer", backgroundColor: props.selected === machine.id ? "var(--goat2-surface-subtle, #FAFAFA)" : undefined }}>
              <div role="cell" style={{ alignItems: "center", boxSizing: "border-box", display: "flex", gap: 10, minWidth: 0 }}>
                <div style={{ backgroundColor: dotOf(view, machine.id, live), borderRadius: 999, flexShrink: 0, height: 7, width: 7 }} />
                <LaptopGlyph size={15} />
                <div style={{ ...text(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{machine.label}</div>
              </div>
              {/* A last-known count (disconnected or refused) is dimmed like the row's bars. */}
              <div role="cell" data-fleet-running="" style={{ ...text(13, 18, INK), opacity: answering ? 1 : 0.55 }}>{machine.answering && view.runningKnownIds.has(machine.id) ? machine.running : "—"}</div>
              {sample === undefined
                ? <><div role="cell" style={text(12, 16, FAINT)}>{machineLine(view, machine, live)}</div><div role="cell" /><div role="cell" /></>
                : <>
                  <div role="cell"><Bar value={loadPercent(sample)} dim={!answering} /></div>
                  <div role="cell"><Bar value={percent(sample.memoryUsedBytes, sample.memoryTotalBytes)} dim={!answering} /></div>
                  <div role="cell"><Bar value={percent(sample.disk.totalBytes - sample.disk.availableBytes, sample.disk.totalBytes)} dim={!answering} /></div>
                </>}
              <div role="cell" style={{ alignItems: "center", boxSizing: "border-box", display: "flex", gap: 10, justifyContent: "end" }}>
                <button type="button" onClick={(event) => { event.stopPropagation(); props.onOpenSettings(machine.id); }}
                  style={{ all: "unset", cursor: "pointer", borderRadius: 6, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", boxSizing: "border-box", paddingBlock: 4, paddingInline: 8, whiteSpace: "nowrap", ...text(12, 16, MUTED) }}>
                  Settings…
                </button>
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}

const LEGEND_DOT: CSSProperties = { borderRadius: 4, boxSizing: "border-box", flexShrink: 0, height: 8, width: 8 };

const GRAPH_ACTION_BUTTON: CSSProperties = {
  alignItems: "center",
  border: "none",
  borderRadius: 7,
  boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
  boxSizing: "border-box",
  color: MUTED,
  cursor: "pointer",
  display: "inline-flex",
  flexShrink: 0,
  height: 28,
  justifyContent: "center",
  padding: 0,
  width: 28,
};

const GRAPH_ACTION_BUTTON_CLASS =
  "bg-[var(--goat2-surface,#FFFFFF)] transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring";

const FOCUSABLE_SELECTOR =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

const KBD_HINT: CSSProperties = {
  backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
  borderRadius: 4,
  boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
  color: MUTED,
  fontFamily: 'var(--font-mono, ui-monospace, monospace)',
  fontSize: 10,
  lineHeight: "14px",
  marginLeft: 6,
  paddingBlock: 1,
  paddingInline: 4,
};

const dragRegion = (region: "drag" | "no-drag"): CSSProperties =>
  ({ WebkitAppRegion: region }) as CSSProperties;

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  if (target.isContentEditable) return true;
  return target.closest("[contenteditable='true'], [contenteditable='']") !== null;
}

function GraphLegendBar(props: { readonly view: Goat2FleetView; readonly hint: string }) {
  const { view, hint } = props;
  const connectionLegend = fleetConnectionLegend(view.connections.values());
  const legend = (dot: CSSProperties, label: string) => (
    <div key={label} style={{ alignItems: "center", boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 6 }}>
      <div style={{ ...LEGEND_DOT, ...dot }} />
      <div style={{ ...text(12, 16, MUTED), whiteSpace: "pre" }}>{label}</div>
    </div>
  );
  return (
    <div style={{ alignItems: "center", backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", boxShadow: "var(--goat2-border, #ECECEC) 0px 1px 0px inset", boxSizing: "border-box", display: "flex", flexShrink: 0, flexWrap: "wrap", gap: 14, paddingBlock: 10, paddingInline: 16 }}>
      {legend({ backgroundColor: "var(--goat2-fleet-running, #2F80ED)" }, "Running")}
      {/* Needs you is GOAT's needs-you blue in Fleet too (owner 2026-11-30); the board's orange is replaced. */}
      {legend({ backgroundColor: NEEDS_YOU }, "Needs you")}
      {legend({ boxShadow: "var(--goat2-faint, #8F8F8F) 0px 0px 0px 1.5px inset" }, "Reported")}
      {connectionLegend.length > 0 ? <div style={{ backgroundColor: "var(--goat2-card-border, #E2E2E2)", flexShrink: 0, height: 12, width: 1 }} /> : null}
      {connectionLegend.map((entry) => (
        <div key={entry.label} style={{ alignItems: "center", display: "flex", flexShrink: 0, gap: 6 }}>
          <FleetConnectionIcon state={entry.state} />
          <div style={{ ...text(12, 16, MUTED), whiteSpace: "pre" }}>{entry.label}</div>
        </div>
      ))}
      <div style={{ ...text(12, 16, FAINT), marginLeft: "auto" }}>{hint}</div>
    </div>
  );
}

function GraphCard(props: {
  readonly view: Goat2FleetView;
  readonly live: boolean;
  readonly unavailable: string | null;
  readonly selected: string | null;
  readonly onSelect: (id: string) => void;
  readonly onClearSelection: () => void;
  readonly onOpenSettings: (machineId: string) => void;
}) {
  const { view } = props;
  const [fullscreen, setFullscreen] = useState(false);
  const expandButtonRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const restoreFocusRef = useRef(false);
  const nativeTitlebarHeight = useNativeTitlebarHeight();

  const closeFullscreen = (restoreFocus: boolean) => {
    restoreFocusRef.current = restoreFocus;
    setFullscreen(false);
  };

  // oxlint-disable-next-line goat/react-effect-budget -- window keyboard listener for fullscreen Escape and F toggle
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || isImeComposingEvent(event)) return;
      if (fullscreen && event.key === "Escape") {
        // Yield Escape to any higher modal dialog (e.g. Command Palette) mounted above this overlay.
        const dialogs = document.querySelectorAll('[role="dialog"][aria-modal="true"]');
        if (dialogs.length > 0 && dialogs[dialogs.length - 1] !== dialogRef.current) return;
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        restoreFocusRef.current = true;
        setFullscreen(false);
        return;
      }
      if (event.repeat || event.metaKey || event.ctrlKey || event.altKey) return;
      const isFKey =
        (typeof event.key === "string" && event.key.toLowerCase() === "f") ||
        event.code === "KeyF";
      if (!isFKey) return;
      if (isEditableTarget(event.target)) return;
      if (fullscreen) {
        const dialogs = document.querySelectorAll('[role="dialog"][aria-modal="true"]');
        if (dialogs.length > 0 && dialogs[dialogs.length - 1] !== dialogRef.current) return;
        event.preventDefault();
        event.stopPropagation();
        restoreFocusRef.current = true;
        setFullscreen(false);
        return;
      }
      if (
        document.querySelector('[role="dialog"][aria-modal="true"], [role="menu"], [role="listbox"]') !==
        null
      ) {
        return;
      }
      event.preventDefault();
      setFullscreen(true);
    };
    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () => window.removeEventListener("keydown", onKeyDown, { capture: true });
  }, [fullscreen]);

  // oxlint-disable-next-line goat/react-effect-budget -- moves focus into the fullscreen dialog and restores it to the expand trigger on exit
  useEffect(() => {
    if (fullscreen) {
      dialogRef.current?.focus();
      return;
    }
    if (restoreFocusRef.current) {
      restoreFocusRef.current = false;
      expandButtonRef.current?.focus();
    }
  }, [fullscreen]);

  const selectedMachine =
    props.selected === null
      ? undefined
      : view.snapshot.machines.find((machine) => machine.id === props.selected);
  const totalMachines = view.snapshot.machines.length;
  const isDesktop = typeof window !== "undefined" && window.goat2Desktop !== undefined;
  const isMacDesktop = typeof window !== "undefined" && window.goat2Desktop?.platform === "darwin";
  const topInset = isMacDesktop ? 0 : nativeTitlebarHeight;

  const handleDialogKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Tab") return;
    const container = dialogRef.current;
    if (container === null) return;
    const focusables = [...container.querySelectorAll<HTMLElement | SVGElement>(FOCUSABLE_SELECTOR)];
    if (focusables.length === 0) {
      event.preventDefault();
      container.focus();
      return;
    }
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || active === container || !container.contains(active)) {
        event.preventDefault();
        last?.focus();
      }
    } else if (active === last) {
      event.preventDefault();
      first?.focus();
    }
  };

  const fullscreenOverlay = fullscreen ? (
    <div
      ref={dialogRef}
      tabIndex={-1}
      role="dialog"
      aria-modal="true"
      aria-label="Fleet topology graph"
      data-fleet-graph-fullscreen="true"
      onKeyDown={handleDialogKeyDown}
      className="@container/fleet-graph fixed inset-0 z-50 flex flex-col outline-none"
      style={{
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        boxSizing: "border-box",
        paddingTop: topInset > 0 ? topInset : undefined,
        pointerEvents: "auto",
      }}
    >
      <header
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
          boxShadow: "var(--goat2-border, #ECECEC) 0px -1px 0px inset",
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          gap: 12,
          minHeight: isMacDesktop ? 40 : 48,
          paddingBlock: isMacDesktop ? 6 : 8,
          paddingLeft: isMacDesktop ? 84 : 20,
          paddingRight: 16,
          ...(isDesktop ? dragRegion("drag") : {}),
        }}
      >
        <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 10, minWidth: 0 }}>
          <h2 style={{ ...text(15, 20, INK, 600), margin: 0 }}>Fleet</h2>
          <span
            data-fleet-graph-count=""
            style={{
              ...text(12, 16, MUTED, 500),
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              borderRadius: 999,
              fontVariantNumeric: "tabular-nums",
              paddingBlock: 2,
              paddingInline: 8,
              whiteSpace: "nowrap",
            }}
          >
            {totalMachines} {totalMachines === 1 ? "machine" : "machines"}
          </span>
          <div style={text(12, 16, MUTED)}>
            {props.unavailable === null ? summaryLine(view, props.live) : `Last known · ${props.unavailable}`}
          </div>
        </div>
        <div
          style={{
            alignItems: "center",
            display: "flex",
            flexShrink: 0,
            gap: 8,
            marginLeft: "auto",
            ...(isDesktop ? dragRegion("no-drag") : {}),
          }}
        >
          {selectedMachine === undefined ? null : (
            <div
              data-fleet-graph-selected-chip=""
              style={{
                alignItems: "center",
                backgroundColor: "var(--goat2-surface, #FFFFFF)",
                borderRadius: 999,
                boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                boxSizing: "border-box",
                display: "inline-flex",
                gap: 8,
                paddingBlock: 3,
                paddingLeft: 10,
                paddingRight: 6,
              }}
            >
              <div style={{ backgroundColor: dotOf(view, selectedMachine.id, props.live), borderRadius: 999, flexShrink: 0, height: 7, width: 7 }} />
              <span style={{ ...text(12, 16, INK, 500), maxWidth: 180, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                {selectedMachine.label}
              </span>
              <button
                type="button"
                onClick={() => {
                  closeFullscreen(false);
                  props.onOpenSettings(selectedMachine.id);
                }}
                className="bg-transparent transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                style={{
                  border: "none",
                  borderRadius: 6,
                  boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                  boxSizing: "border-box",
                  cursor: "pointer",
                  paddingBlock: 2,
                  paddingInline: 7,
                  whiteSpace: "nowrap",
                  ...text(11, 15, MUTED, 500),
                }}
              >
                Settings…
              </button>
              <button
                type="button"
                aria-label={`Clear ${selectedMachine.label} filter`}
                onClick={props.onClearSelection}
                className="bg-transparent transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                style={{
                  alignItems: "center",
                  border: "none",
                  borderRadius: 999,
                  color: MUTED,
                  cursor: "pointer",
                  display: "inline-flex",
                  height: 20,
                  justifyContent: "center",
                  padding: 0,
                  width: 20,
                }}
              >
                <XIcon className="size-3" aria-hidden="true" />
              </button>
            </div>
          )}
          <Tooltip>
            <TooltipTrigger
              render={
                <button
                  type="button"
                  aria-label="Exit fullscreen"
                  data-fleet-graph-exit=""
                  onClick={() => closeFullscreen(true)}
                  className={GRAPH_ACTION_BUTTON_CLASS}
                  style={GRAPH_ACTION_BUTTON}
                >
                  <MinimizeIcon className="size-3.5" aria-hidden="true" />
                </button>
              }
            />
            <TooltipPopup side="left">
              <span>Exit fullscreen</span>
              <kbd style={KBD_HINT}>Esc</kbd>
            </TooltipPopup>
          </Tooltip>
        </div>
      </header>
      <div
        data-fleet-graph-fullscreen-canvas=""
        style={{
          boxSizing: "border-box",
          flex: "1 1 0%",
          minHeight: 0,
          minWidth: 0,
          overflow: "hidden",
          position: "relative",
        }}
      >
        <FleetGraph
          snapshot={view.snapshot}
          connections={view.connections}
          currentMachineId={view.currentMachineId}
          selectedMachineId={props.selected}
          onSelectMachine={props.onSelect}
          heat={view.heat}
          fillHeight
        />
      </div>
      <GraphLegendBar view={view} hint="Click a machine to filter · Esc to exit" />
    </div>
  ) : null;

  return (
    <>
      <section aria-label="Fleet graph" className="@container/fleet-graph" style={{ backgroundColor: "var(--goat2-surface, #FFFFFF)", borderRadius: 14, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, overflow: "clip" }}>
        <div style={{ position: "relative" }}>
          <div style={{ position: "absolute", right: 10, top: 10, zIndex: 2 }}>
            <Tooltip>
              <TooltipTrigger
                render={
                  <button
                    ref={expandButtonRef}
                    type="button"
                    aria-label="Expand fleet graph"
                    aria-haspopup="dialog"
                    aria-expanded={fullscreen}
                    data-fleet-graph-expand=""
                    onClick={() => setFullscreen(true)}
                    className={GRAPH_ACTION_BUTTON_CLASS}
                    style={GRAPH_ACTION_BUTTON}
                  >
                    <MaximizeIcon className="size-3.5" aria-hidden="true" />
                  </button>
                }
              />
              <TooltipPopup side="left">
                <span>Expand fleet graph</span>
                <kbd style={KBD_HINT}>F</kbd>
              </TooltipPopup>
            </Tooltip>
          </div>
          {fullscreen ? (
            <div style={{ alignItems: "center", display: "flex", height: 340, justifyContent: "center", ...text(12, 16, FAINT) }}>
              Viewing fleet graph in fullscreen
            </div>
          ) : (
            <FleetGraph snapshot={view.snapshot} connections={view.connections} currentMachineId={view.currentMachineId}
              selectedMachineId={props.selected} onSelectMachine={props.onSelect} heat={view.heat} />
          )}
        </div>
        <GraphLegendBar view={view} hint="Click a machine to filter" />
      </section>
      {fullscreenOverlay === null
        ? null
        : typeof document !== "undefined"
          ? createPortal(fullscreenOverlay, v1PortalRoot())
          : fullscreenOverlay}
    </>
  );
}

function Tabs(props: { readonly tab: FleetTab; readonly onTab: (tab: FleetTab) => void; readonly analysis: boolean }) {
  const tab = (id: FleetTab, label: string, enabled: boolean) => {
    const active = props.tab === id;
    return (
      <button key={id} id={`fleet-tab-${id}`} type="button" role="tab" aria-selected={active} aria-disabled={!enabled || undefined} disabled={!enabled}
        aria-controls={enabled ? `fleet-${id}-panel` : undefined}
        title={enabled ? undefined : "Analysis comes with the next Fleet update"}
        onClick={() => props.onTab(id)}
        style={{ all: "unset", cursor: enabled ? "pointer" : "default", borderRadius: 6, boxSizing: "border-box", paddingBlock: 4, paddingInline: 10,
          ...(active ? { backgroundColor: "var(--goat2-seg-active, #FFFFFF)", boxShadow: "var(--goat2-shadow-pill, #0000000F 0px 1px 2px)" } : {}),
          ...text(12, 17, active ? INK : MUTED, 500), opacity: enabled ? 1 : 0.5 }}>
        {label}
      </button>
    );
  };
  return (
    <div role="tablist" aria-label="Fleet view" style={{ backgroundColor: "var(--goat2-seg-track, #F3F3F3)", borderRadius: 8, boxSizing: "border-box", display: "flex", padding: 2 }}>
      {tab("table", "Table", true)}
      {tab("analysis", "Analysis", props.analysis)}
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
  /** The host's security alerts (identity), drawn by the caller: above the graph, and under the Analysis header. */
  readonly alerts?: ReactNode;
}

/** One adapter per mounted screen, so heat hysteresis and the cached view follow the screen's life. */
export function useGoat2FleetView(snapshot: Goat2FleetSnapshot | null, live: boolean, refused = false): Goat2FleetView | null {
  const [adapt] = useState(() => createGoat2FleetAdapter());
  return useMemo(() => (snapshot === null ? null : adapt(snapshot, live, refused)), [adapt, snapshot, live, refused]);
}

function Message({ children }: { readonly children: ReactNode }) {
  return <div role="status" style={{ ...text(13, 18, MUTED), paddingBlock: 24 }}>{children}</div>;
}

export function FleetScreen(props: FleetScreenProps) {
  // A refusal after a snapshot (the host turned the feed off) shows its reason, and the machines read as last known,
  // as while disconnected: the old numbers are never shown as live.
  const live = props.live && props.unavailable === null;
  const view = useGoat2FleetView(props.snapshot, props.live, props.unavailable !== null);
  const toggle = (id: string) => props.onSelectMachine(props.selectedMachineId === id ? null : id);
  if (props.tab === "analysis" && view !== null) {
    return (
      <div data-fleet-screen="" style={{ boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, overflow: "hidden" }}>
        <FleetAnalysis view={view} live={live} unavailable={props.unavailable} alerts={props.alerts} tabs={<Tabs tab={props.tab} onTab={props.onTab} analysis />} />
      </div>
    );
  }
  return (
    <div data-fleet-screen="" style={{ boxSizing: "border-box", flex: "1 1 0%", minHeight: 0, overflowY: "auto", paddingBottom: 24, paddingInline: 40, paddingTop: 28 }}>
      <div style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 22, maxWidth: 760 }}>
        <div style={{ alignItems: "end", boxSizing: "border-box", display: "flex", gap: 12 }}>
          <div style={{ boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4 }}>
            <h1 style={{ ...text(20, 26, INK, 600), margin: 0 }}>Fleet</h1>
            <div role="status" style={text(13, 18, MUTED)}>
              {view === null
                ? (props.unavailable ?? (props.live ? "Reading this machine…" : "Not connected to GOAT host."))
                : props.unavailable === null ? summaryLine(view, live) : `Last known · ${props.unavailable}`}
            </div>
          </div>
          <Tabs tab={props.tab} onTab={props.onTab} analysis />
        </div>
        {view === null
          ? props.unavailable !== null ? <Message>{props.unavailable}</Message> : null
          : <>
            <div role="tabpanel" id="fleet-table-panel" aria-labelledby="fleet-tab-table" style={{ display: "flex", flexDirection: "column", gap: 22 }}>
              {props.alerts}
              <GraphCard
                view={view}
                live={live}
                unavailable={props.unavailable}
                selected={props.selectedMachineId}
                onSelect={toggle}
                onClearSelection={() => props.onSelectMachine(null)}
                onOpenSettings={props.onOpenSettings}
              />
              <MachinesTable view={view} live={live} selected={props.selectedMachineId} onSelect={toggle} onOpenSettings={props.onOpenSettings} />
            </div>
          </>}
      </div>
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
}

/** Paper M7 sidebar: search, Overview with the need-you count, This Mac, Your machines, Machine settings…. */
export function FleetSidebar(props: FleetSidebarProps) {
  const view = useGoat2FleetView(props.snapshot, props.live, (props.unavailable ?? null) !== null);
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const machines = (view?.snapshot.machines ?? []).filter((m) => q === "" || m.label.toLowerCase().includes(q));
  const current = machines.filter((m) => m.id === view?.currentMachineId);
  const others = machines.filter((m) => m.id !== view?.currentMachineId);
  const attention = overviewAttention(view) ?? 0;
  const group = (label: string) => (
    <div style={{ boxSizing: "border-box", paddingBottom: 4, paddingInline: 8, paddingTop: 12 }}><div style={text(12, 16, FAINT, 500)}>{label}</div></div>
  );
  const row = (machine: FleetMachine, line: string) => (
    <button key={machine.id} type="button" aria-pressed={props.selectedMachineId === machine.id} onClick={() => props.onSelectMachine(machine.id)}
      style={{ all: "unset", cursor: "pointer", alignItems: "center", borderRadius: 8, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 10, height: 48, paddingInline: 8,
        backgroundColor: props.selectedMachineId === machine.id ? "var(--goat2-row-selected, #ECECEC)" : undefined }}>
      <div style={{ alignItems: "center", backgroundColor: "var(--goat2-surface, #FFFFFF)", borderRadius: 8, boxShadow: "var(--goat2-border, #E6E6E6) 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", flexShrink: 0, height: 30, justifyContent: "center", position: "relative", width: 30 }}>
        <LaptopGlyph size={16} />
        {(() => {
          // A refused feed reads as last known here too (grey), as in the table.
          const dot = view ? sidebarDotOf(view, machine.id, props.live && !view.refused) : DOT.waiting;
          return dot === null ? null : <div style={{ backgroundColor: dot, border: "2px solid var(--goat2-sidebar, #F7F7F7)", borderRadius: 999, bottom: -2, boxSizing: "border-box", height: 10, position: "absolute", right: -2, width: 10 }} />;
        })()}
      </div>
      <div style={{ boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 1, minWidth: 0 }}>
        <div style={{ ...text(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{machine.label}</div>
        <div style={{ ...text(12, 16, MUTED), whiteSpace: "pre" }}>{line}</div>
      </div>
    </button>
  );
  return (
    <nav aria-label="Machines" style={{ backgroundColor: "var(--goat2-sidebar, #F7F7F7)", borderRight: "1px solid var(--goat2-border, #ECECEC)", boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, height: "100%", minWidth: 0, paddingBottom: 10, paddingInline: 8, paddingTop: 6, width: "100%" }}>
      <label style={{ alignItems: "center", backgroundColor: "var(--goat2-input-bg, #EDEDED)", borderRadius: 8, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 8, height: 34, paddingInline: 10 }}>
        <svg width="15" height="15" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
          <circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          <path d="m20 20-3.5-3.5" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <input value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Search machines" aria-label="Search machines"
          style={{ all: "unset", flex: "1 1 0%", minWidth: 0, ...text(13, 18, INK) }} />
      </label>
      <div style={{ boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, overflowY: "auto" }}>
        <button type="button" aria-pressed={props.selectedMachineId === null} onClick={() => props.onSelectMachine(null)}
          style={{ all: "unset", cursor: "pointer", alignItems: "center", backgroundColor: props.selectedMachineId === null ? "var(--goat2-row-selected, #ECECEC)" : undefined, borderRadius: 8, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 10, height: 36, marginTop: 8, paddingInline: 8 }}>
          <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
            <path d="M3 12h3l3-7 4 14 3-7h5" fill="none" stroke={INK} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          <div style={{ ...text(13, 18, INK, 500), flex: "1 1 0%" }}>Overview</div>
          {attention > 0 ? <div style={text(12, 17, NEEDS_YOU, 600)}>{attention}</div> : null}
        </button>
        {current.length > 0 ? <>{group("This Mac")}{current.map((m) => row(m, `This Mac · ${machineLine(view!, m, props.live)}`))}</> : null}
        {others.length > 0 ? <>{group("Your machines")}{others.map((m) => row(m, machineLine(view!, m, props.live)))}</> : null}
      </div>
      <button type="button" onClick={props.onOpenSettings}
        style={{ all: "unset", cursor: "pointer", alignItems: "center", backgroundColor: "var(--goat2-surface, #FFFFFF)", borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 6, height: 34, justifyContent: "center" }}>
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden data-icon="settings" style={{ flexShrink: 0 }}>
          <path d="M4 6h16M4 12h16M4 18h16" fill="none" stroke={INK} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          <circle cx="9" cy="6" r="2" fill="var(--goat2-surface, #FFFFFF)" stroke={INK} strokeWidth="1.5" />
          <circle cx="15" cy="12" r="2" fill="var(--goat2-surface, #FFFFFF)" stroke={INK} strokeWidth="1.5" />
          <circle cx="11" cy="18" r="2" fill="var(--goat2-surface, #FFFFFF)" stroke={INK} strokeWidth="1.5" />
        </svg>
        <div style={text(13, 18, INK, 500)}>Machine settings…</div>
      </button>
    </nav>
  );
}
