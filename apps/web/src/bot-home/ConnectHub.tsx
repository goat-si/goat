// The bot sidebar's Connect Hub (PRD v3 A1, A4): one compact block pinned to the bottom of the sidebar with Computers
// (online count from the fleet feed) and Channels (Slack status). Each line opens its settings flow; the caller keeps
// the bot chat as the return target so the person comes back in one click. States the app cannot know yet say so.
import type { ReactNode } from "react";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { useHostSelector } from "../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { ChannelChromeIcon, ComputerChromeIcon } from "./BotChromeChips.tsx";
import { fillCopy } from "./copy.ts";
import {
  computersHubState,
  useChannelsHubState,
  useSlackHubState,
  type ChannelsHubState,
  type ComputersHubState,
  type SlackHubState,
} from "./connectStatus.ts";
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

/** One line of a hub card: an icon, a label and its status with a dot; a button when it opens something. */
export interface HubLine {
  readonly id: string;
  readonly icon: ReactNode;
  /** data-chrome-icon of the icon tile. */
  readonly iconKind: string;
  readonly label: string;
  /** full: the whole sentence for the accessible name, where text is shortened to fit the line. */
  readonly status: { readonly text: string; readonly dot: DotState; readonly full?: string };
  readonly onOpen?: (() => void) | undefined;
  /** The line's accessible name; {status} is filled with the status in full. */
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
                className="bh-fact"
                data-chrome-chip="hub-status"
                data-connect-hub-status=""
                style={{ flexShrink: 1, marginLeft: "auto", minWidth: 0 }}
              >
                <span className="bh-state-dot" data-state={line.status.dot} aria-hidden="true" />
                <span className="bh-fact-text">{line.status.text}</span>
              </span>
            </>
          );
          const a11y = fillCopy(line.a11y, { status: line.status.full ?? line.status.text });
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
  readonly channels?: ChannelsHubState | undefined;
  readonly onOpenComputers: () => void;
  readonly onOpenChannels: () => void;
}

function multiChannelStatus(
  channels: ChannelsHubState | undefined,
  slack: SlackHubState,
  copy: BotSidebarCopy,
  webT: (key: WebTranslationKey, vars?: Readonly<Record<string, string | number>>) => string,
): HubLine["status"] {
  if (!channels || channels.kind !== "ready") return slackStatus(slack, copy);
  if (channels.status === "connected") {
    if (channels.connectedPlatforms.length === 1 && channels.connectedCount === 1) {
      const only = channels.connectedPlatforms[0];
      const platformKey: WebTranslationKey =
        only === "discord"
          ? "common.channelsPlatformDiscord"
          : only === "telegram"
            ? "common.channelsPlatformTelegram"
            : "common.channelsPlatformSlack";
      return { text: webT("common.channelsHubConnectedShortOne"), full: webT("common.channelsHubConnectedOne", { platform: webT(platformKey) }), dot: "on" };
    }
    return {
      text: webT("common.channelsHubConnectedShortMany", { count: channels.connectedCount }),
      full: webT("common.channelsHubConnectedMany", { count: channels.connectedCount }),
      dot: "on",
    };
  }
  switch (channels.status) {
    case "connecting":
      return { text: webT("common.channelsHubConnecting"), dot: "unknown" };
    case "reconnecting":
      return { text: webT("common.channelsHubReconnecting"), dot: "unknown" };
    case "error":
      return { text: webT("common.channelsHubError"), dot: "off" };
    case "off":
      return { text: webT("common.channelsHubOff"), dot: "off" };
    case "not_set_up":
      return slack.kind === "ready" && slack.status !== "not_set_up"
        ? slackStatus(slack, copy)
        : { text: webT("common.channelsHubNotSetUp"), dot: "off" };
  }
}

export function ConnectHub({ computers, slack, channels, onOpenComputers, onOpenChannels }: ConnectHubProps) {
  const copy = useBotSidebarCopy();
  const webT = useWebT();
  return (
    <HubCard
      label={copy.hubLabel}
      lines={[
        { id: "computers", iconKind: "computer", icon: <ComputerChromeIcon size={15} />, label: copy.hubComputers, status: computersStatus(computers, copy), onOpen: onOpenComputers, a11y: copy.hubOpenComputers },
        { id: "channels", iconKind: "channel", icon: <ChannelChromeIcon size={15} />, label: copy.hubChannels, status: multiChannelStatus(channels, slack, copy, webT), onOpen: onOpenChannels, a11y: copy.hubOpenChannels },
      ]}
    />
  );
}

/** The Connect Hub on the live host: the shared fleet feed and unified channel status. */
export function HostConnectHub({ onOpenComputers, onOpenChannels }: { readonly onOpenComputers: () => void; readonly onOpenChannels: () => void }) {
  const feed = useFleetFeed();
  const everConnected = useHostSelector((s) => s.everConnected === true, Object.is);
  const slack = useSlackHubState();
  const channels = useChannelsHubState();
  return <ConnectHub computers={computersHubState(feed, everConnected)} slack={slack} channels={channels} onOpenComputers={onOpenComputers} onOpenChannels={onOpenChannels} />;
}
