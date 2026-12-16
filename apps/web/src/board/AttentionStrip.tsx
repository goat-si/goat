// What needs the person on this board (Cycle 06): unresolved emergency, blocked, urgent and unanswered asks, one row
// per conversation, most pressing first. Repeated alerts from the same author and rows past the compact cap fold
// behind a one-click toggle so Outcomes and Members stay visible above the fold.
import { useState } from "react";
import type { BoardEvent } from "@goat2/contracts-rs";
import { ChevronDownIcon, ChevronRightIcon } from "../components/solar/index.tsx";
import { useWebT } from "../i18n/index.ts";
import type { BoardStore, ShownAttention } from "../features/board/index.ts";
import { BoardSeqLink } from "./BoardSeqLink.tsx";
import { BoardText } from "./BoardEventRow.tsx";
import { partitionAttentionItems } from "./boardPresentation.ts";

const REASON_KEYS = {
  emergency: "board.kind.emergency",
  blocked: "board.kind.blocked",
  urgent: "board.kind.urgent",
  ask: "board.kind.ask",
} as const;

export interface AuthorDisplay {
  readonly label: string;
  readonly rawTitle?: string | undefined;
  readonly isFallbackId?: boolean | undefined;
}

export function normalizeAuthorDisplay(value: AuthorDisplay | string): AuthorDisplay {
  return typeof value === "string" ? { label: value } : value;
}

export function AttentionStrip({ items, held, store, nameOf, onJump, onSteer, onResume }: {
  readonly items: readonly ShownAttention[];
  readonly held: boolean;
  readonly store: BoardStore;
  readonly nameOf: (author: BoardEvent["author"]) => AuthorDisplay | string;
  readonly onJump: (seq: number) => void;
  /** Steer the member who wrote the item; absent for items by the person or the system. */
  readonly onSteer: (memberId: string) => void;
  readonly onResume: () => void;
}) {
  const t = useWebT();
  const [expanded, setExpanded] = useState(false);
  const activeCount = items.filter((item) => !item.held).length;
  const { primary, overflow, extraByRoot } = partitionAttentionItems(items);
  const shown = expanded ? items : primary;

  return (
    <section className="board-section" aria-label={t("board.attention")} data-board-attention="">
      <div className="board-section__head">
        <h3 className="board-section__title">
          {activeCount > 0 ? (
            <span
              className="board-dot"
              data-signal={items.some((item) => !item.held && (item.reason === "emergency" || item.reason === "blocked")) ? "danger" : "needs"}
              aria-hidden="true"
            />
          ) : null}
          <span>{t("board.attention")}</span>
          {activeCount > 0 ? <span className="board-section__pill">{activeCount}</span> : null}
        </h3>
      </div>
      {held ? (
        <p className="board-held" role="status" data-board-held-note="">
          <span>{t("board.heldNote")}</span>
          <button type="button" className="board-button board-button--quiet" onClick={onResume}>{t("board.resume")}</button>
        </p>
      ) : null}
      {items.length === 0 ? (
        <p className="board-calm" data-board-calm="">{t("board.calm")}</p>
      ) : (
        <div className="board-attention-card">
          <ul className="board-attention">
            {shown.map((item) => {
              const author = item.event.author;
              const display = normalizeAuthorDisplay(nameOf(author));
              const signal = item.reason === "emergency" || item.reason === "blocked" ? "danger" : "needs";
              const extraFromAuthor = !expanded ? (extraByRoot.get(item.rootEventId) ?? 0) : 0;
              return (
                <li
                  key={item.rootEventId}
                  className="board-attention__item"
                  data-board-attention-item={item.rootEventId}
                  data-reason={item.reason}
                  data-held={item.held ? "true" : undefined}
                >
                  <div className="board-attention__main">
                    <div className="board-attention__meta">
                      <span className="board-attention__pill" data-signal={signal}>
                        <span className="board-dot board-dot--sm" data-signal={signal} aria-hidden="true" />
                        {t(REASON_KEYS[item.reason])}
                      </span>
                      <span
                        className={display.isFallbackId ? "board-attention__author board-attention__author--id" : "board-attention__author"}
                        data-raw-id={display.rawTitle}
                      >
                        {display.label}
                      </span>
                      <BoardSeqLink seq={item.event.seq} store={store} onJump={onJump} />
                      {item.count > 1 ? <span className="board-attention__count">{"\u00d7" + item.count}</span> : null}
                      {extraFromAuthor > 0 ? (
                        <span className="board-attention__extra" data-board-attention-extra="">
                          {"+" + extraFromAuthor}
                        </span>
                      ) : null}
                    </div>
                    <p className="board-attention__text">
                      <BoardText text={item.event.text} store={store} onJump={onJump} />
                    </p>
                  </div>
                  {author.kind === "member" && !item.held ? (
                    <button
                      type="button"
                      className="board-button board-button--quiet board-attention__steer"
                      data-board-steer-open={author.memberId}
                      onClick={() => onSteer(author.memberId)}
                    >
                      {t("board.steer")}
                    </button>
                  ) : null}
                </li>
              );
            })}
          </ul>
          {overflow.length > 0 ? (
            <button
              type="button"
              className="board-attention__more"
              aria-expanded={expanded}
              data-board-attention-expand=""
              onClick={() => setExpanded((open) => !open)}
            >
              {expanded ? <ChevronDownIcon size={13} aria-hidden="true" /> : <ChevronRightIcon size={13} aria-hidden="true" />}
              <span>{expanded ? t("board.showLessAttention") : t("board.showMoreAttention", { count: overflow.length })}</span>
            </button>
          ) : null}
        </div>
      )}
    </section>
  );
}
