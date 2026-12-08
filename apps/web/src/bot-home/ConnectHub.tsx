// The bot sidebar's Connect Hub (PRD v3 A1, A4): one compact block pinned to the bottom of the sidebar with Computers
// (online count from the fleet feed) and Channels (Slack status). Each line opens its settings flow; the caller keeps
// the bot chat as the return target so the person comes back in one click. States the app cannot know yet say so.
import type { ReactNode } from "react";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { useHostSelector } from "../host/HostProvider.tsx";
import { ChannelChromeIcon, ComputerChromeIcon } from "./BotChromeChips.tsx";
import { fillCopy } from "./copy.ts";
import { computersHubState, useSlackHubState, type ComputersHubState, type SlackHubState } from "./connectStatus.ts";
import { useBotSidebarCopy, type BotSidebarCopy } from "./sidebarCopy.ts";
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

export function slackStatus(state: SlackHubState, copy: BotSidebarCopy): { readonly text: string; readonly dot: DotState } {
  switch (state.kind) {
    case "checking":
      return { text: copy.hubChecking, dot: "unknown" };
    case "offline":
      return { text: copy.hubHostOffline, dot: "unknown" };
    case "unavailable":
      return { text: copy.slackUnavailable, dot: "unknown" };
    case "error":
      return { text: copy.slackLoadError, dot: "unknown" };
    case "ready":
      switch (state.status) {
        case "connected":
          return { text: copy.slackConnected, dot: "on" };
        case "connecting":
          return { text: copy.slackConnecting, dot: "unknown" };
        case "reconnecting":
          return { text: copy.slackReconnecting, dot: "unknown" };
        case "error":
          return { text: copy.slackError, dot: "off" };
        case "off":
          return { text: copy.slackOff, dot: "off" };
        case "not_set_up":
          return { text: copy.slackNotSetUp, dot: "off" };
      }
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

/**
 * The Connect Hub's card: compact lines pinned to the bottom of a sidebar. ART-UX reuses it for the Artifacts page's
 * machine count ("Machines 22/24"), so both sidebars read alike.
 */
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

export interface ConnectHubProps {
  readonly computers: ComputersHubState;
  readonly slack: SlackHubState;
  readonly onOpenComputers: () => void;
  readonly onOpenChannels: () => void;
}

export function ConnectHub({ computers, slack, onOpenComputers, onOpenChannels }: ConnectHubProps) {
  const copy = useBotSidebarCopy();
  return (
    <HubCard
      label={copy.hubLabel}
      lines={[
        { id: "computers", iconKind: "computer", icon: <ComputerChromeIcon size={15} />, label: copy.hubComputers, status: computersStatus(computers, copy), onOpen: onOpenComputers, a11y: copy.hubOpenComputers },
        { id: "channels", iconKind: "channel", icon: <ChannelChromeIcon size={15} />, label: copy.hubChannels, status: slackStatus(slack, copy), onOpen: onOpenChannels, a11y: copy.hubOpenChannels },
      ]}
    />
  );
}

/** The Connect Hub on the live host: the shared fleet feed and the shared Slack status. */
export function HostConnectHub({ onOpenComputers, onOpenChannels }: { readonly onOpenComputers: () => void; readonly onOpenChannels: () => void }) {
  const feed = useFleetFeed();
  const everConnected = useHostSelector((s) => s.everConnected === true, Object.is);
  const slack = useSlackHubState();
  return <ConnectHub computers={computersHubState(feed, everConnected)} slack={slack} onOpenComputers={onOpenComputers} onOpenChannels={onOpenChannels} />;
}
