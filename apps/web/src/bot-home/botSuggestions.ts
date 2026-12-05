// Bot inspector > Suggested (PRD v3 A1): at most two next connection steps, each one a flow the app really has
// (Settings > Channels > Slack, the Routines page), chosen only from states the app has read. A state still loading or
// out of reach suggests nothing, so a card never claims a gap that is not there. Adding a computer is not offered:
// Settings > Machines still marks adding a machine and pairing as Planned (planned/registry.ts machines-add,
// machines-pairing), so there is no flow to send the person to yet.
import type { SlackHubState } from "./connectStatus.ts";

export type SuggestionId = "connect-slack" | "create-routine";

/** At most this many cards (A1: max 1-2). */
export const SUGGESTED_LIMIT = 2;

export interface SuggestionInputs {
  readonly slack: SlackHubState;
  /** This bot's routines (bound to its chat), or null while unknown (loading, offline, unsupported). */
  readonly routineCount: number | null;
  readonly hidden: readonly string[];
}

export function suggestions({ slack, routineCount, hidden }: SuggestionInputs): SuggestionId[] {
  const out: SuggestionId[] = [];
  if (slack.kind === "ready" && (slack.status === "not_set_up" || slack.status === "off")) out.push("connect-slack");
  if (routineCount === 0) out.push("create-routine");
  return out.filter((id) => !hidden.includes(id)).slice(0, SUGGESTED_LIMIT);
}
