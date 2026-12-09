// "Bots · N running" at the top of Threads (owner decision D5, lane S2c-web): one native disclosure row for every bot's
// running coding work, drawn like the list's own folds (chevron, summary, live dots on the right; no card or border).
// The header only folds and unfolds; a row opens that coding thread and shows the bot that dispatched it (its face and
// name). Nothing is drawn before the cards first settle or while no bot runs coding work. Which cards count, and the
// hold that keeps a thread between two turns: botCodingFold.ts and useBotCodingFoldKeys.ts.
//
// PERF-P0-05: the line has its own narrow subscription (rows compared by value), so a card frame re-renders it only when
// a row it draws changed, and it never re-renders Threads or the open timeline.
import { useId, useState } from "react";
import { useHostSelector } from "../host/HostProvider.tsx";
import { botRows } from "../host/cardSelectors.ts";
import { useWebT } from "../i18n/index.ts";
import { cardsSettled } from "../host/store.ts";
import { Face } from "../bot-home/Face.tsx";
import { runningBotCodingRows, sameBotCodingRows, type BotCodingRow } from "./botCodingFold.ts";
import { useLocalNodeId } from "../fleet/fleetSnapshot.ts";
import "./botCodingFold.css";

/** As the list's launch folds: at most this many dots, one per running thread. */
const MAX_DOTS = 8;

export function BotCodingFold({ activeThreadId, foldKeys, projectNames, onOpenThread }: {
  activeThreadId: string | null;
  /** The fold's membership (useBotCodingFoldKeys), shared with the Threads list. */
  foldKeys: ReadonlySet<string>;
  projectNames?: Readonly<Record<string, string>>;
  onOpenThread: (key: string) => void;
}) {
  // Settled live cards only before the first draw: cached or replaying cards may still hold runs that already ended.
  // Once settled the line stays ready: a reconnect or a machine replaying again must not blink it out.
  const settled = useHostSelector((s) => cardsSettled(s.state) && !s.fromCache, Object.is);
  const [latched, setLatched] = useState(false);
  if (settled && !latched) setLatched(true);
  const ready = settled || latched;
  // Each row's dispatching bot up its lineage, never through another machine's launcher with a same-id thread here.
  const localNodeId = useLocalNodeId();
  const rows = useHostSelector((s) => runningBotCodingRows(s.state.cards, s.state.bots, foldKeys, projectNames, localNodeId), sameBotCodingRows);
  const [expanded, setExpanded] = useState(false);
  const listId = useId();
  const t = useWebT();
  const shown = ready && rows.length > 0;
  // The line starts collapsed each time it comes back. It goes only after the hold, so a gap between turns keeps it open.
  if (!shown && expanded) setExpanded(false);
  if (!shown) return null;
  return (
    <section data-bot-coding-fold="" className="goat2-bot-coding-fold" aria-label={t("threads.botCodingFold.aria")}>
      <button type="button" data-bot-coding-fold-toggle="" className="goat2-bot-coding-fold__toggle"
        aria-expanded={expanded} aria-controls={expanded ? listId : undefined} onClick={() => setExpanded((open) => !open)}>
        <svg className="goat2-bot-coding-fold__chevron" width="12" height="12" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
          <path d="M9 6l6 6-6 6" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <span className="goat2-bot-coding-fold__summary">{t("threads.botCodingFold.summary", { count: rows.length })}</span>
        <span className="goat2-bot-coding-fold__dots" aria-hidden="true">
          {rows.slice(0, MAX_DOTS).map((row) => <span key={row.key} data-bot-coding-fold-dot="" className="goat2-bot-coding-fold__dot" />)}
        </span>
      </button>
      {expanded && (
        <ul id={listId} className="goat2-bot-coding-fold__list">
          {rows.map((row) => <BotCodingFoldRow key={row.key} row={row} active={row.key === activeThreadId} onOpenThread={onOpenThread} />)}
        </ul>
      )}
    </section>
  );
}

function BotCodingFoldRow({ row, active, onOpenThread }: { row: BotCodingRow; active: boolean; onOpenThread: (key: string) => void }) {
  const t = useWebT();
  // The dispatching bot's face (bot-home Face: GOAT's head for the main bot, a member's own shape and color). Work no
  // bot can be named for is the main bot's, as its fallback name says.
  const bot = useHostSelector((s) => {
    const all = botRows(s.state);
    return (row.botId ? all.find((b) => b.botId === row.botId) : all.find((b) => b.role === "main")) ?? null;
  }, Object.is);
  const name = row.botName ?? bot?.name ?? t("threads.botCodingFold.botFallback");
  const meta = [name, row.projectName ?? row.machineName].filter((part): part is string => part !== null).join(" · ");
  return (
    <li>
      <button type="button" data-bot-coding-fold-row="" data-bot-id={bot?.botId ?? undefined} className="goat2-bot-coding-fold__row"
        aria-current={active ? "true" : undefined} onClick={() => onOpenThread(row.key)}>
        <span className="goat2-bot-coding-fold__face" data-bot-coding-fold-face={bot?.role ?? ""} aria-hidden="true">
          {bot ? <Face bot={bot} size={18} place="list" /> : null}
        </span>
        <span className="goat2-bot-coding-fold__text">
          <span className="goat2-bot-coding-fold__title">{row.title}</span>
          <span className="goat2-bot-coding-fold__meta">{meta}</span>
        </span>
      </button>
    </li>
  );
}
