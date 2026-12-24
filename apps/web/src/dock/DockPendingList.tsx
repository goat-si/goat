// The dock's list of every request a bot waits on (P1-15): the open one is marked, its panel is below the list, and one
// that arrived meanwhile says New until it is opened. One tab stop; Up, Down, Home and End move through it.
import type { KeyboardEvent } from "react";
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils.ts";
import { BARE_KINDS, DOCK_QUEUE_TYPE_LABEL_KEYS, dockQueueSummary, QUESTION_KINDS, UTILITY_BTN_CLASS, type DockQueueEntry } from "./DockQueueChrome.tsx";

type Translate = ReturnType<typeof useWebT>;

/** "Question · Which region first?" */
export function dockEntryText(entry: DockQueueEntry, t: Translate): string {
  return [t(DOCK_QUEUE_TYPE_LABEL_KEYS[entry.kind]), goatBotPreviewText(dockQueueSummary(entry))].filter(Boolean).join(" · ");
}

const HIDDEN = { position: "absolute", width: 1, height: 1, margin: -1, padding: 0, overflow: "hidden", clip: "rect(0 0 0 0)", whiteSpace: "nowrap", border: 0 } as const;

/**
 * Says that another request arrived. It stays mounted with no request too: a region that appears with its text is not
 * read. Keyed by the request, so two that read alike are both said and nothing else changes the text.
 */
export function DockArrivalRegion({ latest }: { readonly latest: DockQueueEntry | null }) {
  const t = useWebT();
  return (
    <div aria-live="polite" data-dock-arrival="" style={HIDDEN}>
      {latest ? <span key={latest.requestId}>{t("dock.list.arrived", { request: dockEntryText(latest, t) })}</span> : null}
    </div>
  );
}

export function DockNewMark() {
  const t = useWebT();
  return (
    <span data-dock-pending-new="" className="inline-flex shrink-0 items-center gap-1.5 font-medium text-foreground">
      <span aria-hidden="true" className="size-1.5 rounded-full bg-(--signal-needs)" />
      {t("dock.list.new")}
    </span>
  );
}

/** A focused row that closes hands the focus to the open request, or to the message box when no list is left. */
function handOnFocus(row: HTMLButtonElement | null) {
  if (row === null) return;
  const list = row.closest("[data-dock-pending-list]");
  const composer = row.closest("[data-composer-variant]");
  return () => {
    if (document.activeElement !== row) return;
    queueMicrotask(() => {
      if (row.isConnected) return;
      const next = list?.isConnected ? list.querySelector<HTMLElement>('[data-dock-pending-row][aria-current="true"]') : composer?.querySelector<HTMLElement>('[role="textbox"]');
      next?.focus();
    });
  };
}

/** The list shows this many rows before it scrolls (max-h-40 over h-8). */
const ROWS_IN_VIEW = 5;

export function DockPendingList({ queue, activeIndex, fresh, onSelect, onDefer }: {
  readonly queue: ReadonlyArray<DockQueueEntry>;
  readonly activeIndex: number;
  readonly fresh: ReadonlyArray<string>;
  readonly onSelect: (index: number) => void;
  readonly onDefer: () => void;
}) {
  const t = useWebT();
  const onKeyDown = (event: KeyboardEvent<HTMLUListElement>) => {
    const last = queue.length - 1;
    const next = { ArrowUp: activeIndex - 1, ArrowDown: activeIndex + 1, Home: 0, End: last }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    const index = Math.max(0, Math.min(next, last));
    onSelect(index);
    event.currentTarget.querySelectorAll<HTMLButtonElement>("[data-dock-pending-row]")[index]?.focus();
  };
  // A question's drawer keeps 4px at the sides and the others 12px: the list takes the 8px back, so its rows stay where
  // they are whatever is open below. An approval brings no space of its own above it.
  const kind = queue[activeIndex]?.kind ?? "question";
  return (
    <div data-dock-pending="" className={cn("border-b border-border/60 pb-1 text-xs", !QUESTION_KINDS.has(kind) && "-mx-2", BARE_KINDS.has(kind) && "mb-2.5")}>
      <div className="flex h-8 items-center justify-between gap-2 pr-2.5 pl-3">
        <span className="flex min-w-0 flex-1 items-center gap-2">
          <span className="min-w-0 truncate font-medium text-foreground tabular-nums">{t("dock.list.count", { count: queue.length })}</span>
          {/* A marked row may be below the edge of a list that scrolls. */}
          {queue.length > ROWS_IN_VIEW && fresh.length > 0 ? <DockNewMark /> : null}
        </span>
        <button type="button" data-dock-defer="" onClick={onDefer} className={UTILITY_BTN_CLASS}>{t("dock.defer.notNow")}</button>
      </div>
      <ul aria-label={t("dock.pager.aria")} data-dock-pending-list="" onKeyDown={onKeyDown} className="max-h-40 overflow-y-auto px-1">
        {queue.map((entry, index) => {
          const active = index === activeIndex;
          const summary = goatBotPreviewText(dockQueueSummary(entry));
          return (
            <li key={entry.requestId}>
              <button
                ref={handOnFocus}
                type="button"
                data-dock-pending-row={entry.requestId}
                aria-current={active ? "true" : undefined}
                tabIndex={active ? 0 : -1}
                onClick={() => onSelect(index)}
                className={cn(
                  "flex h-8 w-full min-w-0 cursor-pointer items-center gap-2 rounded-(--radius-control) px-2 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
                  active ? "bg-(--raised-row-selected)" : "hover:bg-(--raised-row-hover)",
                )}
              >
                <span className="shrink-0 font-medium text-foreground">{t(DOCK_QUEUE_TYPE_LABEL_KEYS[entry.kind])}</span>
                <span className="min-w-0 flex-1 truncate text-muted-foreground">{summary}</span>
                {fresh.includes(entry.requestId) ? <DockNewMark /> : null}
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
