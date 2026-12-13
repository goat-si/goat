import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import type { GoatBotRouteTo } from "@goat2/client-runtime/goatBot";
import { useCallback, useMemo } from "react";

import type { DraftComposerAttachment } from "../../lib/composerImages";
import { selectBotTriggerTargets } from "./goatBotAtTag";
import type { GoatBotComposerTarget } from "./goatBotComposerTarget";

/**
 * The bot chat's `@` recipients and how a message addressed to one is sent (owner decision 2026-12-13): only bots on
 * the chat's own machine (the host routes among its own bots), the pending row in the addressed bot's chat, and that
 * chat opened once the message is queued so its reply is in view.
 */
export function useGoatBotRecipients(input: {
  readonly rosterBots: ReadonlyArray<BotProfile>;
  readonly currentBotId: string;
  /** The chat's machine; null while unknown (every roster bot is offered, the host still decides). */
  readonly environmentId: EnvironmentId | null;
  readonly send: (
    text: string,
    attachments: ReadonlyArray<DraftComposerAttachment>,
    routeTo?: GoatBotRouteTo,
  ) => boolean;
  /** Opens a bot's chat (useSelectWorkspaceDetail): the main bot without an id. */
  readonly selectDetail: (detail: {
    readonly name: "GoatBot";
    readonly params: { readonly botId?: BotProfile["botId"] };
  }) => void;
}) {
  const { rosterBots, currentBotId, environmentId, send, selectDetail } = input;
  const machineBots = useMemo(
    () =>
      environmentId === null ? rosterBots : rosterBots.filter((bot) => bot.environmentId === environmentId),
    [rosterBots, environmentId],
  );
  const triggerBots = useMemo(
    () => selectBotTriggerTargets(machineBots, currentBotId),
    [machineBots, currentBotId],
  );
  const sendMessage = useCallback(
    (text: string, attachments: ReadonlyArray<DraftComposerAttachment>, target?: GoatBotComposerTarget) => {
      if (target === undefined) return send(text, attachments);
      const bot = machineBots.find((candidate) => String(candidate.botId) === target.botId);
      if (bot === undefined) return false;
      return send(text, attachments, { botId: target.botId, threadId: String(bot.sessionThreadId) });
    },
    [send, machineBots],
  );
  const openRoutedChat = useCallback(
    (target: GoatBotComposerTarget) => {
      const bot = machineBots.find((candidate) => String(candidate.botId) === target.botId);
      if (bot === undefined) return;
      selectDetail({ name: "GoatBot", params: bot.role === "main" ? {} : { botId: bot.botId } });
    },
    [machineBots, selectDetail],
  );
  return { triggerBots, sendMessage, openRoutedChat };
}
