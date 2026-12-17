// What needs the person on this board (Cycle 06): unresolved emergency, blocked, urgent and unanswered asks, one row
// per conversation, most pressing first. Repeated alerts from the same author and rows past the compact cap fold
// behind a one-click toggle so Outcomes and Members stay visible above the fold. Each row can be resolved by the
// person; Quick steer shows only for an author still on the board. Items whose authors left or reported done fold
// into a quiet stale group with one Clear all, and never count as needing the person.
import { useState } from "react";
import type { BoardEvent } from "@goat2/contracts-rs";
import { ChevronDownIcon, ChevronRightIcon } from "../components/solar/index.tsx";
import { useWebT } from "../i18n/index.ts";
import type { AttentionItem, BoardStore, ResolveState, ShownAttention } from "../features/board/index.ts";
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

/** Where an item's author stands on the board: still a member, gone, or not known to this view. */
export type AuthorPresence = "active" | "departed" | "unknown";

export interface AttentionStripProps {
  readonly items: readonly ShownAttention[];
  readonly held: boolean;
  readonly store: BoardStore;
  readonly nameOf: (author: BoardEvent["author"]) => AuthorDisplay | string;
  readonly presenceOf: (author: BoardEvent["author"]) => AuthorPresence;
  readonly onJump: (seq: number) => void;
  /** Steer the member who wrote the item; offered only while that member is on the board. */
  readonly onSteer: (memberId: string) => void;
  readonly onResume: () => void;
  /** Resolve is offered (the host accepts it and the board is writable). */
  readonly canResolve: boolean;
  readonly resolve: ResolveState;
  readonly onResolve: (items: readonly AttentionItem[], which: "all" | "stale") => void;
}

function resolveErrorKey(code: string) {
  // An owning machine from before person resolves refuses the person's ack.
  return code === "forbidden" ? "board.resolveOutdated" : "board.resolveFailed";
}

function AttentionRow({ item, stale, props, extra }: { readonly item: ShownAttention; readonly stale: boolean; readonly props: AttentionStripProps; readonly extra: number }) {
  const t = useWebT();
  const author = item.event.author;
  const display = normalizeAuthorDisplay(props.nameOf(author));
  const presence = props.presenceOf(author);
  const signal = stale ? undefined : item.reason === "emergency" || item.reason === "blocked" ? "danger" : "needs";
  const pending = props.resolve.pending.has(item.rootEventId);
  return (
    <>
      <div className="board-attention__main">
        <div className="board-attention__meta">
          <span className="board-attention__pill" data-signal={signal}>
            {signal ? <span className="board-dot board-dot--sm" data-signal={signal} aria-hidden="true" /> : null}
            {t(REASON_KEYS[item.reason])}
          </span>
          <span
            className={display.isFallbackId ? "board-attention__author board-attention__author--id" : "board-attention__author"}
            title={display.rawTitle}
            data-raw-id={display.rawTitle}
          >
            {display.label}
          </span>
          {stale ? (
            <span className="board-attention__count" data-board-attention-stale={presence === "departed" ? "departed" : "finished"}>
              {t(presence === "departed" ? "board.departed" : "board.finished")}
            </span>
          ) : null}
          <BoardSeqLink seq={item.event.seq} store={props.store} onJump={props.onJump} />
          {item.count > 1 ? <span className="board-attention__count">{"\u00d7" + item.count}</span> : null}
          {extra > 0 ? <span className="board-attention__extra" data-board-attention-extra="">{"+" + extra}</span> : null}
        </div>
        <p className="board-attention__text">
          <BoardText text={item.event.text} store={props.store} onJump={props.onJump} />
        </p>
      </div>
      {!item.held ? (
        <span className="board-attention__actions">
          {!stale && author.kind === "member" && presence === "active" ? (
            <button
              type="button"
              className="board-button board-button--quiet board-attention__steer"
              data-board-steer-open={author.memberId}
              onClick={() => props.onSteer(author.memberId)}
            >
              {t("board.steer")}
            </button>
          ) : null}
          {props.canResolve ? (
            <button
              type="button"
              className="board-button board-button--quiet board-attention__resolve"
              data-board-resolve={item.rootEventId}
              disabled={pending}
              aria-busy={pending}
              onClick={() => props.onResolve([item], "all")}
            >
              {t(pending ? "board.resolving" : "board.resolve")}
            </button>
          ) : null}
        </span>
      ) : null}
    </>
  );
}

export function AttentionStrip(props: AttentionStripProps) {
  const { items, held, onResume, resolve } = props;
  const t = useWebT();
  const [expanded, setExpanded] = useState(false);
  const [staleOpen, setStaleOpen] = useState(false);
  const live = items.filter((item) => !item.stale);
  const stale = items.filter((item) => item.stale && !item.held);
  const activeCount = live.filter((item) => !item.held).length;
  const { primary, overflow, extraByRoot } = partitionAttentionItems(live);
  const shown = expanded ? live : primary;
  const clearing = stale.some((item) => resolve.pending.has(item.rootEventId));
  const error = resolve.error;

  return (
    <section className="board-section" aria-label={t("board.attention")} data-board-attention="">
      <div className="board-section__head">
        <h3 className="board-section__title">
          {activeCount > 0 ? (
            <span
              className="board-dot"
              data-signal={live.some((item) => !item.held && (item.reason === "emergency" || item.reason === "blocked")) ? "danger" : "needs"}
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
      {error ? (
        <p className="board-note board-note--error" role="alert" data-board-resolve-error={error.code}>{t(resolveErrorKey(error.code))}</p>
      ) : null}
      {live.length === 0 && stale.length === 0 ? (
        <p className="board-calm" data-board-calm="">{t("board.calm")}</p>
      ) : (
        <div className="board-attention-card">
          {live.length === 0 ? <p className="board-calm board-attention__calm" data-board-calm="">{t("board.calm")}</p> : null}
          {shown.length > 0 ? (
            <ul className="board-attention">
              {shown.map((item) => (
                <li
                  key={item.rootEventId}
                  className="board-attention__item"
                  data-board-attention-item={item.rootEventId}
                  data-reason={item.reason}
                  data-held={item.held ? "true" : undefined}
                >
                  <AttentionRow item={item} stale={false} props={props} extra={!expanded ? (extraByRoot.get(item.rootEventId) ?? 0) : 0} />
                </li>
              ))}
            </ul>
          ) : null}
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
          {stale.length > 0 ? (
            <div className="board-attention__stale" data-board-attention-stale-group="">
              <div className="board-attention__stale-head">
                <button
                  type="button"
                  className="board-attention__stale-toggle"
                  aria-expanded={staleOpen}
                  data-board-attention-stale-toggle=""
                  onClick={() => setStaleOpen((open) => !open)}
                >
                  {staleOpen ? <ChevronDownIcon size={13} aria-hidden="true" /> : <ChevronRightIcon size={13} aria-hidden="true" />}
                  <span>{t("board.staleGroup", { count: stale.length })}</span>
                </button>
                {props.canResolve ? (
                  <button
                    type="button"
                    className="board-button board-button--quiet"
                    data-board-clear-stale=""
                    disabled={clearing}
                    aria-busy={clearing}
                    onClick={() => props.onResolve(stale, "stale")}
                  >
                    {t(clearing ? "board.resolving" : "board.clearStale")}
                  </button>
                ) : null}
              </div>
              {staleOpen ? (
                <ul className="board-attention">
                  {stale.map((item) => (
                    <li key={item.rootEventId} className="board-attention__item" data-board-attention-item={item.rootEventId} data-reason={item.reason} data-stale="true">
                      <AttentionRow item={item} stale props={props} extra={0} />
                    </li>
                  ))}
                </ul>
              ) : null}
            </div>
          ) : null}
        </div>
      )}
    </section>
  );
}
