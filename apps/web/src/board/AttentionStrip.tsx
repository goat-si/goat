// What needs the person on this board (Cycle 06): unresolved emergency, blocked, urgent and unanswered asks, one row
// per conversation, most pressing first. A read receipt does not clear a row; a resolved receipt or a settling reply
// does. Rows the person already saw stay (dimmed) until the board closes, so the strip does not jump. When sending is
// on hold the strip says so in one line.
import { useWebT } from "../i18n/index.ts";
import type { BoardEvent } from "@goat2/contracts-rs";
import type { ShownAttention, BoardStore } from "../features/board/index.ts";
import { BoardSeqLink } from "./BoardSeqLink.tsx";
import { BoardText } from "./BoardEventRow.tsx";

const REASON_KEYS = { emergency: "board.kind.emergency", blocked: "board.kind.blocked", urgent: "board.kind.urgent", ask: "board.kind.ask" } as const;

export function AttentionStrip({ items, held, store, nameOf, onJump, onSteer, onResume }: {
  readonly items: readonly ShownAttention[];
  readonly held: boolean;
  readonly store: BoardStore;
  readonly nameOf: (author: BoardEvent["author"]) => string;
  readonly onJump: (seq: number) => void;
  /** Steer the member who wrote the item; absent for items by the person or the system. */
  readonly onSteer: (memberId: string) => void;
  readonly onResume: () => void;
}) {
  const t = useWebT();
  return (
    <section className="board-section" aria-label={t("board.attention")} data-board-attention="">
      <h3 className="board-section__title">{t("board.attention")}{items.some((item) => !item.held) ? <span className="board-section__count">{items.filter((item) => !item.held).length}</span> : null}</h3>
      {held ? (
        <p className="board-held" role="status" data-board-held-note="">
          <span>{t("board.heldNote")}</span>
          <button type="button" className="board-button board-button--quiet" onClick={onResume}>{t("board.resume")}</button>
        </p>
      ) : null}
      {items.length === 0 ? <p className="board-calm" data-board-calm="">{t("board.calm")}</p> : (
        <ul className="board-attention">
          {items.map((item) => {
            const author = item.event.author;
            return (
              <li key={item.rootEventId} className="board-attention__item" data-board-attention-item={item.rootEventId} data-reason={item.reason} data-held={item.held ? "true" : undefined}>
                <div className="board-attention__meta">
                  <span className="board-attention__reason" data-signal={item.reason === "emergency" || item.reason === "blocked" ? "danger" : "needs"}>{t(REASON_KEYS[item.reason])}</span>
                  <span className="board-attention__author">{nameOf(author)}</span>
                  <BoardSeqLink seq={item.event.seq} store={store} onJump={onJump} />
                  {item.count > 1 ? <span className="board-attention__count">{"\u00d7" + item.count}</span> : null}
                </div>
                <p className="board-attention__text"><BoardText text={item.event.text} store={store} onJump={onJump} /></p>
                {author.kind === "member" && !item.held ? (
                  <button type="button" className="board-button board-button--quiet board-attention__steer" data-board-steer-open={author.memberId} onClick={() => onSteer(author.memberId)}>{t("board.steer")}</button>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

