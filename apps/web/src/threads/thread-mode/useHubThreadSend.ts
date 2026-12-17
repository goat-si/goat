// #6208: a bot conversation opened in a thread view (Threads, a popout) sends under its Hub's fence, as Bot Home does
// (bot-home/poolMainBot.ts threadSendTarget).
import type { HostClient } from "../../host/client.ts";
import type { OutboxTarget } from "../../host/outbox.ts";
import type { ThreadCard } from "../../host/wire.ts";
import { poolMainReaderFor, sameSendTarget, threadSendTarget, usePoolMain } from "../../bot-home/poolMainBot.ts";
import { webT, type WebLocale } from "../../i18n/index.ts";

/** A non-bot thread watches no Hub roster (poolMainReaderFor gives it the inert reader). */
const NO_POOL_CLIENT = {};

export function useHubThreadSend(client: HostClient, card: ThreadCard | null, setError: (message: string) => void, locale: WebLocale) {
  // Only a bot card watches the Hub roster, here too because a popout has no Bot Home that already watches it.
  usePoolMain(card?.kind === "bot" ? client : NO_POOL_CLIENT);
  const refuse = () => {
    setError(webT("composer.hubBotUnavailable", undefined, locale));
    poolMainReaderFor(client).refresh();
  };
  return {
    /** Where a send to this thread goes now; null (the reason shown, the roster read again) while the Hub's current
     * roster does not hold this bot conversation. */
    resolve(target: ThreadCard): OutboxTarget | null {
      const resolved = threadSendTarget(client, target);
      if (!resolved) refuse();
      return resolved;
    },
    /** A target pinned before an await, still the same Hub tuple now; null (the reason shown) when it moved meanwhile. */
    confirm(target: ThreadCard, pinned: OutboxTarget): OutboxTarget | null {
      const current = threadSendTarget(client, target);
      if (current && sameSendTarget(pinned, current)) return pinned;
      refuse();
      return null;
    },
  };
}
