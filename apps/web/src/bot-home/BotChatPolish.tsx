// W3-Chat S2g (Grok Bot hands-on RM-05/08/11): the bot chat's reply quote, unread tracking and document viewer state,
// and the layer around the v1 timeline that holds the message actions, unread pill and in-place document viewer.
// BotChat (App.tsx) owns the composer; this hook only tells it what to send with a reply and when a send happened.
import { useReducer, useRef, useState, type ReactNode } from "react";
import { flushSync } from "react-dom";
import type { LogLine } from "../host/wire.ts";
import { botAnswers, latestReadUserMessageId, replyExcerpt, withReplyQuote, type BotAnswer } from "./botChatText.ts";
import { initialUnread, unreadReducer, type UnreadAction, type UnreadState } from "./botChatUnread.ts";
import { BotTimelineOverlay } from "./BotTimelineOverlay.tsx";
import { BotDocumentViewer } from "./BotDocumentViewer.tsx";
import { BotActionChip, CloseGlyph, ReplyGlyph } from "./BotSvgChips.tsx";
import { useBotHomeCopy } from "./copy.ts";
import "./botChatPolish.css";

export interface BotChatPolish {
  readonly threadId: string | null;
  readonly answers: readonly BotAnswer[];
  readonly latestReadUserMessageId: string | null;
  readonly reply: BotAnswer | null;
  readonly startReply: (answer: BotAnswer) => void;
  readonly cancelReply: () => void;
  /** The text to send: the typed message with the reply's quote above it (slash commands go out unquoted). */
  readonly quoteOutgoing: (outgoing: string, typed: string) => string;
  /** Called after a message went out with the reply it quoted (null when none); a reply chosen meanwhile stays. */
  readonly afterSend: (quoted: BotAnswer | null) => void;
  readonly documentAnswer: BotAnswer | null;
  readonly openDocument: (answer: BotAnswer, opener: HTMLElement | null) => void;
  readonly closeDocument: () => void;
  readonly unread: UnreadState;
  readonly dispatchUnread: (action: UnreadAction) => void;
}

interface PolishView {
  readonly threadId: string | null;
  readonly replyKey: string | null;
  readonly documentKey: string | null;
}

export function useBotChatPolish({ threadId, lines, caughtUp, focusComposer }: {
  readonly threadId: string | null;
  readonly lines: readonly LogLine[] | undefined;
  /** The thread view finished replaying its log; answers before that are history, never new. */
  readonly caughtUp: boolean;
  readonly focusComposer: () => void;
}): BotChatPolish {
  const answers = botAnswers(lines);
  const readUserMessageId = latestReadUserMessageId(lines);
  const keys = answers.map((answer) => answer.key);
  const [unread, dispatchUnread] = useReducer(unreadReducer, null, () => initialUnread(threadId, keys));
  // New answers are folded into the unread state as they render (React's "adjust state while rendering" pattern).
  if (unread.threadId !== threadId) dispatchUnread({ type: "reset", threadId, keys });
  else if (unreadReducer(unread, { type: "answers", keys, baseline: !caughtUp }) !== unread) dispatchUnread({ type: "answers", keys, baseline: !caughtUp });

  const [view, setView] = useState<PolishView>({ threadId, replyKey: null, documentKey: null });
  if (view.threadId !== threadId) setView({ threadId, replyKey: null, documentKey: null });
  const current = view.threadId === threadId ? view : { threadId, replyKey: null, documentKey: null };
  const reply = answers.find((answer) => answer.key === current.replyKey) ?? null;
  const documentAnswer = answers.find((answer) => answer.key === current.documentKey) ?? null;
  const opener = useRef<HTMLElement | null>(null);

  return {
    threadId,
    answers,
    latestReadUserMessageId: readUserMessageId,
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
    documentAnswer,
    openDocument: (answer, openerEl) => {
      opener.current = openerEl;
      setView((v) => ({ ...v, documentKey: answer.key }));
    },
    closeDocument: () => {
      // Commit the close first: the timeline stops being inert, so the browser lets focus back onto the opener.
      flushSync(() => setView((v) => ({ ...v, documentKey: null })));
      const back = opener.current;
      opener.current = null;
      if (back?.isConnected) back.focus();
      else focusComposer();
    },
    unread,
    dispatchUnread,
  };
}

/** Wraps the v1 timeline: places the bot chat's actions in its rows and overlays the empty state, unread pill and document viewer. */
export function BotChatTranscriptLayer({ polish, emptyState = null, children }: { readonly polish: BotChatPolish; readonly emptyState?: ReactNode; readonly children: ReactNode }) {
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const timelineCovered = polish.documentAnswer !== null || emptyState !== null;
  return (
    <div
      ref={setRoot}
      data-bot-polish=""
      style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, position: "relative", width: "100%" }}
    >
      {/* The open document or empty state covers the timeline: take covered controls out of the tab order (the composer is outside). */}
      <div inert={timelineCovered} style={{ display: "contents" }}>
        {children}
      </div>
      {emptyState}
      <BotTimelineOverlay root={root} polish={polish} />
      {polish.documentAnswer ? <BotDocumentViewer key={polish.documentAnswer.key} answer={polish.documentAnswer} polish={polish} /> : null}
    </div>
  );
}

/** "Replying to: …" above the composer: a full 1px outline, neutral tint, quoted answer's first words, and a close button. */
export function BotReplyChip({ polish }: { readonly polish: BotChatPolish }) {
  const copy = useBotHomeCopy();
  if (!polish.reply) return null;
  const excerpt = replyExcerpt(polish.reply.text);
  return (
    <div style={{ boxSizing: "border-box", maxWidth: 700, padding: "0 24px 6px", width: "100%" }}>
      <div
        data-bot-reply-chip=""
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)",
          border: "1px solid var(--goat2-border-strong, #DADADA)",
          borderRadius: 10,
          boxSizing: "border-box",
          color: "var(--goat2-ink, #0D0D0D)",
          display: "flex",
          fontFamily: '"SF Pro", system-ui, sans-serif',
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
