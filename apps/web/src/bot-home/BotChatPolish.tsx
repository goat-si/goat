// W3-Chat S2g (Grok Bot hands-on RM-05/11): the bot chat's unread tracking state, and the layer around the v1 timeline
// that holds the message actions and unread pill. BotChat owns the composer and the quote a reply puts on it.
import { useReducer, useState, type ReactNode } from "react";
import { useHostContext } from "../host/HostProvider.tsx";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebT } from "../i18n/index.ts";
import { ThreadReadError } from "../threads/ThreadReadError.tsx";
import type { BotResultWatermarkSeed } from "@goat2/client/bot-notify-dedup";
import type { LogLine } from "../host/wire.ts";
import { botAnswers, latestReadUserMessage, type BotAnswer } from "./botChatText.ts";
import { initialUnread, unreadReducer, type UnreadAction, type UnreadState } from "./botChatUnread.ts";
import { BotTimelineOverlay } from "./BotTimelineOverlay.tsx";
import "./botChatPolish.css";
import "../motion/microMotion.css";

export interface BotChatPolish {
  readonly threadId: string | null;
  readonly answers: readonly BotAnswer[];
  readonly latestReadUserMessageId: string | null;
  /** When that message was sent, shown beside its Read receipt; null when the log does not say. */
  readonly latestReadUserMessageSentAt: string | null;
  /** Quotes an answer on the composer. */
  readonly startReply: (answer: BotAnswer) => void;
  /** Called after a message went out. */
  readonly afterSend: () => void;
  readonly unread: UnreadState;
  readonly dispatchUnread: (action: UnreadAction) => void;
  /** The message ids of the answer under the unread divider: a new bubble group starts there (V1ThreadTimeline botGroupBreakIds). */
  readonly groupBreakIds: ReadonlySet<string>;
}

const breakSet = (key: string): ReadonlySet<string> => new Set(key === "" ? [] : key.split("\u0000"));

export function useBotChatPolish({ threadId, lines, resultSeed, caughtUp, onReply }: {
  readonly threadId: string | null;
  readonly lines: readonly LogLine[] | undefined;
  /** What the lines dropped by a thread_reset showed about delivered results (host/botNotifyDedup.ts). */
  readonly resultSeed?: BotResultWatermarkSeed | undefined;
  /** The thread view finished replaying its log; answers before that are history, never new. */
  readonly caughtUp: boolean;
  readonly onReply: (answer: BotAnswer) => void;
}): BotChatPolish {
  const answers = botAnswers(lines, resultSeed);
  const readUserMessage = latestReadUserMessage(lines);
  const keys = answers.map((answer) => answer.key);
  const [unread, dispatchUnread] = useReducer(unreadReducer, null, () => initialUnread(threadId, keys));
  // New answers are folded into the unread state as they render (React's "adjust state while rendering" pattern).
  if (unread.threadId !== threadId) dispatchUnread({ type: "reset", threadId, keys });
  else if (unreadReducer(unread, { type: "answers", keys, baseline: !caughtUp }) !== unread) dispatchUnread({ type: "answers", keys, baseline: !caughtUp });

  // One set per divider position (adjusted while rendering, as above), so the timeline's row pass reruns only when the
  // divider moves.
  const breakKey = unread.dividerKey === null ? "" : (answers.find((answer) => answer.key === unread.dividerKey)?.ids.join("\u0000") ?? "");
  const [groupBreaks, setGroupBreaks] = useState(() => ({ key: breakKey, ids: breakSet(breakKey) }));
  if (groupBreaks.key !== breakKey) setGroupBreaks({ key: breakKey, ids: breakSet(breakKey) });
  const groupBreakIds = groupBreaks.key === breakKey ? groupBreaks.ids : breakSet(breakKey);

  return {
    threadId,
    answers,
    latestReadUserMessageId: readUserMessage?.messageId ?? null,
    latestReadUserMessageSentAt: readUserMessage?.sentAt ?? null,
    startReply: onReply,
    afterSend: () => dispatchUnread({ type: "sent" }),
    unread,
    dispatchUnread,
    groupBreakIds,
  };
}

/** Above a bot chat whose log could not be read: why, and Retry (threads/ThreadReadError.tsx). */
export function BotChatReadError({ threadId, error }: { readonly threadId: string; readonly error: string | null | undefined }) {
  const webT = useWebT();
  const { client } = useHostContext();
  return error ? <ThreadReadError onRetry={() => client.retryThreadView(threadId)}>{webT("botChat.readFailed", { reason: localizeHostError(error) })}</ThreadReadError> : null;
}

/** Wraps the v1 timeline: places the bot chat's actions in its rows and overlays the empty state and unread pill. */
export function BotChatTranscriptLayer({ polish, emptyState = null, children }: { readonly polish: BotChatPolish; readonly emptyState?: ReactNode; readonly children: ReactNode }) {
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const timelineCovered = emptyState !== null;
  return (
    <div
      ref={setRoot}
      data-bot-polish=""
      data-goat-view-enter=""
      style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, position: "relative", width: "100%" }}
    >
      {/* The empty state covers the timeline: take covered controls out of the tab order (the composer is outside). */}
      <div inert={timelineCovered} style={{ display: "contents" }}>
        {children}
      </div>
      {emptyState}
      <BotTimelineOverlay root={root} polish={polish} />
    </div>
  );
}
