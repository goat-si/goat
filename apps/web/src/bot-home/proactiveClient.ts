// Shared typed Proactive Bot command runner and formatting helpers for apps/web.
import type {
  ProactiveAction,
  ProactiveActionResult,
  ProactiveAuditOutcome,
  ProactiveBotSettings,
  ProactiveSourceKind,
} from "@goat2/contracts-rs";
import { buildProactiveActionFrame, DEFAULT_PROACTIVE_BOT_SETTINGS, newId } from "@goat2/client";
import type { HostClient } from "../host/client.ts";

export interface ProactiveActionAnswer {
  readonly ok: boolean;
  readonly result?: ProactiveActionResult;
  readonly errorMessage?: string;
}

export async function runProactiveAction(
  client: Pick<HostClient, "command">,
  action: ProactiveAction,
): Promise<ProactiveActionAnswer> {
  const clientRequestId = newId();
  const frame = buildProactiveActionFrame(newId(), clientRequestId, action);
  const res = await client.command(
    { type: frame.type, action: frame.action },
    frame.clientRequestId,
  );
  if (!res.ok) {
    return {
      ok: false,
      ...(res.error?.message ? { errorMessage: res.error.message } : {}),
    };
  }
  return {
    ok: true,
    ...(res.value?.proactive ? { result: res.value.proactive } : {}),
  };
}

export function normalizeProactiveSettings(
  settings: ProactiveBotSettings | undefined | null,
): ProactiveBotSettings {
  if (!settings) return DEFAULT_PROACTIVE_BOT_SETTINGS;
  return {
    ...DEFAULT_PROACTIVE_BOT_SETTINGS,
    ...settings,
    sources: {
      ...DEFAULT_PROACTIVE_BOT_SETTINGS.sources,
      ...settings.sources,
    },
  };
}

export function proactiveSourceLabelKey(
  kind: ProactiveSourceKind,
):
  | "botHome.proactive.source.github"
  | "botHome.proactive.source.threads"
  | "botHome.proactive.source.slack"
  | "botHome.proactive.source.discord" {
  switch (kind) {
    case "github":
      return "botHome.proactive.source.github";
    case "threads":
      return "botHome.proactive.source.threads";
    case "slack":
      return "botHome.proactive.source.slack";
    case "discord":
      return "botHome.proactive.source.discord";
  }
}

export function proactiveOutcomeLabelKey(
  outcome: ProactiveAuditOutcome,
):
  | "settings.bot.proactive.outcome.surfaced"
  | "settings.bot.proactive.outcome.nothingToDo"
  | "settings.bot.proactive.outcome.deferredQuietHours"
  | "settings.bot.proactive.outcome.paused"
  | "settings.bot.proactive.outcome.budgetPaused"
  | "settings.bot.proactive.outcome.missedBeyondGrace"
  | "settings.bot.proactive.outcome.poolNotPrimary"
  | "settings.bot.proactive.outcome.conflictSkipped"
  | "settings.bot.proactive.outcome.error" {
  switch (outcome) {
    case "surfaced":
      return "settings.bot.proactive.outcome.surfaced";
    case "nothing_to_do":
      return "settings.bot.proactive.outcome.nothingToDo";
    case "deferred_quiet_hours":
      return "settings.bot.proactive.outcome.deferredQuietHours";
    case "paused":
      return "settings.bot.proactive.outcome.paused";
    case "budget_paused":
      return "settings.bot.proactive.outcome.budgetPaused";
    case "missed_beyond_grace":
      return "settings.bot.proactive.outcome.missedBeyondGrace";
    case "pool_not_primary":
      return "settings.bot.proactive.outcome.poolNotPrimary";
    case "conflict_skipped":
      return "settings.bot.proactive.outcome.conflictSkipped";
    case "error":
      return "settings.bot.proactive.outcome.error";
  }
}

export function formatProactiveTimestamp(ms: number): string {
  try {
    return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  } catch {
    return "";
  }
}

export function formatProactiveDateTime(ms: number): string {
  try {
    return new Date(ms).toLocaleString([], {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return "";
  }
}

export function parseCsvTokens(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[\s,]+/u)) {
    const trimmed = part.trim();
    if (trimmed.length > 0 && !seen.has(trimmed)) {
      seen.add(trimmed);
      out.push(trimmed);
    }
  }
  return out;
}
