import { type EnvironmentId, ThreadId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import {
  isSuppressedMobileAssistantMessage,
  sanitizeMobileAssistantText,
} from "../../lib/mobileInternalTurnNotice";
import { environmentThreadDetails } from "../../state/threads";
import { useFrameAtomValue } from "../../state/use-frame-atom-value";

const NO_REPLY_TEXT = Atom.make<string | null>(null).pipe(
  Atom.withLabel("mobile-goat-bot-reply-text:none"),
);

/**
 * A streaming GOAT Bot reply's live text, read by its row alone: the chat's timeline is held through
 * that text (useGoatBotTimelineVisibleTurnItems). Null without a source thread, or once the thread
 * no longer holds the reply.
 */
export function useGoatBotReplyText(
  environmentId: EnvironmentId | null,
  threadId: string | null,
  sourceThreadId: string | null,
  itemId: string,
): string | null {
  const raw = useFrameAtomValue(
    environmentId === null || threadId === null || sourceThreadId === null
      ? NO_REPLY_TEXT
      : environmentThreadDetails.assistantMessageTextAtom(
          { environmentId, threadId: ThreadId.make(threadId) },
          sourceThreadId,
          itemId,
        ),
  );
  if (raw === null) return null;
  if (isSuppressedMobileAssistantMessage(raw, true)) return "";
  return sanitizeMobileAssistantText(raw);
}
