// A compact status card pinned to the bottom of a sidebar (the Artifacts page's machine count), and the words for how many
// computers answer, which Bot Home's owner line shares. States the app cannot know yet say so.
import type { ReactNode } from "react";
import { fillCopy } from "./copy.ts";
import type { ComputersHubState } from "./connectStatus.ts";
import type { BotSidebarCopy } from "./sidebarCopy.ts";
import "./botHome.css";

export type DotState = "on" | "off" | "unknown";

export function computersStatus(state: ComputersHubState, copy: BotSidebarCopy): { readonly text: string; readonly dot: DotState } {
  switch (state.kind) {
    case "checking":
      return { text: copy.hubChecking, dot: "unknown" };
    case "offline":
      return { text: copy.hubHostOffline, dot: "unknown" };
    case "unavailable":
      return { text: copy.hubUnavailable, dot: "unknown" };
    case "ready":
      return state.total === 0
        ? { text: copy.hubComputersNone, dot: "off" }
        : { text: fillCopy(copy.hubComputersOnline, { online: state.online, total: state.total }), dot: state.online > 0 ? "on" : "off" };
  }
}

/** One line of a hub card: an icon, a label and a status chip with a dot; a button when it opens something. */
export interface HubLine {
  readonly id: string;
  readonly icon: ReactNode;
  /** data-chrome-icon of the icon tile. */
  readonly iconKind: string;
  readonly label: string;
  readonly status: { readonly text: string; readonly dot: DotState };
  readonly onOpen?: (() => void) | undefined;
  /** The line's accessible name; {status} is filled with the status text. */
  readonly a11y: string;
}

export function HubCard({ label, lines, dataAttr }: { readonly label: string; readonly lines: readonly HubLine[]; readonly dataAttr?: string }) {
  return (
    <nav aria-label={label} {...{ [dataAttr ?? "data-connect-hub"]: "" }} className="bh-font" style={{ flexShrink: 0, padding: "8px 0 10px" }}>
      <div className="bh-card bh-hub">
        {lines.map((line) => {
          const content = (
            <>
              <span className="bh-hub-icon" data-chrome-icon={line.iconKind}>{line.icon}</span>
              <span data-connect-hub-label="" style={{ flexShrink: 0, fontWeight: 500, whiteSpace: "nowrap" }}>{line.label}</span>
              <span
                className="bh-chip"
                data-tone="compact"
                data-chrome-chip="hub-status"
                data-connect-hub-status=""
                style={{ flexShrink: 1, marginLeft: "auto", minWidth: 0 }}
              >
                <span className="bh-state-dot" data-state={line.status.dot} aria-hidden="true" />
                <span className="bh-chip-text">{line.status.text}</span>
              </span>
            </>
          );
          const a11y = fillCopy(line.a11y, { status: line.status.text });
          return line.onOpen ? (
            <button key={line.id} type="button" className="bh-hub-row" data-connect-hub-line={line.id} aria-label={a11y} onClick={line.onOpen}>
              {content}
            </button>
          ) : (
            <div key={line.id} className="bh-hub-row" data-connect-hub-line={line.id} role="status" aria-label={a11y}>
              {content}
            </div>
          );
        })}
      </div>
    </nav>
  );
}
