// Which agents may alert the person: every agent, or only their own threads and bots ("Only my agents"). A typed reading
// of the one setting the paired computer keeps (HostNotificationSettings.agentScope), which iOS, Android and the host's
// pushes already follow. There is no second setting to keep in step.
import type { BotProfile, HostNotificationSettings, ThreadCard } from "@goat2/contracts-rs";

export type AgentAlertScope = "all" | "owned_only";

export const AGENT_ALERT_SCOPES: readonly AgentAlertScope[] = ["all", "owned_only"];

export function isAgentAlertScope(value: unknown): value is AgentAlertScope {
  return value === "all" || value === "owned_only";
}

/** Absent (an older host) or a value this client does not know reads as every agent, the host's own default. */
export function agentAlertScopeOf(settings: Pick<HostNotificationSettings, "agentScope"> | null | undefined): AgentAlertScope {
  return settings?.agentScope === "owned_agents_only" ? "owned_only" : "all";
}

/** The settings with this scope, every other field as it was. */
export function withAgentAlertScope(settings: HostNotificationSettings, scope: AgentAlertScope): HostNotificationSettings {
  return { ...settings, agentScope: scope === "owned_only" ? "owned_agents_only" : "all_agents" };
}

/** Channel threads (Slack, Discord, Telegram) and guest sidecar threads: other people write there
 * (crates/goat2-contracts/src/bot_channels.rs). */
const CHANNEL_THREAD = /^thr_(slack|discord|telegram|sidecar)_/;

/**
 * Whether a local thread and everything it came from is the person's own: no channel thread, no other machine, no
 * archived or shared bot (crates/goat2-host-ports/src/push/doorbell.rs owned_lineage). Anything missing says no.
 */
export function ownedAlertLineage(id: string, cards: Readonly<Record<string, ThreadCard>>, bots: Readonly<Record<string, BotProfile>>): boolean {
  const pending = [id];
  const seen = new Set<string>();
  while (pending.length) {
    const current = pending.pop();
    if (current === undefined) return false;
    if (seen.has(current)) continue;
    seen.add(current);
    if (seen.size > 1024 || CHANNEL_THREAD.test(current)) return false;
    const card = cards[current];
    if (!card || card.machine || (card.launchedBy && card.launchedBy.environmentId !== null)) return false;
    const bot = card.botId != null ? bots[card.botId] : Object.values(bots).find((b) => b.sessionThreadId === current || b.chatTabs?.some((tab) => tab.threadId === current));
    if (bot ? (bot.trustOrigin !== undefined && bot.trustOrigin !== "local_owner") || bot.archivedAt != null : card.botId != null || card.kind === "bot") return false;
    if (card.parent) pending.push(card.parent.threadId);
    if (card.launchedBy) pending.push(card.launchedBy.threadId);
    if (card.sideChatOf != null) pending.push(card.sideChatOf);
    if (card.forkedFrom) pending.push(card.forkedFrom.threadId);
  }
  return true;
}
