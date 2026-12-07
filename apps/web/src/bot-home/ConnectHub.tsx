// The bot sidebar's Connect Hub (PRD v3 A1, A4): one compact block pinned to the bottom of the sidebar with Computers
// (online count from the fleet feed) and Channels (Slack status). Each line opens its settings flow; the caller keeps
// the bot chat as the return target so the person comes back in one click. States the app cannot know yet say so.
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { useHostSelector } from "../host/HostProvider.tsx";
import { ChannelChromeIcon, ComputerChromeIcon } from "./BotChromeChips.tsx";
import { fillCopy } from "./copy.ts";
import { computersHubState, useSlackHubState, type ComputersHubState, type SlackHubState } from "./connectStatus.ts";
import { useBotSidebarCopy, type BotSidebarCopy } from "./sidebarCopy.ts";
import "./botHome.css";

type DotState = "on" | "off" | "unknown";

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

function HubIcon({ kind }: { readonly kind: "computers" | "channels" }) {
  return (
    <span className="bh-hub-icon" data-chrome-icon={kind === "computers" ? "computer" : "channel"}>
      {kind === "computers" ? <ComputerChromeIcon size={15} /> : <ChannelChromeIcon size={15} />}
    </span>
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
  const lines = [
    { id: "computers" as const, label: copy.hubComputers, status: computersStatus(computers, copy), open: onOpenComputers, a11y: copy.hubOpenComputers },
    { id: "channels" as const, label: copy.hubChannels, status: slackStatus(slack, copy), open: onOpenChannels, a11y: copy.hubOpenChannels },
  ];
  return (
    <nav aria-label={copy.hubLabel} data-connect-hub="" className="bh-font" style={{ flexShrink: 0, padding: "8px 0 10px" }}>
      <div className="bh-card bh-hub">
        {lines.map((line) => (
          <button
            key={line.id}
            type="button"
            className="bh-hub-row"
            data-connect-hub-line={line.id}
            aria-label={fillCopy(line.a11y, { status: line.status.text })}
            onClick={line.open}
          >
            <HubIcon kind={line.id} />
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
          </button>
        ))}
      </div>
    </nav>
  );
}

/** The Connect Hub on the live host: the shared fleet feed and the shared Slack status. */
export function HostConnectHub({ onOpenComputers, onOpenChannels }: { readonly onOpenComputers: () => void; readonly onOpenChannels: () => void }) {
  const feed = useFleetFeed();
  const everConnected = useHostSelector((s) => s.everConnected === true, Object.is);
  const slack = useSlackHubState();
  return <ConnectHub computers={computersHubState(feed, everConnected)} slack={slack} onOpenComputers={onOpenComputers} onOpenChannels={onOpenChannels} />;
}
