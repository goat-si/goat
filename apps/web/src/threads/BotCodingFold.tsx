// "Bots · N running" at the top of Threads (owner decision D5, lane S2c-web): one collapsed line for every bot's running
// coding work. The header only folds and unfolds the line; a row opens that coding thread. Nothing is drawn while the
// cards are still arriving (no count is known yet) or while no bot runs coding work. Which cards count: botCodingFold.ts.
//
// PERF-P0-05: the line has its own narrow subscription (rows compared by value), so a card frame re-renders it only when
// a row it draws changed, and it never re-renders Threads or the open timeline.
import { useId, useState } from "react";
import { useHostSelector } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { cardsSettled } from "../host/store.ts";
import { runningBotCodingRows, sameBotCodingRows, type BotCodingRow } from "./botCodingFold.ts";
import "./botCodingFold.css";

export function BotCodingFold({ activeThreadId, onOpenThread }: { activeThreadId: string | null; onOpenThread: (key: string) => void }) {
  // Settled live cards only: cached or replaying cards may still hold runs that already ended.
  const ready = useHostSelector((s) => cardsSettled(s.state) && !s.fromCache, Object.is);
  const rows = useHostSelector((s) => runningBotCodingRows(s.state.cards, s.state.bots), sameBotCodingRows);
  const [expanded, setExpanded] = useState(false);
  const listId = useId();
  const t = useWebT();
  const shown = ready && rows.length > 0;
  // The line starts collapsed each time it comes back (React's adjust-state-while-rendering pattern, no effect).
  if (!shown && expanded) setExpanded(false);
  if (!shown) return null;
  return (
    <section data-bot-coding-fold="" className="goat2-bot-coding-fold" aria-label={t("threads.botCodingFold.aria")}>
      <button type="button" data-bot-coding-fold-toggle="" className="goat2-bot-coding-fold__toggle"
        aria-expanded={expanded} aria-controls={expanded ? listId : undefined} onClick={() => setExpanded((open) => !open)}>
        <svg className="goat2-bot-coding-fold__chevron" width="12" height="12" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
          <path d="M9 6l6 6-6 6" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <span>{t("threads.botCodingFold.summary", { count: rows.length })}</span>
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
  const meta = [row.botName ?? t("threads.botCodingFold.botFallback"), row.machineName].filter((part): part is string => part !== null).join(" · ");
  return (
    <li>
      <button type="button" data-bot-coding-fold-row="" className="goat2-bot-coding-fold__row" aria-current={active ? "true" : undefined}
        onClick={() => onOpenThread(row.key)}>
        <span className="goat2-bot-coding-fold__title">{row.title}</span>
        <span className="goat2-bot-coding-fold__meta">{meta}</span>
      </button>
    </li>
  );
}
