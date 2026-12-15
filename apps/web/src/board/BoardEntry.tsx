// Header entry for a thread's board (Cycle 06): loaded only after host_status.boardWs says the host serves boards, shown
// only once the thread has a board, with a calm count of what needs the person.
import "../i18n/groups/board.ts";
import "./board.css";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { boardStoreOfThread, useBoardSelector, useBoardAttentionCount, type BoardStore } from "../features/board/index.ts";

export interface BoardEntryProps {
  readonly client: unknown;
  readonly threadId: string;
  readonly open: boolean;
  readonly onToggle: () => void;
}

/** Board glyph: three columns, 1.75px stroke, currentColor. */
export function BoardGlyph({ size = 16 }: { readonly size?: number }) {
  return (
    <svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
      <rect x="3" y="4" width="18" height="16" rx="3" />
      <path d="M9 4v16M15 4v16" />
    </svg>
  );
}

function Entry({ store, open, onToggle }: { readonly store: BoardStore; readonly open: boolean; readonly onToggle: () => void }) {
  const t = useWebT();
  const status = useBoardSelector(store, (snapshot) => snapshot.view.status);
  const count = useBoardAttentionCount(store);
  if (status !== "ready" && !open) return null;
  const label = open ? t("board.close") : t("board.open");
  return (
    <HintTooltip label={label}>
      <button type="button" className="goat2-btn goat2-btn--icon board-entry" data-board-entry="" aria-label={count > 0 ? label + ", " + t("board.attention") + " " + count : label} aria-pressed={open} onClick={onToggle}>
        <BoardGlyph />
        {count > 0 ? <span className="board-entry__count" data-board-entry-count={count}>{count}</span> : null}
      </button>
    </HintTooltip>
  );
}

export function BoardEntry({ client, threadId, open, onToggle }: BoardEntryProps) {
  const store = boardStoreOfThread(client, threadId);
  return store ? <Entry store={store} open={open} onToggle={onToggle} /> : null;
}


