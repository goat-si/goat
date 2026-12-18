import { useMemo } from "react";
import { decodeRemoteMachineThreadId } from "@goat2/client";
import { couldBeBotNoReplyPlaceholderPrefix, isBotNoReplyPlaceholder } from "@goat2/client/bot-notify-dedup";
import { botInputNotice } from "@goat2/client/bot-input-notice";
import * as DateTime from "effect/DateTime";
import { useAtomValue } from "@effect/atom-react";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  buildGoatBotTimeline,
  goatBotConversationPreview,
  goatBotItemReaders,
} from "@goat2/client-runtime/goatBot";
import { channelEnvironment } from "../../state/channels";
import { useThreadShell } from "../../state/entities";
import { environmentPresentations } from "../../state/presentation";
import { useEnvironmentQuery } from "../../state/query";
import {
  filterMobileBotTurnItems,
  isHiddenInMobileBotChat,
  isSuppressedMobileAssistantMessage,
} from "../../lib/mobileInternalTurnNotice";
import { useThreadVisibleTurnItems } from "../../state/use-thread-detail";
import type { ExpectedPoolOwner } from "./mobilePoolOwner";
import { useComputerReadable, useKeptPerComputer } from "./useKeptPerComputer";

/**
 * A bot conversation's newest message and whether it is unread; null reads nothing. A thread keeps
 * its messages after access is refused, and the saved bot still names a removed computer, so none
 * shows once this phone may no longer read that computer.
 */
export function useMobileBotPreview(
  botRef: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId } | null,
  pooled = false,
  owner?: ExpectedPoolOwner,
) {
  const ref = useMemo(
    () => botRef ? scopeThreadRef(botRef.environmentId, botRef.threadId) : null,
    [botRef],
  );
  const presentation = useAtomValue(environmentPresentations.presentationsAtom).get(
    botRef?.environmentId ?? ("" as EnvironmentId),
  );
  const capabilities = presentation?.serverConfig?.environment.capabilities;
  const connected = presentation?.connection.phase === "connected";
  // The bot list the roster reads, read here too: the roster can show another computer, and a
  // refusal of this one must stay known once it goes offline.
  // A pooled preview is already gated by the owner-scoped roster, even when
  // the phone is paired directly to the Hub and the thread ID looks local.
  const localId = !pooled && botRef && !decodeRemoteMachineThreadId(botRef.threadId)
    ? botRef.environmentId
    : null;
  const enabled = connected && capabilities?.goatBotProfiles === true;
  const members = capabilities?.goatBotMembers === true;
  const listAtom = useMemo(
    () => localId !== null && enabled
      ? channelEnvironment.listBots({
          environmentId: localId,
          input: members ? { includeDeleted: true } : {},
        })
      : null,
    [localId, enabled, members],
  );
  const list = useEnvironmentQuery(listAtom);
  useKeptPerComputer("bots", localId, list, !connected);
  const readable = useComputerReadable(botRef?.environmentId ?? null, false, owner);
  const shell = useThreadShell(ref);
  const items = useThreadVisibleTurnItems({
    environmentId: botRef?.environmentId ?? null,
    threadId: botRef?.threadId ?? null,
  });
  const visited = shell?.lastVisitedAt;
  return useMemo(() => {
    if (!readable) return null;
    const rows = buildGoatBotTimeline({
      visibleTurnItems: previewItems(filterMobileBotTurnItems(items)),
      pendingInputs: [],
      readers: goatBotItemReaders,
      taskId: null,
      answerReferences: true,
    });
    return goatBotConversationPreview({ rows, lastVisitedAt: visited, active: false });
  }, [items, readable, visited]);
}

type Items = ReturnType<typeof useThreadVisibleTurnItems>;

// For plain conversations, only the newest visible message sets the excerpt and only
// the newest reply can make it unread. The normal builder still handles quotes and files.
// Tasks, artifacts and channel questions need the full ordering and revision history.
function previewItems(items: Items): Items {
  if (items.length <= 2) return items;
  let newest = -1;
  let reply = -1;
  let newestAt = -Infinity;
  let replyAt = -Infinity;
  for (let i = 0; i < items.length; i++) {
    const { item } = items[i]!;
    if (item.type === "notification" || item.type === "dynamic_tool") return items;
    if (item.type !== "user_message" && item.type !== "assistant_message") continue;
    if (item.channel !== undefined) return items;
    if (item.type === "user_message") {
      if (botInputNotice(item) || isHiddenInMobileBotChat(item) || (!item.text.trim() && item.attachments.length === 0)) continue;
    } else if (
      !item.text.trim() ||
      (item.streaming
        ? couldBeBotNoReplyPlaceholderPrefix(item.text)
        : isBotNoReplyPlaceholder(item.text)) ||
      isSuppressedMobileAssistantMessage(item.text, item.streaming)
    ) continue;
    const at = DateTime.toEpochMillis(item.startedAt ?? item.updatedAt);
    if (at >= newestAt) {
      newestAt = at;
      newest = i;
    }
    if (item.type === "assistant_message" && at >= replyAt) {
      replyAt = at;
      reply = i;
    }
  }
  if (newest < 0) return [];
  if (reply < 0 || newest === reply) return [items[newest]!];
  return [items[Math.min(reply, newest)]!, items[Math.max(reply, newest)]!];
}
