import { useWebT } from "../i18n/index.ts";
import type { BoardStore } from "../features/board/index.ts";
import { BoardSeqLink } from "./BoardSeqLink.tsx";
import type { OutcomeSummary } from "./boardPresentation.ts";
import type { BoardOutcome } from "@goat2/contracts-rs";
import { splitOutcomeTag } from "./boardPresentation.ts";

export function OutcomeCard({ outcome, index, summary, store, onJump }: { readonly summary: OutcomeSummary; readonly store: BoardStore; readonly onJump: (seq: number) => void; readonly outcome: BoardOutcome; readonly index: number }) {
  const t = useWebT();
  const signal = summary.isBlocked ? "danger" : summary.status === "needs_you" || summary.status === "working" ? "needs" : undefined;
  const { tag, body } = splitOutcomeTag(outcome.text);
  return (
    <li className="board-outcome" data-board-outcome={outcome.id}>
      <span className="board-outcome__index" aria-hidden="true">{index + 1}</span>
      <div className="board-outcome__content">
        {tag ? <span className="board-outcome__tag">{tag}</span> : null}
        <span className="board-outcome__text">{body}</span>
        <div className="board-meta board-outcome__status" data-board-outcome-status={summary.status}>
          <span data-signal={signal}><span className="board-dot board-dot--sm" data-signal={signal} aria-hidden="true" /> {t(summary.status === "needs_you" ? "board.attention" : `board.${summary.status}`)}</span>
          {summary.channel ? <span className="board-chip">#{summary.channel}</span> : null}
          {summary.hostNames.map(host => <span className="board-chip" key={host}>@{host}</span>)}
          {summary.latestSeq !== null ? <BoardSeqLink seq={summary.latestSeq} store={store} onJump={onJump} /> : null}
        </div>
      </div>
    </li>
  );
}
