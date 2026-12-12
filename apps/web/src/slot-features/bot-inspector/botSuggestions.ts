// Bot inspector > Suggested (PRD v3 A1): at most two next connection steps, each one a flow the app really has
// (Settings > Channels > Slack, the Routines page), chosen only from states the app has read. A state still loading or
// out of reach suggests nothing, so a card never claims a gap that is not there. Adding a computer or pairing a phone
// is not offered here; those flows live in Settings > Machines and Settings > System > Devices.
import type { ChannelsHubState, SlackHubState } from "../../bot-home/connectStatus.ts";

export type SuggestionId = "connect-slack" | "create-routine";

/** At most this many cards (A1: max 1-2). */
export const SUGGESTED_LIMIT = 2;

export interface SuggestionInputs {
  readonly slack: SlackHubState;
  /** Unified bot channel status (Slack, Discord, Telegram) when supported by the host. */
  readonly channels?: ChannelsHubState | undefined;
  /** This bot's routines (bound to its chat), or null while unknown (loading, offline, unsupported). */
  readonly routineCount: number | null;
  readonly hidden: readonly string[];
}

export function suggestions({ slack, channels, routineCount, hidden }: SuggestionInputs): SuggestionId[] {
  const out: SuggestionId[] = [];
  const anyUnifiedConnected = channels?.kind === "ready" && channels.connectedCount > 0;
  const unifiedNeedsConnect = channels?.kind === "ready" && (channels.status === "not_set_up" || channels.status === "off");
  const slackNeedsConnect = slack.kind === "ready" && (slack.status === "not_set_up" || slack.status === "off");
  if (!anyUnifiedConnected && (slackNeedsConnect || unifiedNeedsConnect)) out.push("connect-slack");
  if (routineCount === 0) out.push("create-routine");
  return out.filter((id) => !hidden.includes(id)).slice(0, SUGGESTED_LIMIT);
}
