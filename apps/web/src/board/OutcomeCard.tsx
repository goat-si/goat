// One declared outcome (Cycle 06). Outcomes carry no status or owner in the contract (BoardOutcome), so the card
// preserves the text as written while neatly styling any optional leading `[tag]` prefix as a neutral pill.
import type { BoardOutcome } from "@goat2/contracts-rs";
import { splitOutcomeTag } from "./boardPresentation.ts";

export function OutcomeCard({ outcome, index }: { readonly outcome: BoardOutcome; readonly index: number }) {
  const { tag, body } = splitOutcomeTag(outcome.text);
  return (
    <li className="board-outcome" data-board-outcome={outcome.id}>
      <span className="board-outcome__index" aria-hidden="true">{index + 1}</span>
      <div className="board-outcome__content">
        {tag ? <span className="board-outcome__tag">{tag}</span> : null}
        <span className="board-outcome__text">{body}</span>
      </div>
    </li>
  );
}
