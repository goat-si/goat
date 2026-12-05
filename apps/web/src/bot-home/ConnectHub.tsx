// The bot sidebar's Connect Hub (PRD v3 A1, A4): one compact block pinned to the bottom of the sidebar with Computers
// (online count from the fleet feed) and Channels (Slack status). Each line opens its settings flow; the caller keeps
// the bot chat as the return target so the person comes back in one click. States the app cannot know yet say so.
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { useHostSelector } from "../host/HostProvider.tsx";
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
    <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      {kind === "computers" ? (
        <>
          <rect x="3" y="4" width="18" height="12" rx="2" fill="none" stroke="currentColor" strokeWidth="1.8" />
          <path d="M8 20h8M12 16v4" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
        </>
      ) : (
        <path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12Z" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" />
      )}
    </svg>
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
            <span style={{ color: "var(--goat2-muted, #5D5D5D)", display: "inline-flex" }}><HubIcon kind={line.id} /></span>
            <span style={{ fontWeight: 500 }}>{line.label}</span>
            <span data-connect-hub-status="" style={{ alignItems: "center", color: "var(--goat2-muted, #5D5D5D)", display: "inline-flex", gap: 6, marginLeft: "auto", minWidth: 0, overflow: "hidden", whiteSpace: "nowrap" }}>
              <span className="bh-state-dot" data-state={line.status.dot} aria-hidden="true" />
              <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>{line.status.text}</span>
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
