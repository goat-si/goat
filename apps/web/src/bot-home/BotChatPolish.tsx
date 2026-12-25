// W3-Chat S2g (Grok Bot hands-on RM-05/11): the bot chat's reply quote and unread tracking state,
// and the layer around the v1 timeline that holds the message actions and unread pill.
// BotChat (App.tsx) owns the composer; this hook only tells it what to send with a reply and when a send happened.
import { useReducer, useState, type ReactNode } from "react";
import { useHostContext } from "../host/HostProvider.tsx";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebT } from "../i18n/index.ts";
import { ThreadReadError } from "../threads/ThreadReadError.tsx";
import type { BotResultWatermarkSeed } from "../host/botNotifyDedup.ts";
import type { LogLine } from "../host/wire.ts";
import { botAnswers, latestReadUserMessage, replyExcerpt, withReplyQuote, type BotAnswer } from "./botChatText.ts";
import { initialUnread, unreadReducer, type UnreadAction, type UnreadState } from "./botChatUnread.ts";
import { BotTimelineOverlay } from "./BotTimelineOverlay.tsx";
import { BotActionChip, CloseGlyph, ReplyGlyph } from "./BotSvgChips.tsx";
import { useBotHomeCopy } from "./copy.ts";
import "./botChatPolish.css";
import "../motion/microMotion.css";

export interface BotChatPolish {
  readonly threadId: string | null;
  readonly answers: readonly BotAnswer[];
  readonly latestReadUserMessageId: string | null;
  /** When that message was sent, shown beside its Read receipt; null when the log does not say. */
  readonly latestReadUserMessageSentAt: string | null;
  readonly reply: BotAnswer | null;
  readonly startReply: (answer: BotAnswer) => void;
  readonly cancelReply: () => void;
  /** The text to send: the typed message with the reply's quote above it (slash commands go out unquoted). */
  readonly quoteOutgoing: (outgoing: string, typed: string) => string;
  /** Called after a message went out with the reply it quoted (null when none); a reply chosen meanwhile stays. */
  readonly afterSend: (quoted: BotAnswer | null) => void;
  readonly unread: UnreadState;
  readonly dispatchUnread: (action: UnreadAction) => void;
  /** The message ids of the answer under the unread divider: a new bubble group starts there (V1ThreadTimeline botGroupBreakIds). */
  readonly groupBreakIds: ReadonlySet<string>;
}

const breakSet = (key: string): ReadonlySet<string> => new Set(key === "" ? [] : key.split("\u0000"));

interface PolishView {
  readonly threadId: string | null;
  readonly replyKey: string | null;
}

export function useBotChatPolish({ threadId, lines, resultSeed, caughtUp, focusComposer }: {
  readonly threadId: string | null;
  readonly lines: readonly LogLine[] | undefined;
  /** What the lines dropped by a thread_reset showed about delivered results (host/botNotifyDedup.ts). */
  readonly resultSeed?: BotResultWatermarkSeed | undefined;
  /** The thread view finished replaying its log; answers before that are history, never new. */
  readonly caughtUp: boolean;
  readonly focusComposer: () => void;
}): BotChatPolish {
  const answers = botAnswers(lines, resultSeed);
  const readUserMessage = latestReadUserMessage(lines);
  const keys = answers.map((answer) => answer.key);
  const [unread, dispatchUnread] = useReducer(unreadReducer, null, () => initialUnread(threadId, keys));
  // New answers are folded into the unread state as they render (React's "adjust state while rendering" pattern).
  if (unread.threadId !== threadId) dispatchUnread({ type: "reset", threadId, keys });
  else if (unreadReducer(unread, { type: "answers", keys, baseline: !caughtUp }) !== unread) dispatchUnread({ type: "answers", keys, baseline: !caughtUp });

  const [view, setView] = useState<PolishView>({ threadId, replyKey: null });
  if (view.threadId !== threadId) setView({ threadId, replyKey: null });
  const current = view.threadId === threadId ? view : { threadId, replyKey: null };
  const reply = answers.find((answer) => answer.key === current.replyKey) ?? null;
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
    reply,
    startReply: (answer) => {
      setView((v) => ({ ...v, replyKey: answer.key }));
      focusComposer();
    },
    cancelReply: () => {
      setView((v) => ({ ...v, replyKey: null }));
      focusComposer();
    },
    quoteOutgoing: (outgoing, typed) => (reply && !typed.trimStart().startsWith("/") ? withReplyQuote(reply.text, outgoing) : outgoing),
    afterSend: (quoted) => {
      if (quoted) setView((v) => (v.replyKey === quoted.key ? { ...v, replyKey: null } : v));
      dispatchUnread({ type: "sent" });
    },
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

/** "Replying to: …" above the composer: a full 1px outline, neutral tint, quoted answer's first words, and a close button. */
export function BotReplyChip({ polish }: { readonly polish: BotChatPolish }) {
  const copy = useBotHomeCopy();
  if (!polish.reply) return null;
  const excerpt = replyExcerpt(polish.reply.text);
  return (
    <div data-composer-lane="" style={{ paddingBottom: 6 }}>
      <div
        data-bot-reply-chip=""
        style={{
          alignItems: "center",
          backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F7F7F8))",
          border: "1px solid var(--border-subtle, var(--goat2-border-strong, #DADADA))",
          borderRadius: "var(--radius-row)",
          boxSizing: "border-box",
          color: "var(--goat2-ink, #0D0D0D)",
          display: "flex",
          fontFamily: 'var(--font-sans)',
          fontSize: 12,
          gap: 6,
          lineHeight: "16px",
          minWidth: 0,
          padding: "4px 4px 4px 10px",
        }}
      >
        <span style={{ color: "var(--goat2-muted, #5D5D5D)", display: "inline-flex", flexShrink: 0 }}><ReplyGlyph /></span>
        <span style={{ color: "var(--goat2-muted, #5D5D5D)", flexShrink: 0, fontWeight: 500 }}>{copy.replyingTo}:</span>
        <span style={{ flex: 1, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{excerpt}</span>
        <BotActionChip variant="icon" aria-label={copy.cancelReply} onClick={polish.cancelReply}>
          <CloseGlyph />
        </BotActionChip>
      </div>
    </div>
  );
}
