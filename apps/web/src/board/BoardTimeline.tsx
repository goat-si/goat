// Board activity (Cycle 06): events grouped by author within a few minutes, the frozen "new" divider before the first
// event after the pinned read position, and nothing reordered or animated as routine progress arrives. New events are
// appended below, so the scroll position the person holds stays put (browser scroll anchoring).
import type { BoardEvent } from "@goat2/contracts-rs";
import { ChevronDownIcon, ChevronRightIcon } from "../components/solar/index.tsx";
import { useWebT } from "../i18n/index.ts";
import { deliveryOf, firstNewSeq, groupEvents, type BoardStore, type BoardView } from "../features/board/index.ts";
import { normalizeAuthorDisplay, type AuthorDisplay } from "./AttentionStrip.tsx";
import { BoardEventRow } from "./BoardEventRow.tsx";
import { FrozenNewDivider } from "./FrozenNewDivider.tsx";

const timeFormat = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit" });
const timeOf = (iso: string): string => {
  const at = Date.parse(iso);
  return Number.isFinite(at) ? timeFormat.format(at) : "";
};

export function BoardTimeline({ view, frozenSeq, highlight, store, open, onToggle, onJump, nameOf }: {
  readonly view: BoardView;
  readonly frozenSeq: number | null;
  readonly highlight: number | null;
  readonly store: BoardStore;
  readonly open: boolean;
  readonly onToggle: () => void;
  readonly onJump: (seq: number) => void;
  readonly nameOf: (author: BoardEvent["author"]) => AuthorDisplay | string;
}) {
  const t = useWebT();
  const newSeq = firstNewSeq(view.events, frozenSeq);
  const groups = groupEvents(view.events, frozenSeq);
  return (
    <section className="board-section" aria-label={t("board.activity")} data-board-timeline="">
      <button type="button" className="board-section__toggle" aria-expanded={open} onClick={onToggle} data-board-timeline-toggle="">
        <span className="board-section__chevron" aria-hidden="true">
          {open ? <ChevronDownIcon size={14} /> : <ChevronRightIcon size={14} />}
        </span>
        <span className="board-section__title">{t("board.activity")}</span>
        <span className="board-section__pill">{view.events.length}</span>
        <span className="board-section__hint">{open ? t("board.hideActivity") : t("board.showActivity")}</span>
      </button>
      {open ? (
        <ol className="board-timeline">
          {groups.map((group) => {
            const first = group.events[0];
            if (!first) return null;
            const author = normalizeAuthorDisplay(nameOf(group.author));
            return (
              <li key={group.key} className="board-group" data-board-group={first.seq}>
                {newSeq !== null && first.seq === newSeq && frozenSeq !== null ? <FrozenNewDivider frozenSeq={frozenSeq} /> : null}
                <div className="board-group__head">
                  <span
                    className={author.isFallbackId ? "board-group__author board-group__author--id" : "board-group__author"}
                    data-raw-id={author.rawTitle}
                  >
                    {author.label}
                  </span>
                  <time className="board-group__time" dateTime={first.createdAt}>{timeOf(first.createdAt)}</time>
                </div>
                <ol className="board-group__events">
                  {group.events.map((event) => (
                    <BoardEventRow
                      key={event.seq}
                      event={event}
                      store={store}
                      onJump={onJump}
                      highlighted={highlight === event.seq}
                      delivery={event.author.kind === "person" ? deliveryOf(view, event) : null}
                    />
                  ))}
                </ol>
              </li>
            );
          })}
        </ol>
      ) : null}
    </section>
  );
}
