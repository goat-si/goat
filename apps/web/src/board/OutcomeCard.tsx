// One declared outcome (Cycle 06). Outcomes carry no status or owner in the contract (BoardOutcome), so the card shows
// the text as written and nothing it would have to guess.
import type { BoardOutcome } from "@goat2/contracts-rs";

export function OutcomeCard({ outcome, index }: { readonly outcome: BoardOutcome; readonly index: number }) {
  return (
    <li className="board-outcome" data-board-outcome={outcome.id}>
      <span className="board-outcome__index" aria-hidden="true">{index + 1}</span>
      <span className="board-outcome__text">{outcome.text}</span>
    </li>
  );
}

