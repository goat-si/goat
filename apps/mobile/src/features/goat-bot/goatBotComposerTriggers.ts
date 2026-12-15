import type {
  EnvironmentId,
  ServerProviderSkill,
  ServerProviderSlashCommand,
  ThreadId,
} from "@goat2/contracts";
import {
  dedupeProviderSkillsByName,
  isProviderSkillUserInvocable,
} from "@goat2/client/provider-skills";
import type { ComposerTrigger } from "@goat2/client/composer-trigger";
import { formatThreadLink } from "@goat2/shared/threadLinks";
import { USAGE_LIMITS_COMMAND } from "@goat2/shared/usageLimits";

import {
  detectMobileComposerTrigger,
  replaceTriggerRangeCleanly,
  scoreMobileCandidateText,
} from "../threads/composerTriggerParity";
import { buildMobileSkillSearchFields } from "../threads/mobileCrossHarnessSkills";
import { formatGoatBotAtHandle } from "./goatBotAtTag";

/**
 * The bot chat's `$`, `@` and `/` suggestions. They reuse the coding composer's trigger detection
 * and scoring, but a bot message carries text alone, so every pick becomes text the bot can read:
 * `$skill`, a `goat-thread://` link, `@machine` or `/command`. Commands that change a coding
 * thread's own state (plan mode, fork, side chat, status, usage, compaction) have no meaning here
 * and are left out; anything typed by hand still goes to the bot as written.
 */

/** Rows the tray shows at most, so it stays a compact strip above the box. */
export const GOAT_BOT_SUGGESTION_LIMIT = 6;

export interface GoatBotTriggerThread {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly title: string;
  readonly updatedAt: string;
  /** Pre-parsed epoch ms for updatedAt, when available, to avoid re-parsing ISO dates on every keystroke. */
  readonly updatedAtMs?: number;
  /** The machine holding it when it is not the bot's own; null on the bot's machine. */
  readonly machine: string | null;
}

export interface GoatBotTriggerMachine {
  readonly environmentId: EnvironmentId;
  readonly label: string;
}

export interface GoatBotTriggerBot {
  readonly botId: string;
  readonly name: string;
  readonly role?: "main" | "member" | undefined;
  readonly avatar?: string | null | undefined;
  readonly color?: string | null | undefined;
  readonly avatarSessionThreadId?: string | null | undefined;
  readonly avatarImageUrl?: string | null | undefined;
  readonly avatarCrop?: string | null | undefined;
  readonly purpose?: string | null | undefined;
}

export interface GoatBotTriggerSources {
  readonly skills: ReadonlyArray<ServerProviderSkill>;
  readonly threads: ReadonlyArray<GoatBotTriggerThread>;
  /** True when `threads` is already sorted newest-first, avoiding an O(N log N) re-sort on every keystroke. */
  readonly threadsSortedByRecency?: boolean;
  readonly machines: ReadonlyArray<GoatBotTriggerMachine>;
  /** Active bots reachable for `@` bot tagging (optional for backward-compatible callers/tests). */
  readonly bots?: ReadonlyArray<GoatBotTriggerBot> | undefined;
  /** The bot model's own slash commands, offered only at the start of a message. */
  readonly providerCommands: ReadonlyArray<ServerProviderSlashCommand>;
}

export type GoatBotSuggestion = {
  readonly id: string;
  readonly kind: "bot" | "skill" | "thread" | "machine" | "command";
  readonly label: string;
  readonly description: string;
  readonly botId?: string | undefined;
  readonly bot?: GoatBotTriggerBot | undefined;
} & (
  | { readonly insert: string; readonly action?: undefined }
  /** Runs on the phone and leaves no text behind. */
  | { readonly insert?: undefined; readonly action: "model" | "clear" }
);

export type GoatBotTrigger = Pick<ComposerTrigger, "query" | "rangeStart" | "rangeEnd"> & {
  readonly kind: "skill" | "path" | "slash-command";
};

/** The trigger at the caret, or null. A bot has no project, so `#` pull requests never open. */
export function detectGoatBotTrigger(text: string, cursor: number): GoatBotTrigger | null {
  const trigger = detectMobileComposerTrigger(text, cursor);
  if (trigger === null || trigger.kind === "pull-request") return null;
  return { kind: trigger.kind, query: trigger.query, rangeStart: trigger.rangeStart, rangeEnd: trigger.rangeEnd };
}

// Thread and provider commands that only make sense inside a coding thread, or that GOAT intercepts
// there to open a sheet the bot chat does not have.
const CODING_ONLY_COMMANDS = new Set([
  "plan",
  "default",
  "fork",
  "side",
  "status",
  "compact",
  USAGE_LIMITS_COMMAND.name.toLowerCase(),
]);

function skillSuggestion(skill: ServerProviderSkill): GoatBotSuggestion {
  return {
    id: `skill:${skill.name}`,
    kind: "skill",
    label: `$${skill.name}`,
    description: skill.shortDescription ?? skill.description ?? "",
    insert: `$${skill.name}`,
  };
}

function rankSkills(
  skills: ReadonlyArray<ServerProviderSkill>,
  query: string,
  options: { readonly namesOnly?: boolean } = {},
) {
  const usable = dedupeProviderSkillsByName(skills.filter(isProviderSkillUserInvocable));
  return usable
    .flatMap((skill, order) => {
      const fields = buildMobileSkillSearchFields(skill);
      const score = scoreMobileCandidateText(
        query,
        options.namesOnly ? { primary: fields.primary, aliases: fields.aliases } : fields,
      );
      return score === null ? [] : [{ skill, score, order }];
    })
    .sort((left, right) => right.score - left.score || left.order - right.order)
    .map(({ skill }) => skillSuggestion(skill));
}

function threadSuggestion(thread: GoatBotTriggerThread): GoatBotSuggestion {
  const title = thread.title.trim() || String(thread.threadId);
  const link = formatThreadLink(String(thread.threadId), title);
  return {
    id: `thread:${thread.environmentId}:${thread.threadId}`,
    kind: "thread",
    label: title,
    description: thread.machine === null ? "Thread" : `Thread · ${thread.machine}`,
    // Another machine's thread id resolves only there, so the bot is told where it lives.
    insert: thread.machine === null ? link : `${link} (on ${thread.machine})`,
  };
}

function botSuggestion(bot: GoatBotTriggerBot): GoatBotSuggestion {
  const handle = formatGoatBotAtHandle(bot.name, bot.botId);
  const purpose = bot.purpose?.trim();
  return {
    id: `bot:${bot.botId}`,
    kind: "bot",
    botId: bot.botId,
    bot,
    label: `@${handle}`,
    description: purpose && purpose.length > 0 ? purpose : bot.name.trim() || "Bot",
    insert: `@${handle}`,
  };
}

function machineSuggestion(machine: GoatBotTriggerMachine): GoatBotSuggestion {
  return {
    id: `machine:${machine.environmentId}`,
    kind: "machine",
    label: machine.label,
    description: "Machine",
    insert: `@${machine.label.trim().replace(/\s+/g, "-")}`,
  };
}

function threadUpdatedAtMs(thread: GoatBotTriggerThread): number {
  return thread.updatedAtMs ?? (Date.parse(thread.updatedAt) || 0);
}

function mentionSuggestions(sources: GoatBotTriggerSources, rawQuery: string) {
  const query = rawQuery.trim();
  const bots = sources.bots ?? [];
  // Once a bot mention token like `@셔플 ` or `@셔플 요약` already has a confirmed `@handle`
  // followed by whitespace, stop re-offering `@` suggestions for that completed mention.
  const firstSpace = rawQuery.indexOf(" ");
  if (firstSpace > 0 && bots.length > 0) {
    const leading = rawQuery.slice(0, firstSpace).normalize("NFC").toLowerCase();
    if (
      bots.some((bot) => {
        const handle = formatGoatBotAtHandle(bot.name, bot.botId).normalize("NFC").toLowerCase();
        return handle === leading || bot.name.normalize("NFC").trim().toLowerCase() === leading;
      })
    ) {
      return [];
    }
  }
  const byRecency = sources.threadsSortedByRecency
    ? sources.threads
    : sources.threads
        .map((thread, index) => ({ thread, updatedAtMs: threadUpdatedAtMs(thread), index }))
        .sort((left, right) => right.updatedAtMs - left.updatedAtMs || left.index - right.index)
        .map(({ thread }) => thread);
  if (query.length === 0) {
    // A bare `@`: up to 3 bots first (other bots precede current), then up to 2 machines, then recent threads.
    return [
      ...bots.slice(0, 3).map(botSuggestion),
      ...sources.machines.slice(0, 2).map(machineSuggestion),
      ...byRecency.map(threadSuggestion),
    ];
  }
  const scored = [
    ...bots.flatMap((bot, order) => {
      const handle = formatGoatBotAtHandle(bot.name, bot.botId);
      const score = scoreMobileCandidateText(query, {
        primary: bot.name,
        aliases: handle !== bot.name ? [handle] : [],
        secondary: bot.purpose ? [{ text: bot.purpose, weight: 0.5 }] : [],
      });
      return score === null ? [] : [{ item: botSuggestion(bot), score, tier: 0, order }];
    }),
    ...sources.machines.flatMap((machine, order) => {
      const score = scoreMobileCandidateText(query, { primary: machine.label });
      return score === null ? [] : [{ item: machineSuggestion(machine), score, tier: 1, order }];
    }),
    ...byRecency.flatMap((thread, order) => {
      const score = scoreMobileCandidateText(query, {
        primary: thread.title,
        secondary: [{ text: String(thread.threadId), weight: 0.5 }],
      });
      return score === null ? [] : [{ item: threadSuggestion(thread), score, tier: 2, order }];
    }),
  ];
  return scored
    .sort(
      (left, right) =>
        right.score - left.score || left.tier - right.tier || left.order - right.order,
    )
    .map(({ item }) => item);
}

function commandSuggestions(
  sources: GoatBotTriggerSources,
  trigger: GoatBotTrigger,
  options: { readonly canOpenModel: boolean; readonly canClear?: boolean | undefined },
) {
  const query = trigger.query.replace(/^\/+/, "");
  const commands: Array<{ readonly item: GoatBotSuggestion; readonly name: string }> = [];
  if (options.canClear && trigger.rangeStart === 0) {
    commands.push({
      name: "clear",
      item: {
        id: "command:clear",
        kind: "command",
        label: "/clear",
        description: "Clear context and start a fresh session",
        action: "clear",
      },
    });
  }
  if (options.canOpenModel) {
    commands.push({
      name: "model",
      item: {
        id: "command:model",
        kind: "command",
        label: "/model",
        description: "Switch the bot's model",
        action: "model",
      },
    });
  }
  // Providers expand their commands only at the start of a message.
  if (trigger.rangeStart === 0) {
    const skillNames = new Set(sources.skills.map((skill) => skill.name.trim().toLowerCase()));
    for (const command of sources.providerCommands) {
      const name = command.name.trim();
      const key = name.toLowerCase();
      if (CODING_ONLY_COMMANDS.has(key) || skillNames.has(key)) continue;
      if (commands.some((entry) => entry.name === key)) continue;
      commands.push({
        name: key,
        item: {
          id: `command:${name}`,
          kind: "command",
          label: `/${name}`,
          description: command.description ?? "",
          insert: `/${name}`,
        },
      });
    }
  }
  const matched = commands
    .flatMap((entry, order) => {
      // Names only: an unknown command must close the tray, not match a description's prose.
      const score = scoreMobileCandidateText(query, { primary: entry.name });
      return score === null ? [] : [{ item: entry.item, score, order }];
    })
    .sort((left, right) => right.score - left.score || left.order - right.order)
    .map(({ item }) => item);
  // Skills whose name matches follow the commands, inserted the way a bot reads them: `$name`.
  // Descriptions are not searched here, so an unknown command closes the tray instead of matching prose.
  return query.length === 0
    ? matched
    : [...matched, ...rankSkills(sources.skills, query, { namesOnly: true })];
}

/** What the tray lists for a trigger, best first; empty when nothing matches. */
export function goatBotSuggestions(
  trigger: GoatBotTrigger | null,
  sources: GoatBotTriggerSources,
  options: { readonly canOpenModel: boolean; readonly canClear?: boolean | undefined },
): ReadonlyArray<GoatBotSuggestion> {
  if (trigger === null) return [];
  const all =
    trigger.kind === "skill"
      ? rankSkills(sources.skills, trigger.query)
      : trigger.kind === "path"
        ? mentionSuggestions(sources, trigger.query)
        : commandSuggestions(sources, trigger, options);
  return all.slice(0, GOAT_BOT_SUGGESTION_LIMIT);
}

/** The text after a pick, with the caret after what was inserted (or where the trigger was). */
export function applyGoatBotSuggestion(
  text: string,
  trigger: GoatBotTrigger,
  suggestion: GoatBotSuggestion,
): { readonly text: string; readonly cursor: number } {
  if (suggestion.insert === undefined) {
    return replaceTriggerRangeCleanly(text, trigger.rangeStart, trigger.rangeEnd, "", {
      appendSpace: false,
      swallowTrailingSpace: true,
    });
  }
  return replaceTriggerRangeCleanly(text, trigger.rangeStart, trigger.rangeEnd, suggestion.insert, {
    appendSpace: true,
  });
}

/** Where the caret most likely sits after an edit: the end of the changed span. */
export function goatBotCaretAfterEdit(previous: string, next: string): number {
  let start = 0;
  while (start < previous.length && start < next.length && previous[start] === next[start]) {
    start += 1;
  }
  let fromEnd = 0;
  while (
    fromEnd < previous.length - start &&
    fromEnd < next.length - start &&
    previous[previous.length - 1 - fromEnd] === next[next.length - 1 - fromEnd]
  ) {
    fromEnd += 1;
  }
  return next.length - fromEnd;
}
