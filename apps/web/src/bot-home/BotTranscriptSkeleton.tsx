// The calm placeholders a bot view shows for the frame or two before its heavy parts render (bot-home/deferredMount.tsx):
// the transcript and the inspector keep their exact slots, so the composer never moves, and the rows only fade in after
// a short delay, so a fast switch shows a still, empty column instead of a flash of bars (UX-STATE-01: skeleton for a
// known structure, no fake content).
import "../motion/microMotion.css";
import "./botChatPolish.css";
import { useBotHomeCopy } from "./copy.ts";

const TRANSCRIPT_ROWS: ReadonlyArray<{ readonly side: "user" | "bot"; readonly width: string }> = [
  { side: "user", width: "38%" },
  { side: "bot", width: "86%" },
  { side: "bot", width: "72%" },
  { side: "user", width: "30%" },
  { side: "bot", width: "80%" },
  { side: "bot", width: "54%" },
];

export function BotTranscriptSkeleton() {
  const copy = useBotHomeCopy();
  return (
    <div className="bot-transcript-skeleton" data-bot-transcript-pending="" role="status" aria-busy="true">
      <span className="bot-visually-hidden">{copy.transcriptLoading}</span>
      <div className="bot-skeleton-rows" data-goat-skeleton-delay="" aria-hidden="true">
        {TRANSCRIPT_ROWS.map((row, index) => (
          <span key={index} className="bot-skeleton-row" data-side={row.side} style={{ width: row.width }} />
        ))}
      </div>
    </div>
  );
}

export function BotPanelSkeleton() {
  const copy = useBotHomeCopy();
  return (
    <div className="bot-panel-skeleton" data-bot-panel-pending="" role="status" aria-busy="true">
      <span className="bot-visually-hidden">{copy.panelLoading}</span>
      <div className="bot-skeleton-rows" data-goat-skeleton-delay="" aria-hidden="true">
        <span className="bot-skeleton-face" />
        <span className="bot-skeleton-row" style={{ width: "46%", alignSelf: "center" }} />
        <span className="bot-skeleton-row" style={{ width: "100%" }} />
        <span className="bot-skeleton-row" style={{ width: "82%" }} />
        <span className="bot-skeleton-row" style={{ width: "90%" }} />
      </div>
    </div>
  );
}

