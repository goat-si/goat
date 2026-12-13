import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { createPortal } from "react-dom";
import { FleetGraph } from "../components/fleet/FleetGraph";
import { FleetConnectionIcon } from "../components/fleet/FleetConnectionGlyph";
import { fleetConnectionLegend } from "../components/fleet/fleetConnection";
import { MaximizeIcon, MinimizeIcon, XIcon } from "../components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useNativeTitlebarHeight } from "../lib/windowControlsOverlay";
import { v1PortalRoot } from "../popup/base-ui/portalRoot.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { formatFleetErrorMessage } from "./fleetErrorFormat";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { hasBlockingShortcutOverlay } from "../keybindingsStore";
import type { Goat2FleetView } from "./fleetAdapter";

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
  fontFamily: "var(--font-mono, ui-monospace, monospace)",
  fontSize: 12,
  lineHeight: "16px",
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

const CONNECTION_LEGEND_KEY: Readonly<Record<string, WebTranslationKey>> = {
  connected: "fleet.graph.connConnected",
  reconnecting: "fleet.graph.connReconnecting",
  degraded: "fleet.graph.connDegraded",
  unreachable: "fleet.graph.connUnreachable",
  stopped: "fleet.graph.connStopped",
  attention: "fleet.graph.connAttention",
};

function GraphLegendBar(props: {
  readonly view: Goat2FleetView;
  readonly hint: string;
  readonly selectedMachine?: { readonly id: string; readonly label: string } | undefined;
  readonly onClearSelection?: (() => void) | undefined;
}) {
  const webT = useWebT();
  const { view, hint, selectedMachine, onClearSelection } = props;
  const connectionLegend = fleetConnectionLegend(view.connections.values());
  const legend = (dot: CSSProperties, label: string) => (
    <div key={label} style={{ alignItems: "center", boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 6 }}>
      <div style={{ ...LEGEND_DOT, ...dot }} />
      <div style={{ ...text(12, 16, MUTED), whiteSpace: "pre" }}>{label}</div>
    </div>
  );
  return (
    <div
      style={{
        alignItems: "center",
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        boxShadow: "var(--goat2-border, #ECECEC) 0px 1px 0px inset",
        boxSizing: "border-box",
        display: "flex",
        flexShrink: 0,
        flexWrap: "wrap",
        gap: 14,
        paddingBlock: 10,
        paddingInline: 16,
        width: "100%",
      }}
    >
      {legend({ backgroundColor: "var(--goat2-fleet-running, #2F80ED)" }, webT("fleet.graph.legendRunning"))}
      {legend({ backgroundColor: NEEDS_YOU }, webT("fleet.graph.legendNeedsYou"))}
      {legend({ boxShadow: "var(--goat2-faint, #8F8F8F) 0px 0px 0px 1.5px inset" }, webT("fleet.graph.legendReported"))}
      {connectionLegend.length > 0 ? (
        <div style={{ backgroundColor: "var(--goat2-card-border, #E2E2E2)", flexShrink: 0, height: 12, width: 1 }} />
      ) : null}
      {connectionLegend.map((entry) => {
        const key = CONNECTION_LEGEND_KEY[entry.state];
        return (
          <div key={entry.state} style={{ alignItems: "center", display: "flex", flexShrink: 0, gap: 6 }}>
            <FleetConnectionIcon state={entry.state} />
            <div style={{ ...text(12, 16, MUTED), whiteSpace: "pre" }}>
              {key ? webT(key) : entry.label}
            </div>
          </div>
        );
      })}
      {selectedMachine !== undefined && onClearSelection !== undefined ? (
        <button
          type="button"
          data-fleet-graph-filter-chip=""
          aria-label={webT("fleet.graph.clearFilterAria", { name: selectedMachine.label })}
          onClick={onClearSelection}
          className="bg-[var(--goat2-surface,#FFFFFF)] transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          style={{
            alignItems: "center",
            border: "none",
            borderRadius: 999,
            boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
            boxSizing: "border-box",
            cursor: "pointer",
            display: "inline-flex",
            gap: 6,
            marginLeft: "auto",
            paddingBlock: 3,
            paddingLeft: 10,
            paddingRight: 8,
            ...text(12, 16, INK, 500),
          }}
        >
          <span>{webT("fleet.graph.filteredChip", { name: selectedMachine.label })}</span>
          <span aria-hidden style={{ color: FAINT }}>·</span>
          <span style={{ color: MUTED }}>{webT("fleet.graph.showAll")}</span>
          <XIcon className="size-3" aria-hidden="true" />
        </button>
      ) : (
        <div style={{ ...text(12, 16, FAINT), marginLeft: "auto" }}>{hint}</div>
      )}
    </div>
  );
}

export interface FleetGraphCardProps {
  readonly view: Goat2FleetView;
  readonly live: boolean;
  readonly unavailable: string | null;
  readonly selected: string | null;
  readonly summaryText: string;
  readonly dotOf: (view: Goat2FleetView, id: string, live: boolean) => string;
  readonly onSelect: (id: string) => void;
  readonly onClearSelection: () => void;
  readonly onOpenSettings: (machineId: string) => void;
  readonly onNewThread?: ((machineId: string) => void) | undefined;
}

const BLOCKING_OVERLAY_SELECTOR =
  '[role="dialog"][aria-modal="true"]:not([hidden]):not([data-closed]), [role="menu"]:not([hidden]):not([data-closed])';

export function FleetGraphCard(props: FleetGraphCardProps) {
  const webT = useWebT();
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

  const { selected, onClearSelection } = props;

  // oxlint-disable-next-line goat/react-effect-budget -- window keyboard listener for fullscreen Escape, selection Escape, and F toggle
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || isImeComposingEvent(event)) return;
      if (event.key === "Escape") {
        if (fullscreen) {
          const dialogs = document.querySelectorAll('[role="dialog"][aria-modal="true"]');
          if (dialogs.length > 0 && dialogs[dialogs.length - 1] !== dialogRef.current) return;
          event.preventDefault();
          event.stopPropagation();
          event.stopImmediatePropagation();
          restoreFocusRef.current = true;
          setFullscreen(false);
          return;
        }
        if (selected !== null) {
          if (isEditableTarget(event.target)) return;
          if (hasBlockingShortcutOverlay()) return;
          event.preventDefault();
          event.stopPropagation();
          onClearSelection();
          return;
        }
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
      if (document.querySelector(BLOCKING_OVERLAY_SELECTOR) !== null) {
        return;
      }
      event.preventDefault();
      setFullscreen(true);
    };
    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () => window.removeEventListener("keydown", onKeyDown, { capture: true });
  }, [fullscreen, selected, onClearSelection]);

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
      aria-label={webT("fleet.graph.dialogAria")}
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
          <h2 style={{ ...text(15, 20, INK, 600), margin: 0 }}>{webT("fleet.title")}</h2>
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
            {totalMachines === 1
              ? webT("fleet.graph.machineCountOne", { count: totalMachines })
              : webT("fleet.graph.machineCountOther", { count: totalMachines })}
          </span>
          <div style={text(12, 16, MUTED)}>
            {props.unavailable === null
              ? props.summaryText
              : webT("fleet.status.lastKnownReason", { reason: formatFleetErrorMessage(props.unavailable) })}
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
              <div style={{ backgroundColor: props.dotOf(view, selectedMachine.id, props.live), borderRadius: 999, flexShrink: 0, height: 7, width: 7 }} />
              <span style={{ ...text(12, 16, INK, 500), maxWidth: 180, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                {selectedMachine.label}
              </span>
              {selectedMachine.id !== view.currentMachineId && props.onNewThread ? <button type="button" className="bg-transparent transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" style={{ border: "none", borderRadius: 6, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", cursor: "pointer", paddingBlock: 2, paddingInline: 7, whiteSpace: "nowrap", ...text(12, 16, MUTED, 500) }} onClick={() => { closeFullscreen(false); props.onNewThread?.(selectedMachine.id); }}>{webT("sidebar.projects.newThreadIn", { name: selectedMachine.label })}</button> : null}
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
                  ...text(12, 16, MUTED, 500),
                }}
              >
                {webT("fleet.table.settings")}
              </button>
              <button
                type="button"
                aria-label={webT("fleet.graph.clearFilterAria", { name: selectedMachine.label })}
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
                  aria-label={webT("fleet.graph.exitFullscreen")}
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
              <span>{webT("fleet.graph.exitFullscreen")}</span>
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
          onClearSelection={props.onClearSelection}
          centerResetLabel={webT("fleet.graph.resetHubAria")}
          heat={view.heat}
          fillHeight
        />
      </div>
      <GraphLegendBar
        view={view}
        hint={webT("fleet.graph.hintFullscreen")}
        selectedMachine={selectedMachine}
        onClearSelection={props.onClearSelection}
      />
    </div>
  ) : null;

  return (
    <>
      <section
        aria-label={webT("fleet.graph.sectionAria")}
        data-fleet-graph-card=""
        className="@container/fleet-graph"
        style={{
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          borderRadius: 14,
          boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          flexShrink: 0,
          overflow: "clip",
          width: "100%",
        }}
      >
        <div style={{ position: "relative", width: "100%" }}>
          <div style={{ position: "absolute", right: 10, top: 10, zIndex: 2 }}>
            <Tooltip>
              <TooltipTrigger
                render={
                  <button
                    ref={expandButtonRef}
                    type="button"
                    aria-label={webT("fleet.graph.expand")}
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
                <span>{webT("fleet.graph.expand")}</span>
                <kbd style={KBD_HINT}>F</kbd>
              </TooltipPopup>
            </Tooltip>
          </div>
          {fullscreen ? (
            <div style={{ alignItems: "center", display: "flex", height: 340, justifyContent: "center", ...text(12, 16, FAINT) }}>
              {webT("fleet.graph.viewingFullscreen")}
            </div>
          ) : (
            <FleetGraph
              snapshot={view.snapshot}
              connections={view.connections}
              currentMachineId={view.currentMachineId}
              selectedMachineId={props.selected}
              onSelectMachine={props.onSelect}
              onClearSelection={props.onClearSelection}
              centerResetLabel={webT("fleet.graph.resetHubAria")}
              heat={view.heat}
            />
          )}
        </div>
        <GraphLegendBar
          view={view}
          hint={webT("fleet.graph.hintCard")}
          selectedMachine={selectedMachine}
          onClearSelection={props.onClearSelection}
        />
      </section>
      {fullscreenOverlay === null
        ? null
        : typeof document !== "undefined"
          ? createPortal(fullscreenOverlay, v1PortalRoot())
          : fullscreenOverlay}
    </>
  );
}
