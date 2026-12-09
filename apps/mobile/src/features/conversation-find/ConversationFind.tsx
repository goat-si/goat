import { ThreadId, type EnvironmentId, type MessageId } from "@goat/contracts";
import type { Goat2HistoryHit } from "@goat/client-runtime/goat2/history-search";
import { decodeRemoteMachineThreadId } from "@goat2/client";
import { useIsFocused, useNavigation } from "@react-navigation/native";
import { useMemo, useState } from "react";
import { View } from "react-native";

import { useSafeGT } from "../../i18n/safeGT";
import type { ThreadFeedEntry } from "../../lib/threadActivityTypes";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { requestThreadMessageJump } from "../threads/threadMessageJump";
import { selectWorkspaceDetail } from "../workspace/workspace-detail-selection";
import { ConversationFindBar, type ConversationFindOlder } from "./ConversationFindBar";
import { botFindEntries, threadFindEntries, type FindMatch } from "./conversationFindMatches";
import { openConversationFind, useConversationFindOpen } from "./conversationFindStore";
import { HistorySearchSheet } from "./HistorySearchSheet";
import { useConversationFindShortcut } from "./useConversationFindShortcut";
import { useHistorySearchClient } from "./useHistorySearchClient";

/** The find key of a bot chat; a thread's is its `scopedThreadKey`. */
export function botConversationFindKey(environmentId: string, threadId: string): string {
  return `bot:${environmentId}:${threadId}`;
}

/** Opens another thread at a history hit, with find open there on the same words (the web does the same). */
export type OpenHistoryThread = (environmentId: EnvironmentId, threadId: string) => void;

function openElsewhere(
  environmentId: EnvironmentId,
  hit: Goat2HistoryHit,
  query: string,
  openThread: OpenHistoryThread,
) {
  const key = scopedThreadKey(environmentId, ThreadId.make(hit.threadId));
  openConversationFind(key, query, hit.messageId ?? undefined);
  if (hit.messageId !== null) requestThreadMessageJump(key, hit.messageId as MessageId);
  openThread(environmentId, hit.threadId);
}

/**
 * Find in a thread: Cmd+F while the thread is on screen, the find bar over the feed while open, and W4-1 Search
 * history from it. Only the open state is read here, so typing in the bar never re-renders the thread screen.
 */
export function ThreadConversationFind(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
  readonly feed: ReadonlyArray<ThreadFeedEntry>;
  readonly top: number;
  readonly older: ConversationFindOlder | null;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const openThread: OpenHistoryThread = (environmentId, threadId) =>
    navigation.dispatch(
      selectWorkspaceDetail({ name: "Thread", params: { environmentId, threadId: ThreadId.make(threadId) } }),
    );
  const findKey = scopedThreadKey(props.environmentId, ThreadId.make(props.threadId));
  // A thread pushed over another screen (or the Bot chat) is the focused one; a covered thread passes Cmd+F on.
  useConversationFindShortcut(findKey, useIsFocused());
  const open = useConversationFindOpen(findKey);
  const [historyQuery, setHistoryQuery] = useState<string | null>(null);
  const client = useHistorySearchClient(props.environmentId);
  // W4-1 refuses This thread and Subtree for another machine's thread; the web hides the button there too.
  const historyClient = decodeRemoteMachineThreadId(props.threadId) === null ? client : null;
  return (
    <>
      {open ? (
        <View pointerEvents="box-none" style={{ position: "absolute", left: 0, right: 0, top: props.top, zIndex: 30 }}>
          <ThreadFindBar
            findKey={findKey}
            feed={props.feed}
            older={props.older}
            placeholder={gt("Find in thread")}
            onSearchHistory={historyClient ? setHistoryQuery : null}
          />
        </View>
      ) : null}
      {historyClient !== null && historyQuery !== null ? (
        <HistorySearchSheet
          client={historyClient}
          threadId={props.threadId}
          thisLabel={gt("This thread")}
          initialQuery={historyQuery}
          onClose={() => setHistoryQuery(null)}
          onOpenHit={(hit, query) => {
            setHistoryQuery(null);
            if (hit.threadId === props.threadId) {
              // The bar starts on the hit; the jump scrolls there, loading older history when it must.
              openConversationFind(findKey, query, hit.messageId ?? undefined);
              if (hit.messageId !== null) requestThreadMessageJump(findKey, hit.messageId as MessageId);
              return;
            }
            openElsewhere(props.environmentId, hit, query, openThread);
          }}
        />
      ) : null}
    </>
  );
}

function ThreadFindBar(props: {
  readonly findKey: string;
  readonly feed: ReadonlyArray<ThreadFeedEntry>;
  readonly older: ConversationFindOlder | null;
  readonly placeholder: string;
  readonly onSearchHistory: ((query: string) => void) | null;
}) {
  const { findKey, feed } = props;
  const entries = useMemo(() => threadFindEntries(feed), [feed]);
  // The feed scrolls to the message, loading older history and opening its fold when it must.
  const reveal = (match: FindMatch) => requestThreadMessageJump(findKey, match.entryId as MessageId);
  return (
    <ConversationFindBar
      findKey={findKey}
      entries={entries}
      placeholder={props.placeholder}
      onReveal={reveal}
      older={props.older}
      onSearchHistory={props.onSearchHistory}
    />
  );
}

type BotItem = {
  readonly kind: string;
  readonly id: string;
  readonly text?: unknown;
  /** The message id search hits name; `id` is the turn item's. */
  readonly messageId?: string;
};

/** The chat row of a history hit: hits name the message, rows are keyed by turn item. */
export function botRowIndexOfMessage(items: ReadonlyArray<BotItem>, messageId: string): number {
  return items.findIndex((item) => item.messageId === messageId);
}

/**
 * Find in a GOAT Bot chat: as in a thread, over the chat's rows; a match scrolls the chat list to its row.
 * Nothing until the chat's thread is known.
 */
export function BotConversationFind(props: {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: string | null;
  readonly items: ReadonlyArray<BotItem>;
  readonly onScreen: boolean;
  readonly top: number;
  readonly onRevealIndex: (index: number) => void;
  readonly openThread: OpenHistoryThread;
}) {
  if (props.environmentId === null || props.threadId === null) return null;
  return <BotChatFind {...props} environmentId={props.environmentId} threadId={props.threadId} />;
}

function BotChatFind(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
  readonly items: ReadonlyArray<BotItem>;
  readonly onScreen: boolean;
  readonly top: number;
  readonly onRevealIndex: (index: number) => void;
  readonly openThread: OpenHistoryThread;
}) {
  const gt = useSafeGT();
  const findKey = botConversationFindKey(props.environmentId, props.threadId);
  useConversationFindShortcut(findKey, props.onScreen);
  const open = useConversationFindOpen(findKey);
  const [historyQuery, setHistoryQuery] = useState<string | null>(null);
  const client = useHistorySearchClient(props.environmentId);
  const historyClient = decodeRemoteMachineThreadId(props.threadId) === null ? client : null;
  const revealRow = (index: number) => {
    if (index >= 0) props.onRevealIndex(index);
  };
  return (
    <>
      {open ? (
        <View pointerEvents="box-none" style={{ position: "absolute", left: 0, right: 0, top: props.top, zIndex: 30 }}>
          <BotFindBar
            findKey={findKey}
            items={props.items}
            placeholder={gt("Find in chat")}
            onReveal={(match) => revealRow(props.items.findIndex((item) => item.id === match.entryId))}
            onSearchHistory={historyClient ? setHistoryQuery : null}
          />
        </View>
      ) : null}
      {historyClient !== null && historyQuery !== null ? (
        <HistorySearchSheet
          client={historyClient}
          threadId={props.threadId}
          thisLabel={gt("This chat")}
          initialQuery={historyQuery}
          onClose={() => setHistoryQuery(null)}
          onOpenHit={(hit, query) => {
            setHistoryQuery(null);
            if (hit.threadId === props.threadId) {
              const index = hit.messageId === null ? -1 : botRowIndexOfMessage(props.items, hit.messageId);
              const row = props.items[index];
              // The bar starts on the hit's row (find entries are keyed by row id) and the list scrolls to it.
              openConversationFind(findKey, query, row?.id);
              revealRow(index);
              return;
            }
            openElsewhere(props.environmentId, hit, query, props.openThread);
          }}
        />
      ) : null}
    </>
  );
}

function BotFindBar(props: {
  readonly findKey: string;
  readonly items: ReadonlyArray<BotItem>;
  readonly placeholder: string;
  readonly onReveal: (match: FindMatch) => void;
  readonly onSearchHistory: ((query: string) => void) | null;
}) {
  const { items } = props;
  const entries = useMemo(() => botFindEntries(items), [items]);
  return (
    <ConversationFindBar
      findKey={props.findKey}
      entries={entries}
      placeholder={props.placeholder}
      onReveal={props.onReveal}
      onSearchHistory={props.onSearchHistory}
    />
  );
}
