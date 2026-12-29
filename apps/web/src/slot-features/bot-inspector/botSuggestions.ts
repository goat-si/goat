// Suggest Slack or routines only after confirming a gap. Loading and unreachable states prove nothing.
import type { ChannelsHubState, SlackHubState } from "./connectStatus.ts";

export type SuggestionId = "connect-slack" | "create-routine";

export const SUGGESTED_LIMIT = 2;

export interface SuggestionInputs {
  readonly slack: SlackHubState;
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
