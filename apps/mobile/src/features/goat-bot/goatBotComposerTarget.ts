import { formatGoatBotAtHandle } from "./goatBotAtTag";
import type { GoatBotTriggerBot, GoatBotTriggerMachine } from "./goatBotComposerTriggers";

/**
 * Who a bot chat message goes to when it is not the chat's own bot (owner decision 2026-12-13): picked with `@` in the
 * composer, shown above the box as "To <bot>", and sent as `targetBotId` so the host delivers it to that bot's chat
 * (crates/goat2-host-core/src/core/commands/bot_target.rs). The message itself carries no `@` or bot logo.
 */
export interface GoatBotComposerTarget {
  readonly botId: string;
  readonly name: string;
}

/** A leading `@handle` typed by hand, read at Send. */
export type GoatBotTypedAddress =
  /** No leading handle, the chat's own bot, or a machine (`@Mac-Studio` from the `@` list): sent as written. */
  | { readonly kind: "none" }
  /** Another active bot: the message goes to it, without the handle. */
  | { readonly kind: "bot"; readonly target: GoatBotComposerTarget; readonly text: string }
  /** A handle no active bot or machine answers to: nothing is sent, the box says so. */
  | { readonly kind: "unknown"; readonly handle: string };

const LEADING_HANDLE = /^@([\p{L}\p{N}_-]+)(?=[\s,:]|$)/u;

const mentionKey = (value: string) => value.normalize("NFC").trim().replace(/^@+/, "").toLowerCase();

function answersTo(bot: GoatBotTriggerBot, key: string): boolean {
  return (
    mentionKey(formatGoatBotAtHandle(bot.name, bot.botId)) === key ||
    mentionKey(bot.name) === key ||
    mentionKey(bot.botId) === key
  );
}

/** The bot a typed leading `@handle` addresses, so a hand-typed `@셔플 …` reaches 셔플 and never the current bot. */
export function readTypedBotAddress(
  text: string,
  bots: ReadonlyArray<GoatBotTriggerBot>,
  currentBotId: string,
  machines: ReadonlyArray<GoatBotTriggerMachine> = [],
): GoatBotTypedAddress {
  const trimmed = text.trimStart();
  const match = LEADING_HANDLE.exec(trimmed);
  const handle = match?.[1];
  if (match === null || handle === undefined) return { kind: "none" };
  const key = mentionKey(handle);
  const bot = bots.find((candidate) => answersTo(candidate, key));
  if (bot !== undefined) {
    if (bot.botId === currentBotId) return { kind: "none" };
    const rest = trimmed.slice(match[0].length).replace(/^[\s,:]+/, "");
    return { kind: "bot", target: { botId: bot.botId, name: bot.name.trim() || bot.botId }, text: rest };
  }
  if (machines.some((machine) => mentionKey(machine.label.trim().replace(/\s+/g, "-")) === key)) {
    return { kind: "none" };
  }
  return { kind: "unknown", handle: `@${handle}` };
}

/** The target a `@` pick sets: none for the chat's own bot (the default), the picked bot otherwise. */
export function pickComposerTarget(
  botId: string,
  bots: ReadonlyArray<GoatBotTriggerBot>,
  currentBotId: string,
): GoatBotComposerTarget | null {
  if (botId === currentBotId) return null;
  const bot = bots.find((candidate) => candidate.botId === botId);
  return bot === undefined ? null : { botId: bot.botId, name: bot.name.trim() || bot.botId };
}
