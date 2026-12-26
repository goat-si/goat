// The calm placeholders a bot view shows for the frame or two before its heavy parts render (bot-home/deferredMount.tsx),
// while its history replays and while a chunk loads. Each one keeps the exact slot, floor and shapes of what replaces it,
// so nothing moves, and it only fades in after a short delay, so a fast switch shows a still, empty column instead of a
// flash of bars (UX-STATE-01: skeleton for a known structure, no fake content).
import "../motion/microMotion.css";
import "./botChatPolish.css";
import type { ThreadView } from "../host/store.ts";
import * as P from "../paper/parts.tsx";
import { useBotHomeCopy } from "./copy.ts";

/** The last messages of a chat, at the end of the column where the real ones stand: the person's in a filled bubble, the
 * bot's as lines of text in an outlined one (DESIGN.md 3.4). */
const TRANSCRIPT_MESSAGES: ReadonlyArray<{ readonly bubble: string } | { readonly lines: readonly string[] }> = [
  { bubble: "28%" },
  { lines: ["78%", "72%", "46%"] },
  { bubble: "44%" },
  { lines: ["80%", "36%"] },
];

export function BotTranscriptSkeleton() {
  const copy = useBotHomeCopy();
  return (
    <div className="bot-transcript-skeleton" data-bot-transcript-pending="" role="status" aria-busy="true">
      <span className="bot-visually-hidden">{copy.transcriptLoading}</span>
      <div className="bot-skeleton-lane" data-goat-skeleton-delay="" aria-hidden="true">
        <div className="bot-skeleton-messages">
          {TRANSCRIPT_MESSAGES.map((message, index) =>
            "bubble" in message ? (
              <span key={index} className="bot-skeleton-bubble" style={{ width: message.bubble }} />
            ) : (
              <span key={index} className="bot-skeleton-answer">
                {message.lines.map((width) => <span key={width} className="goat2-skeleton-bar" style={{ width }} />)}
              </span>
            ),
          )}
        </div>
      </div>
    </div>
  );
}

/** Lies over a chat's empty timeline, which stays mounted, while its history is on its way and nothing of it is known yet.
 * A chat with a first line, a message being sent or a turn starting shows its timeline at once. */
export function BotHistoryPlaceholder({ view, connected, sending }: { readonly view: ThreadView; readonly connected: boolean; readonly sending: boolean }) {
  if (!connected || sending || view.caughtUp || view.subscriptionError || view.lines.length > 0) return null;
  return <div style={{ display: "flex", inset: 0, pointerEvents: "none", position: "absolute" }}><BotTranscriptSkeleton /></div>;
}

/** The whole chat while its chunk loads: the transcript above a card in the composer's place. */
export function BotChatSkeleton() {
  return (
    <div className="bot-chat-skeleton" data-bot-chat-pending="">
      <BotTranscriptSkeleton />
      <div className="bot-skeleton-composer-slot" aria-hidden="true"><span className="bot-skeleton-composer" /></div>
    </div>
  );
}

/** The inspector: its face and name, its tabs, then two labelled cards, on the inspector's own floor (P.Panel). */
export function BotPanelSkeleton() {
  const copy = useBotHomeCopy();
  return (
    <P.Panel>
      <div data-bot-panel-pending="" role="status" aria-busy="true">
        <span className="bot-visually-hidden">{copy.panelLoading}</span>
        <div className="bot-panel-skeleton" data-goat-skeleton-delay="" aria-hidden="true">
          <span className="bot-panel-skeleton-hero">
            <span className="bot-skeleton-face" />
            <span className="bot-skeleton-row" style={{ width: 72 }} />
          </span>
          <span className="bot-panel-skeleton-tabs" />
          <span className="bot-panel-skeleton-section" style={{ marginTop: 42 }}>
            <span className="bot-skeleton-row" style={{ width: "18%" }} />
            <span className="bot-panel-skeleton-card" data-line="" />
          </span>
          <span className="bot-panel-skeleton-section">
            <span className="bot-skeleton-row" style={{ width: "24%" }} />
            <span className="bot-panel-skeleton-card" />
          </span>
        </div>
      </div>
    </P.Panel>
  );
}

/** A worker's or a split thread's pane while its chunk loads. A thread stands on the well, so this has no floor of its own. */
export function BotThreadPanelSkeleton() {
  const copy = useBotHomeCopy();
  return (
    <div className="bot-thread-panel-skeleton" data-bot-panel-pending="" role="status" aria-busy="true">
      <span className="bot-visually-hidden">{copy.panelLoading}</span>
      <div className="bot-skeleton-rows" data-goat-skeleton-delay="" aria-hidden="true">
        <span className="goat2-skeleton-bar" style={{ height: 18, width: "68%" }} />
        <span className="goat2-skeleton-bar" style={{ height: 12, width: "42%" }} />
        <span className="goat2-skeleton-bar" style={{ height: 12, marginTop: 8, width: "92%" }} />
        <span className="goat2-skeleton-bar" style={{ height: 12, width: "76%" }} />
      </div>
    </div>
  );
}
