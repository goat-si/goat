import type { SafeGTFn } from "../../i18n/safeGT";

/** Settings pages the bot's home opens over the chat; Back returns to the same bot. */
export type MobileBotSettingsPage =
  | "SettingsEnvironments"
  | "SettingsEnvironmentNew"
  | "SettingsGoatBot"
  | "SettingsChannels"
  | "SettingsScheduledTasks";

/**
 * Route params for a page Home opens. Pairing from Home always adds a computer: without an intent the pairing
 * screen treats a phone with one saved machine as Change machine and offers removing it after the new one connects.
 */
export function mobileBotSettingsParams(page: MobileBotSettingsPage) {
  return page === "SettingsEnvironmentNew" ? { intent: "add-server" as const } : undefined;
}

export type MobileBotSuggestionId = "pair-computer" | "new-routine" | "customize";

export interface MobileBotSuggestion {
  readonly id: MobileBotSuggestionId;
  readonly title: string;
  readonly body: string;
  /** What the button does, in words; it only starts the step, it never claims to finish it. */
  readonly action: string;
}

/** Home suggests at most this many next steps at once. */
export const MOBILE_BOT_SUGGESTIONS_MAX = 2;

/**
 * The next steps Home suggests, most useful first, at most two. Each is offered only when its data
 * is known and its button leads somewhere real: pairing in Settings, a routine request drafted in
 * the chat, or this bot's own settings. Nothing is suggested until the hidden list has been read.
 */
export function mobileBotSuggestions(input: {
  readonly botName: string;
  readonly member: boolean;
  /** Computers listed for this bot; null while unknown. */
  readonly computers: number | null;
  readonly canPair: boolean;
  /** This bot's routines; null while unknown or unreadable. */
  readonly routines: number | null;
  readonly canDraftRoutine: boolean;
  readonly canCustomize: boolean;
  readonly hidden: ReadonlySet<MobileBotSuggestionId> | null;
}, gt: SafeGTFn): ReadonlyArray<MobileBotSuggestion> {
  const { botName, hidden } = input;
  if (hidden === null) return [];
  const all: Array<MobileBotSuggestion | null> = [
    input.canPair && input.computers !== null && input.computers <= 1
      ? {
          id: "pair-computer",
          title: gt("Add another computer"),
          body: gt(
            "Pair a computer so {botName} can run work there. You'll scan a code shown on that computer.",
            { botName },
          ),
          action: gt("Pair a computer"),
        }
      : null,
    input.canDraftRoutine && input.routines === 0
      ? {
          id: "new-routine",
          title: gt("Set up a routine", { $context: "botStarter.routineLabel" }),
          body: gt(
            "Ask {botName} to do something on a schedule. The request waits in your message box until you send it.",
            { botName },
          ),
          action: gt("Start in chat"),
        }
      : null,
    input.canCustomize
      ? {
          id: "customize",
          title: gt("Customize {botName}", { botName }),
          body: input.member
            ? gt("Change its name, look and instructions.")
            : gt("Change its profile, home computer and alerts."),
          action: input.member ? gt("Edit bot") : gt("Open settings"),
        }
      : null,
  ];
  return all
    .filter((item): item is MobileBotSuggestion => item !== null && !hidden.has(item.id))
    .slice(0, MOBILE_BOT_SUGGESTIONS_MAX);
}
