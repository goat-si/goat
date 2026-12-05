/** Settings pages the bot's home opens over the chat; Back returns to the same bot. */
export type MobileBotSettingsPage =
  | "SettingsEnvironments"
  | "SettingsEnvironmentNew"
  | "SettingsGoatBot"
  | "SettingsChannels";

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
}): ReadonlyArray<MobileBotSuggestion> {
  const { botName, hidden } = input;
  if (hidden === null) return [];
  const all: Array<MobileBotSuggestion | null> = [
    input.canPair && input.computers !== null && input.computers <= 1
      ? {
          id: "pair-computer",
          title: "Add another computer",
          body: `Pair a computer so ${botName} can run work there. You'll scan a code shown on that computer.`,
          action: "Pair a computer",
        }
      : null,
    input.canDraftRoutine && input.routines === 0
      ? {
          id: "new-routine",
          title: "Set up a routine",
          body: `Ask ${botName} to do something on a schedule. The request waits in your message box until you send it.`,
          action: "Start in chat",
        }
      : null,
    input.canCustomize
      ? {
          id: "customize",
          title: `Customize ${botName}`,
          body: input.member
            ? "Change its name, look and instructions."
            : "Change its profile, home computer and alerts.",
          action: input.member ? "Edit bot" : "Open settings",
        }
      : null,
  ];
  return all
    .filter((item): item is MobileBotSuggestion => item !== null && !hidden.has(item.id))
    .slice(0, MOBILE_BOT_SUGGESTIONS_MAX);
}
