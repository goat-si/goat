// Fleet before it has anything to show: its tabs, its loading rows, and the page that stands while Fleet's own code is on
// its way (surfaces.shell.ts). This file is in the entry bundle for that: keep it free of fleet state.
import type { CSSProperties } from "react";
import { CARD_SURFACE, STRIP_SURFACE } from "../cardSurface.ts";
import { RouteSuspenseFallback } from "../components/RouteSuspenseFallback.tsx";
import { useWebT } from "../i18n/index.ts";
import type { V1FleetTab as FleetTab } from "../surfaces.screens.types.ts";
import "../motion/microMotion.css";
import type { FleetScreenProps } from "./FleetScreen.tsx";
import { fleetText } from "./fleetType.ts";

const CARD_STYLE: CSSProperties = {
  ...CARD_SURFACE,
  boxSizing: "border-box",
  padding: 16,
  width: "100%",
};

/** Table | Devices | Routing | Analysis. */
export function FleetTabs(props: {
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
        className="goat2-segment"
      >
        {label}
      </button>
    );
  };
  return (
    <div
      role="tablist"
      aria-label={tr("fleet.tabs.ariaLabel")}
      className="goat2-segmented"
      style={{ flexWrap: "wrap" }}
    >
      {tab("table", tr("fleet.tabs.table"), true)}
      {props.showDevices ? tab("devices", tr("fleet.tabs.devices"), true) : null}
      {props.showRouting ? tab("routing", tr("fleet.tabs.routing"), true) : null}
      {tab("analysis", tr("fleet.tabs.analysis"), props.analysis)}
    </div>
  );
}

/** The machine map's height for its width (fleetGraphSize in @goat2/client) and the 36px legend under it, so the machine
 * list below does not move. */
const FLEET_MAP_HEIGHT = "calc(clamp(340px, 42cqw, 420px) + 36px)";

export function FleetLoadingSkeleton() {
  const tr = useWebT();
  return (
    <div
      role="status"
      aria-busy="true"
      data-fleet-loading=""
      style={{ display: "flex", flexDirection: "column", width: "100%" }}
    >
      <span className="sr-only">{tr("fleet.status.loadingAria")}</span>
      <div
        data-goat-skeleton-delay=""
        aria-hidden="true"
        style={{ display: "flex", flexDirection: "column", containerType: "inline-size", gap: 20, width: "100%" }}
      >
        <div
          style={{
            ...STRIP_SURFACE,
            display: "flex",
            gap: 16,
            alignItems: "center",
            boxSizing: "border-box",
            height: 36,
            padding: "0 14px",
          }}
        >
          <span className="goat2-skeleton-bar" style={{ height: 14, width: 120 }} />
          <span className="goat2-skeleton-bar" style={{ height: 14, width: 148 }} />
        </div>

        <div style={{ ...CARD_STYLE, display: "flex", flexDirection: "column", gap: 14, height: FLEET_MAP_HEIGHT }}>
          <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 12 }}>
            <span className="goat2-skeleton-bar" style={{ height: 14, width: 136 }} />
            <span className="goat2-skeleton-bar" style={{ height: 24, width: 88, borderRadius: "var(--radius-control)" }} />
          </div>
          <div style={{ alignItems: "center", display: "flex", flex: 1, justifyContent: "center", gap: 28, paddingBlock: 16 }}>
            <span className="goat2-skeleton-bar" style={{ borderRadius: "var(--radius-row)", height: 48, width: 124 }} />
            <span className="goat2-skeleton-bar" style={{ borderRadius: "var(--radius-row)", height: 48, width: 124 }} />
          </div>
        </div>

        <div style={{ ...CARD_STYLE, display: "flex", flexDirection: "column", gap: 12 }}>
          {[0, 1, 2].map((index) => (
            <div
              key={index}
              style={{
                alignItems: "center",
                borderTop: index > 0 ? "1px solid var(--goat2-border, #ECECEC)" : undefined,
                display: "flex",
                gap: 12,
                justifyContent: "space-between",
                paddingTop: index > 0 ? 12 : 0,
              }}
            >
              <div style={{ alignItems: "center", display: "flex", gap: 10, flex: 1, minWidth: 0 }}>
                <span className="goat2-skeleton-bar" style={{ borderRadius: "var(--radius-control)", flexShrink: 0, height: 28, width: 28 }} />
                <div style={{ display: "flex", flexDirection: "column", gap: 6, flex: 1, maxWidth: 220 }}>
                  <span className="goat2-skeleton-bar" style={{ height: 13, width: index === 0 ? "66%" : "52%" }} />
                  <span className="goat2-skeleton-bar" style={{ height: 11, width: index === 0 ? "48%" : "38%" }} />
                </div>
              </div>
              <span className="goat2-skeleton-bar" style={{ height: 12, width: 72 }} />
              <span className="goat2-skeleton-bar" style={{ height: 12, width: 64 }} />
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

/** Fleet's page while its code loads: the title, the tabs, the band and the rows stand where the loaded page draws them. */
export function FleetScreenPending(props: FleetScreenProps) {
  const tr = useWebT();
  const waiting = props.live && props.unavailable === null;
  const rows = waiting && (props.tab === "table" || props.tab === "analysis");
  return (
    <div data-fleet-screen-pending="" className="fleet-screen-scroll" style={{ boxSizing: "border-box", flex: "1 1 0%", minHeight: 0, minWidth: 0, overflowY: "auto", width: "100%" }}>
      <div className="fleet-screen-content" style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 20, width: "100%" }}>
        <div style={{ alignItems: "end", boxSizing: "border-box", display: "flex", flexWrap: "wrap", gap: 12, width: "100%" }}>
          <div style={{ boxSizing: "border-box", display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4, minWidth: 200 }}>
            <h1 style={{ ...fleetText(20, 26, "var(--goat2-ink, #0D0D0D)", 600), margin: 0 }}>{tr("fleet.title")}</h1>
            <div style={fleetText(13, 18, "var(--goat2-muted, #5D5D5D)")}>{tr(waiting ? "fleet.status.checkingMachine" : "fleet.status.notConnected")}</div>
          </div>
          {props.headerAction}
          <FleetTabs tab={props.tab} onTab={props.onTab} analysis showDevices={props.devicesPanel !== undefined} showRouting={props.routingPanel !== undefined} />
        </div>
        {props.controlBand}
        {rows ? <FleetLoadingSkeleton /> : <RouteSuspenseFallback />}
      </div>
    </div>
  );
}
