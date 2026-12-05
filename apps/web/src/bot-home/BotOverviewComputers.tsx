// Bot Home Overview > Computers: this computer, the Home machine and the pool, each with its state as a dot and as
// text, read from the host's fleet feed (useFleetFeed). Loading, out of reach and unavailable each say so; none of them
// reads as an empty fleet (UX-STATE-01). Manage machines opens Settings > Machines.
import { useId } from "react";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { useHostSelector } from "../host/HostProvider.tsx";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { readHostHomeMetadata } from "../fleet/fleetControlMeta.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { ChevronRightIcon, ComputerChromeIcon, ServerChromeIcon } from "./BotChromeChips.tsx";
import { fillCopy, useBotHomeCopy, type BotHomeCopy } from "./copy.ts";
import { overviewConnection, type OverviewConnection } from "./taskListState.ts";
import "./botHome.css";

/** Settings > Machines (settings/MachinesSettingsPage.tsx SETTINGS_MACHINES_PATH), kept here so App does not load that page. */
export const BOT_HOME_MACHINES_SETTINGS_PATH = "/settings/machines";
export const BOT_COMPUTERS_ROW_LIMIT = 5;

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const GREY_DOT = "var(--goat2-disabled-icon, #BDBDBD)";

const noteStyle = { color: MUTED, fontFamily: FONT, fontSize: 12, lineHeight: "16px", padding: "6px 8px" } as const;
const cardStyle = {
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 10,
  boxSizing: "border-box",
  display: "flex",
  flexDirection: "column",
  overflow: "hidden",
} as const;

type StateKind = "online" | "offline" | "goat_off" | "update_needed" | "blocked";

function stateKind(machine: FleetMachine): StateKind {
  switch (machine.status.state) {
    case "online":
      return "online";
    case "goat_off":
      return "goat_off";
    case "update_needed":
      return "update_needed";
    case "blocked":
      return "blocked";
    default:
      return "offline";
  }
}

function stateText(kind: StateKind, live: boolean, copy: BotHomeCopy): string {
  if (!live) return copy.computerReconnecting;
  switch (kind) {
    case "online":
      return copy.computerOnline;
    case "goat_off":
      return copy.computerGoatOff;
    case "update_needed":
      return copy.computerUpdateNeeded;
    case "blocked":
      return copy.computerBlocked;
    case "offline":
      return copy.computerOffline;
  }
}

function dotColor(kind: StateKind, live: boolean): string {
  if (!live) return GREY_DOT;
  if (kind === "online") return "var(--goat2-fleet-online, #34C759)";
  if (kind === "update_needed" || kind === "blocked") return "var(--goat2-accent-blue, #0169CC)";
  return GREY_DOT;
}

const STATE_ORDER: Readonly<Record<StateKind, number>> = { online: 0, blocked: 1, update_needed: 1, goat_off: 2, offline: 3 };

interface ComputerRow {
  readonly machine: FleetMachine;
  readonly kind: StateKind;
  readonly local: boolean;
  readonly home: boolean;
}

/** This computer first, then the Home machine, then the pool: online before needs-attention before off, by name. */
function orderedRows(snapshot: FleetSnapshot): ComputerRow[] {
  const localId = findLocalFleetMachine(snapshot)?.status.machine.nodeId ?? null;
  const homeId = readHostHomeMetadata(snapshot)?.nodeId ?? null;
  const rows = snapshot.machines.map((machine) => ({
    machine,
    kind: stateKind(machine),
    local: machine.status.machine.nodeId === localId,
    home: machine.status.machine.nodeId === homeId,
  }));
  const rank = (row: ComputerRow) => (row.local ? 0 : row.home ? 1 : 2);
  return rows.sort(
    (a, b) =>
      rank(a) - rank(b) ||
      STATE_ORDER[a.kind] - STATE_ORDER[b.kind] ||
      a.machine.status.machine.name.localeCompare(b.machine.status.machine.name),
  );
}

function ComputersSkeleton({ label }: { readonly label: string }) {
  return (
    <div data-computers-loading="" role="status" aria-label={label} aria-busy="true" style={cardStyle}>
      {[0, 1].map((i) => (
        <div key={i} aria-hidden="true" style={{ alignItems: "center", borderTop: i === 0 ? "none" : "1px solid var(--goat2-line, #F0F0F0)", display: "flex", gap: 10, height: 40, padding: "0 12px" }}>
          <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 999, height: 8, width: 8 }} />
          <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 4, height: 12, width: i === 0 ? "46%" : "38%" }} />
        </div>
      ))}
    </div>
  );
}

function Tag({ label }: { readonly label: string }) {
  return (
    <span className="bh-chip" data-tone="compact" data-chrome-chip="role" data-computer-tag="">
      {label}
    </span>
  );
}

export interface BotOverviewComputersProps {
  readonly snapshot: FleetSnapshot | null;
  /** The host's reason the fleet feed cannot be read, as useFleetFeed reports it. */
  readonly unavailable: string | null;
  readonly connection: OverviewConnection;
  readonly onManageMachines: () => void;
}

export function BotOverviewComputers({ snapshot, unavailable, connection, onManageMachines }: BotOverviewComputersProps) {
  const copy = useBotHomeCopy();
  const titleId = useId();
  const live = connection === "open" && unavailable === null;
  const rows = snapshot ? orderedRows(snapshot) : [];
  const visible = rows.slice(0, BOT_COMPUTERS_ROW_LIMIT);
  const hidden = rows.length - visible.length;
  const online = rows.filter((row) => row.kind === "online").length;

  let body;
  if (rows.length === 0) {
    // Nothing to list: say why before calling the fleet empty (a cached empty snapshot proves nothing while out of reach).
    body =
      unavailable !== null ? (
        <div data-computers-unavailable="" role="status" style={noteStyle}>{fillCopy(copy.computersUnavailable, { reason: unavailable })}</div>
      ) : connection === "offline" ? (
        <div data-computers-offline="" role="status" style={noteStyle}>{copy.computersOffline}</div>
      ) : snapshot === null ? (
        <ComputersSkeleton label={copy.computersLoading} />
      ) : (
        <div style={{ display: "flex", flexDirection: "column" }}>
          <div data-computers-empty="" style={{ ...noteStyle, color: INK, paddingBottom: 2 }}>{copy.computersEmpty}</div>
          <div style={{ ...noteStyle, paddingTop: 0 }}>{copy.computersEmptyHint}</div>
        </div>
      );
  } else {
    body = (
      <>
        {connection === "offline" ? <div data-computers-offline="" role="status" style={noteStyle}>{copy.computersOfflineSaved}</div> : null}
        {unavailable !== null ? (
          <div data-computers-unavailable="" role="status" style={noteStyle}>{fillCopy(copy.computersUnavailable, { reason: unavailable })}</div>
        ) : null}
        <ul data-computers-list="" style={{ ...cardStyle, listStyle: "none", margin: 0, padding: 0 }}>
          {visible.map((row, index) => {
            const ref = row.machine.status.machine;
            const status = stateText(row.kind, live, copy);
            return (
              <li
                key={ref.nodeId}
                data-computer-row={ref.nodeId}
                data-computer-state={row.kind}
                style={{
                  alignItems: "center",
                  borderTop: index === 0 ? "none" : "1px solid var(--goat2-line, #F0F0F0)",
                  boxSizing: "border-box",
                  display: "flex",
                  gap: 8,
                  minHeight: 40,
                  padding: "6px 12px",
                }}
              >
                <span
                  data-computer-dot=""
                  aria-hidden="true"
                  style={{ backgroundColor: dotColor(row.kind, live), borderRadius: 999, flexShrink: 0, height: 8, width: 8 }}
                />
                <span data-chrome-icon="computer" style={{ color: MUTED, display: "inline-flex", flexShrink: 0 }}>
                  {row.local ? <ComputerChromeIcon size={14} /> : <ServerChromeIcon size={14} />}
                </span>
                <span style={{ alignItems: "center", display: "flex", flex: "1 1 0%", gap: 6, minWidth: 0 }}>
                  <span
                    data-computer-name=""
                    style={{ color: INK, fontFamily: FONT, fontSize: 13, fontWeight: 500, lineHeight: "16px", minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
                  >
                    {ref.name}
                  </span>
                  {row.local ? <Tag label={copy.computerThis} /> : null}
                  {row.home ? <Tag label={copy.computerHome} /> : null}
                </span>
                <span className="bh-tabular" data-computer-status="" style={{ color: MUTED, flexShrink: 0, fontFamily: FONT, fontSize: 12, lineHeight: "16px", whiteSpace: "nowrap" }}>
                  {status}
                </span>
              </li>
            );
          })}
        </ul>
      </>
    );
  }

  return (
    <section aria-labelledby={titleId} data-bot-computers="" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      <div style={{ alignItems: "center", display: "flex", height: 24, justifyContent: "space-between" }}>
        <h3 id={titleId} className="bh-section-title">
          {copy.computersTitle}
        </h3>
        {live && rows.length > 0 ? (
          <span className="bh-chip" data-tone="compact" data-chrome-chip="count" data-computers-count="">
            {fillCopy(copy.computersOnlineCount, { online, total: rows.length })}
          </span>
        ) : (
          <span data-computers-count="" style={{ color: MUTED, fontFamily: FONT, fontSize: 12, lineHeight: "16px" }} />
        )}
      </div>
      {body}
      <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}>
        <span data-computers-more="" style={{ color: MUTED, fontFamily: FONT, fontSize: 12, lineHeight: "16px", paddingLeft: 8 }}>
          {hidden > 0 ? fillCopy(copy.computersMore, { count: hidden }) : ""}
        </span>
        <button
          type="button"
          className="bh-button"
          data-variant="quiet"
          data-computers-manage=""
          onClick={onManageMachines}
          style={{ color: INK, padding: "4px 8px" }}
        >
          {copy.computersManage}
          <ChevronRightIcon size={12} />
        </button>
      </div>
    </section>
  );
}

/** The Overview's Computers card on the live host: the shared fleet feed plus the connection the task list reads. */
export function HostBotOverviewComputers({ onManageMachines }: { readonly onManageMachines: () => void }) {
  const feed = useFleetFeed();
  const connection = useHostSelector(
    (s) => overviewConnection({ connection: s.connection, everConnected: s.everConnected === true, fromCache: s.fromCache }),
    Object.is,
  );
  return <BotOverviewComputers snapshot={feed.snapshot} unavailable={feed.unavailable} connection={connection} onManageMachines={onManageMachines} />;
}
