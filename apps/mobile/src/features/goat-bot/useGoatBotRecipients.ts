import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import type { GoatBotMention } from "@goat2/client-runtime/goatBot";
import { useCallback, useMemo } from "react";

import type { DraftComposerAttachment } from "../../lib/composerImages";
import { selectBotTriggerTargets } from "./goatBotAtTag";

/**
 * The bot chat's `@` bot tag targets on this chat's machine and the send adapter:
 * tagging `@<bot>` keeps the message in the current chat and forwards structured `mentionedBots`
 * so the host resolves each tagged bot's session thread into `<goat_context>`.
 */
export function useGoatBotRecipients(input: {
  readonly rosterBots: ReadonlyArray<BotProfile>;
  readonly currentBotId: string;
  /** The chat's machine; null while unknown (every roster bot is offered, the host still decides). */
  readonly environmentId: EnvironmentId | null;
  readonly send: (
    text: string,
    attachments: ReadonlyArray<DraftComposerAttachment>,
    mentionedBots?: ReadonlyArray<GoatBotMention>,
  ) => boolean;
}) {
  const { rosterBots, currentBotId, environmentId, send } = input;
  const machineBots = useMemo(
    () =>
      environmentId === null
        ? rosterBots
        : rosterBots.filter((bot) => bot.environmentId === environmentId),
    [rosterBots, environmentId],
  );
  const triggerBots = useMemo(
    () => selectBotTriggerTargets(machineBots, currentBotId),
    [machineBots, currentBotId],
  );
  const sendMessage = useCallback(
    (
      text: string,
      attachments: ReadonlyArray<DraftComposerAttachment>,
      mentionedBots?: ReadonlyArray<GoatBotMention>,
    ) => {
      if (mentionedBots === undefined || mentionedBots.length === 0) return send(text, attachments);
      return send(text, attachments, mentionedBots);
    },
    [send],
  );
  return { triggerBots, sendMessage };
}
