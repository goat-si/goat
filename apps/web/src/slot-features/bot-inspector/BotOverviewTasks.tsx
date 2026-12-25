// Bot Home Overview > Tasks priority list: single flat list sorted needs_you -> failed -> running -> done
// (newest first within each group), with quiet remote peer pills, strict 2-line rows, and done-row collapse after 2 items. The list says
// whether it is still loading, out of reach (saved cards) or settled, so a loading list never reads as empty (UX-STATE-01).
import { lazy, Suspense, useEffect, useId, useState, type ReactNode } from "react";
import { botTaskPullRequestsSpokenLabel, V1BotTaskPullRequestChips } from "../../surfaces.ts";
import { HintTooltip } from "../../HintTooltip.tsx";
import { DropdownMenu, DropdownMenuTrigger, DropdownMenuContent, DropdownMenuItem } from "../../components/ui/menu.tsx";
import { botTaskCanDelete, deleteBotTask } from "../../host/botTaskDelete.ts";
import { botTaskBucket, sortBotTasks, type BotTaskBucket } from "../../host/cardSelectors.ts";
import { threadKey } from "../../host/threadIdentity.ts";
import type { BotWorkRow } from "@goat2/contracts-rs";
import type { ThreadCard } from "../../host/wire.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { localizeDurationText } from "../../durationText.ts";
import { duration, shortTime } from "../../lib/format.ts";
import { visibleInterval } from "../../lib/visibleInterval.ts";
import * as P from "../../paper/parts.tsx";
import { ChevronRightIcon, ComputerChromeIcon } from "../../bot-home/BotChromeChips.tsx";
import { useBotHomeCopy } from "../../bot-home/copy.ts";
import type { TaskListState } from "../../bot-home/taskListState.ts";
import type { TaskRowMenu } from "../../feature-sdk/slots.ts";
import { VisibleSpin } from "./VisibleSpin.tsx";
import { ArrowRightLeftIcon, EllipsisIcon } from "../../components/solar/index.tsx";
import "../../bot-home/botHome.css";
import type { HostClient } from "../../host/client.ts";
import "../../i18n/groups/board.ts";

// A task handed off on the bot's board (Cycle 06): its detail loads only when opened.
const LazyBoardHandoffDetail = lazy(() => import("./BoardHandoffDetail.tsx"));

const FONT = 'var(--font-sans)';
/** The run ended because the bot's tools were narrowed (run.finished stoppedBy tools_changed, goat2_p7_host_events S1). */
const toolsChanged = (card: ThreadCard) => !card.activeRunId && card.latestRunOutcome === "tools_changed";
/** Ledger states that are not moving: the row shows them with a still glyph, never the spinner. */
const STILL_STATES = new Set(["queued", "no_progress", "waiting_reset"]);
/** ThreadCard.pullRequests (wire only, goat2_pr_card_state); absent from hosts that do not send it yet. */
type TaskCardWithPullRequests = ThreadCard & {
  readonly pullRequests?: ReadonlyArray<{ readonly repository: string; readonly number: number; readonly state: string; readonly watching?: boolean | undefined }>;
};
export const BOT_TASKS_DONE_LIMIT = 2;
const SKELETON_ROWS = 3;

/** Known structure, unknown content: rows shaped like task rows, static (no shimmer to stop under reduced motion). */
function TasksSkeleton({ label }: { readonly label: string }) {
  const bar = (width: string, height: number) => (
    <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: "max(0px, calc(var(--radius-mark) - 2px))", display: "block", height, width }} />
  );
  return (
    <div className="bh-group-card" data-tasks-loading="" role="status" aria-label={label} aria-busy="true">
      {Array.from({ length: SKELETON_ROWS }, (_, i) => (
        <div
          key={i}
          aria-hidden="true"
          className="bh-group-row"
          data-divider={i > 0 ? "true" : undefined}
        >
          <span style={{ backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", borderRadius: 999, flexShrink: 0, height: 14, width: 14 }} />
          <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4 }}>
            {bar(i === 1 ? "58%" : "72%", 12)}
            {bar("36%", 10)}
          </span>
        </div>
      ))}
    </div>
  );
}

function TaskStatusGlyph({ bucket, still }: { readonly bucket: BotTaskBucket; readonly still?: string | undefined }) {
  if (still !== undefined) {
    return (
      <span data-task-glyph={still} aria-hidden="true" style={{ display: "inline-flex", flexShrink: 0, opacity: 0.55 }}>
        <P.TaskRunningIcon />
      </span>
    );
  }
  if (bucket === "needs_you") {
    return (
      <span
        data-task-glyph="needs_you"
        aria-hidden="true"
        style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, height: 14, justifyContent: "center", width: 14 }}
      >
        <svg width="14" height="14" viewBox="0 0 16 16" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: 0 }}>
          <circle cx="8" cy="8" r="6" fill="none" stroke="var(--signal-needs)" strokeWidth="1.75" style={{ opacity: 0.3 }} />
          <circle cx="8" cy="8" r="3.5" fill="var(--signal-needs)" />
        </svg>
      </span>
    );
  }
  if (bucket === "failed") {
    return (
      <span
        data-task-glyph="failed"
        aria-hidden="true"
        style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, height: 14, justifyContent: "center", width: 14 }}
      >
        <svg width="14" height="14" viewBox="0 0 16 16" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: 0 }}>
          <circle cx="8" cy="8" r="6" fill="none" stroke="var(--goat2-danger, #D83A3A)" strokeWidth="1.75" />
          <path d="M8 4.75v3.75" fill="none" stroke="var(--goat2-danger, #D83A3A)" strokeWidth="1.75" strokeLinecap="round" />
          <circle cx="8" cy="11.25" r="0.95" fill="var(--goat2-danger, #D83A3A)" />
        </svg>
      </span>
    );
  }
  if (bucket === "running") {
    return (
      <VisibleSpin data-task-glyph="running">
        <P.TaskRunningIcon />
      </VisibleSpin>
    );
  }
  return (
    <span data-task-glyph="done" aria-hidden="true" style={{ display: "inline-flex", flexShrink: 0 }}>
      <P.TaskDoneIcon />
    </span>
  );
}

export function BotOverviewTasks({
  tasks,
  work,
  childTimes,
  now,
  onOpenTask,
  listState = "ready",
  heading,
  headingIcon,
  onTaskMenu,
  handoffs, client, botThreadId,
  recoveryEnabled = false,
  allDone = false,
}: {
  readonly handoffs?: ReadonlyMap<string, string>;
  readonly client?: HostClient;
  readonly botThreadId?: string | null;
  /** True when this host keeps a deleted thread for 7 days, so a local task can also be removed for good. */
  readonly recoveryEnabled?: boolean | undefined;
  /** Lists every finished task (the person filtered to Done) instead of the first two and a "show more". */
  readonly allDone?: boolean | undefined;
  readonly tasks: ReadonlyArray<ThreadCard>;
  /** The bot's work ledger rows (goat2_p7_host_events S5), only when the host keeps the ledger (host_status.botWorkLedger):
   * they name states a card cannot (queued, no progress, waiting for a usage reset) and the deliverables done. */
  readonly work?: ReadonlyArray<BotWorkRow> | undefined;
  readonly childTimes?: ReadonlyMap<string, string>;
  readonly now: Date;
  /** Gets the store key of the task (threadKey: machine-scoped for a remote card), never the bare card.id. */
  readonly onOpenTask: (threadId: string) => void;
  /** loading: cards not caught up yet; offline: the host is out of reach, the cards are the saved ones. */
  readonly listState?: TaskListState;
  /** The section's name when it lists something other than the bot's tasks (Slack & channels); default Tasks. */
  readonly heading?: string | undefined;
  /** A mark before the heading (the Slack logo for Slack & channels). */
  readonly headingIcon?: ReactNode;
  /** A row's context menu (#5893: Open, Archive, Delete), by store key, told whether the task runs; none without it. */
  readonly onTaskMenu?: TaskRowMenu | undefined;
}) {
  const webT = useWebT();
  const locale = useWebLocale();
  const copy = useBotHomeCopy();
  const titleId = useId();
  const [showAllDone, setShowAllDone] = useState(false);
  const [deleteFeedback, setDeleteFeedback] = useState<string | null>(null);
  const [selected, setSelected] = useState<{ key: string; memberId: string; button: HTMLButtonElement } | null>(null);

  const sorted = sortBotTasks(tasks);
  // A ledger row belongs to the card with its thread id on its machine: a remote card (machine set) takes only a row naming
  // that machine, so a same-id twin on another machine never borrows it (review P2).
  const rows = work ?? [];
  const rowOf = (card: ThreadCard): BotWorkRow | undefined =>
    rows.find((row) => row.threadId === card.id && (card.machine ? row.machine === card.machine.name : true));
  const matched = new Set<BotWorkRow>();
  for (const card of tasks) { const row = rowOf(card); if (row) matched.add(row); }
  // Work the list has no card for (queued for a free lane, or a worker whose card is not here): listed, not openable.
  const ledgerOnly = rows.filter((row) => !matched.has(row) && row.state !== "done");
  const activeRows: Array<{ card: ThreadCard; bucket: Exclude<BotTaskBucket, "done"> }> = [];
  const doneRows: ThreadCard[] = [];
  for (const card of sorted) {
    const bucket = botTaskBucket(card);
    if (bucket === "done") doneRows.push(card);
    else activeRows.push({ card, bucket });
  }

  const hasRunning = activeRows.some((row) => row.bucket === "running");
  const baseNowMs = now.getTime();
  const [elapsedTickMs, setElapsedTickMs] = useState(0);

  // ratchet-allow react-effect-hooks -- ticks live elapsed duration every second while a running task row is visible
  useEffect(() => {
    setElapsedTickMs(0);
    if (!hasRunning) return;
    // Ticks only while the page shows; showing it again restarts the tick without an extra one.
    return visibleInterval(() => setElapsedTickMs((prev) => prev + 1000), 1000, { onShow: () => undefined });
  }, [hasRunning, baseNowMs]);

  const hiddenDoneCount = allDone ? 0 : Math.max(0, doneRows.length - BOT_TASKS_DONE_LIMIT);
  const visibleDone = allDone || showAllDone ? doneRows : doneRows.slice(0, BOT_TASKS_DONE_LIMIT);
  const visibleRows: Array<{ card: ThreadCard; bucket: BotTaskBucket }> = [
    ...activeRows,
    ...visibleDone.map((card) => ({ card, bucket: "done" as const })),
  ];
  const effectiveNow = elapsedTickMs > 0 ? new Date(baseNowMs + elapsedTickMs) : now;
  const nowIso = effectiveNow.toISOString();

  const statusLabel = (bucket: BotTaskBucket): string => {
    switch (bucket) {
      case "needs_you":
        return webT("botHome.tasks.statusNeedsYou");
      case "failed":
        return webT("botHome.tasks.statusFailed");
      case "running":
        return webT("botHome.tasks.statusRunning");
      case "done":
        return webT("botHome.tasks.statusDone");
    }
  };

  /** The ledger's word for work that is not moving (queued, no progress, waiting for a usage reset), else null. */
  const ledgerStateText = (row: BotWorkRow | undefined): string | null => {
    switch (row?.state) {
      case "queued":
        return webT("botHome.work.queued");
      case "no_progress":
        return webT("botHome.work.noProgress", { duration: localizeDurationText(duration(row.since, nowIso), locale) });
      case "waiting_reset":
        return row.resumeAt
          ? webT("botHome.work.waitingResetUntil", { time: shortTime(row.resumeAt, now).toLowerCase() })
          : webT("botHome.work.waitingReset");
      default:
        return null;
    }
  };
  /** A running card the ledger says is not moving; or a needs_you card the host holds for a usage reset (its open
   * usage-limit request is what makes it needs_you, watchdog.rs; review P1). Other needs_you cards keep Needs you. */
  const stillRow = (card: ThreadCard, bucket: BotTaskBucket): BotWorkRow | undefined => {
    const row = rowOf(card);
    if (bucket === "running" && row && STILL_STATES.has(row.state)) return row;
    if (bucket === "needs_you" && row?.state === "waiting_reset") return row;
    return undefined;
  };
  const stillText = (card: ThreadCard, bucket: BotTaskBucket): string | null => ledgerStateText(stillRow(card, bucket));
  const deliverablesOf = (row: BotWorkRow | undefined): string | null =>
    row?.deliverables ? webT("botHome.work.deliverables", { done: row.deliverables.done, total: row.deliverables.total }) : null;
  const deliverablesText = (card: ThreadCard): string | null => deliverablesOf(rowOf(card));
  const rowMeta = (card: ThreadCard, bucket: BotTaskBucket): string => {
    const meta = stillText(card, bucket) ?? baseMeta(card, bucket);
    const d = deliverablesText(card);
    return d ? (meta ? `${meta} · ${d}` : d) : meta;
  };
  const baseMeta = (card: ThreadCard, bucket: BotTaskBucket): string => {
    const label = statusLabel(bucket);
    if (bucket === "running") {
      return card.activeRunStartedAt ? `${label} · ${localizeDurationText(duration(card.activeRunStartedAt, nowIso), locale)}` : label;
    }
    if (bucket === "done") {
      const when = childTimes?.get(card.id) ?? shortTime(card.updatedAt, now).toLowerCase();
      // goat2_p7_host_events S1: narrowing the bot's tools ended this run; the row says so (Work Peek shows the reason).
      if (toolsChanged(card)) return when ? `${rowLabel(card, bucket)} · ${when}` : rowLabel(card, bucket);
      return when;
    }
    const when = shortTime(card.updatedAt, now).toLowerCase();
    return when ? `${label} · ${when}` : label;
  };
  const rowLabel = (card: ThreadCard, bucket: BotTaskBucket): string =>
    bucket === "done" && toolsChanged(card) ? webT("botHome.tasks.statusToolsChanged") : statusLabel(bucket);

  const total = sorted.length + ledgerOnly.length;
  const loadingEmpty = listState === "loading" && total === 0;
  return (
    <section aria-labelledby={titleId} className="bh-inspector-section">
      <div className="bh-section-header">
        <div className="bh-section-head-left">
          {headingIcon ? <span aria-hidden="true" style={{ display: "inline-flex", marginRight: 6 }}>{headingIcon}</span> : null}
          <h3 id={titleId} className="bh-section-label">{heading ?? webT("botHome.tasks.title")}</h3>
        </div>
        {!loadingEmpty && total > 0 ? <span className="bh-section-count">{total}</span> : null}
      </div>
      {deleteFeedback ? <div role="alert" className="bh-group-status-bar">{deleteFeedback}</div> : null}
      {loadingEmpty ? (
        <TasksSkeleton label={copy.tasksLoading} />
      ) : listState === "offline" && total === 0 ? (
        <div className="bh-group-card">
          <div data-tasks-offline="" role="status" className="bh-group-empty">{copy.tasksOffline}</div>
        </div>
      ) : total === 0 ? (
        <div className="bh-group-card">
          <div data-tasks-empty="" className="bh-group-empty">{webT("botHome.tasks.empty")}</div>
        </div>
      ) : (
        <div className="bh-group-card" data-bot-tasks-list="">
          {listState === "offline" ? <div data-tasks-offline="" role="status" className="bh-group-status-bar">{copy.tasksOfflineSaved}</div> : null}
          {ledgerOnly.map((row, idx) => {
            const state = ledgerStateText(row) ?? (row.state === "waiting_for_you" ? webT("botHome.tasks.statusNeedsYou") : webT("botHome.tasks.statusRunning"));
            const meta = [state, row.machine, deliverablesOf(row)].filter(Boolean).join(" · ");
            return (
              <div
                key={"ledger:" + row.workKey}
                className="bh-group-row"
                data-divider={idx > 0 ? "true" : undefined}
                data-task-ledger={row.workKey}
                {...(row.state === "queued" ? { "data-task-queued": row.workKey } : {})}
                aria-label={[row.title, meta].filter(Boolean).join(", ")}
              >
                <TaskStatusGlyph bucket={row.state === "waiting_for_you" ? "needs_you" : "running"} still={STILL_STATES.has(row.state) ? row.state : undefined} />
                <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 1, minWidth: 0 }}>
                  <span style={{ color: "var(--goat2-ink, #0D0D0D)", fontFamily: FONT, fontSize: 13, fontWeight: 500, lineHeight: "17px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{row.title}</span>
                  <span style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: FONT, fontSize: 12, lineHeight: "16px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{meta}</span>
                </span>
              </div>
            );
          })}
          {visibleRows.map(({ card, bucket: listBucket }, idx) => {
            // The ledger knows of an open ask the card does not show yet (watchdog.rs waiting_for_you): Needs you.
            const bucket: BotTaskBucket = listBucket === "running" && rowOf(card)?.state === "waiting_for_you" ? "needs_you" : listBucket;
            // A remote card lives under its machine-scoped key; a bare id would open (or stop) a same-id local task.
            const key = threadKey(card.id, card.machine);
            const peerName = card.machine?.name?.trim() || null;
            const meta = rowMeta(card, bucket);
            const still = stillText(card, bucket);
            const label = [still ?? rowLabel(card, bucket), deliverablesText(card)].filter(Boolean).join(" · ");
            const metaColor =
              bucket === "needs_you"
                ? "var(--signal-needs)"
                : bucket === "failed"
                  ? "var(--goat2-danger, #D83A3A)"
                  : "var(--goat2-muted, #5D5D5D)";
            return (
              <div key={key} className="bh-task-action-row" data-divider={ledgerOnly.length > 0 || idx > 0 ? "true" : undefined}>
              <HintTooltip label={card.title}>
                <button
                  type="button"
                  className="bh-group-row"
                  data-task={key}
                  data-task-status={bucket}
                  aria-label={[card.title, label, peerName, botTaskPullRequestsSpokenLabel((card as TaskCardWithPullRequests).pullRequests, locale)].filter(Boolean).join(", ")}
                  onClick={() => onOpenTask(key)}
                  onContextMenu={onTaskMenu ? (e) => { e.preventDefault(); onTaskMenu(key, bucket === "running" || Boolean(card.activeRunId), { x: e.clientX, y: e.clientY }); } : undefined}
                  onKeyDown={onTaskMenu ? (e) => {
                    // Shift+F10 or the ContextMenu key opens the same menu under the row (macOS has no ContextMenu key).
                    if (e.key !== "ContextMenu" && !(e.shiftKey && e.key === "F10")) return;
                    e.preventDefault();
                    const at = e.currentTarget.getBoundingClientRect();
                    onTaskMenu(key, bucket === "running" || Boolean(card.activeRunId), { x: at.left, y: at.bottom });
                  } : undefined}
                >
                  <TaskStatusGlyph bucket={bucket} still={still !== null ? stillRow(card, bucket)?.state : undefined} />
                  <span
                    style={{
                      boxSizing: "border-box",
                      display: "flex",
                      flex: "1 1 0%",
                      flexDirection: "column",
                      gap: 2,
                      minWidth: 0,
                    }}
                  >
                    <span
                      style={{
                        alignItems: "center",
                        display: "flex",
                        gap: 6,
                        minWidth: 0,
                      }}
                    >
                      <span
                        style={{
                          color: "var(--goat2-ink, #0D0D0D)",
                          flex: "1 1 auto",
                          fontFamily: FONT,
                          fontSize: 13,
                          fontWeight: 500,
                          lineHeight: "17px",
                          minWidth: 0,
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {card.title}
                      </span>
                      {peerName ? (
                        <HintTooltip label={peerName}>
                        <span
                            className="bh-fact"
                            data-task-peer=""
                            style={{ maxWidth: 124 }}
                          >
                            <ComputerChromeIcon size={12} />
                            <span className="bh-fact-text">{peerName}</span>
                          </span>
                      </HintTooltip>
                      ) : null}
                    </span>
                    <span className="bh-task-subline" data-task-subline="">
                      <span
                        className="bh-tabular bh-task-meta"
                        data-task-meta=""
                        style={{ color: metaColor }}
                      >
                        {meta}
                      </span>
                      {(card as TaskCardWithPullRequests).pullRequests?.length ? (
                        <>
                          {meta ? <span className="bh-task-subline-sep" aria-hidden="true">·</span> : null}
                          <span className="bh-task-pr-inline">
                            <V1BotTaskPullRequestChips
                              pullRequests={(card as TaskCardWithPullRequests).pullRequests}
                              compactSingleLine
                            />
                          </span>
                        </>
                      ) : null}
                    </span>
                  </span>
                  <span className="bh-row-chevron" aria-hidden="true">
                    <ChevronRightIcon size={13} />
                  </span>
                </button>
              </HintTooltip>
              {!card.machine && handoffs?.has(card.id) && client && botThreadId ? (
                <HintTooltip label={webT("board.handoff")}>
                  <button type="button" className="goat2-btn goat2-btn--icon" aria-label={webT("board.handoff") + ": " + card.title} data-task-handoff={key}
                    onClick={(event) => setSelected({ key, memberId: handoffs.get(card.id) ?? "", button: event.currentTarget })}>
                    <ArrowRightLeftIcon size={14} aria-hidden="true" />
                  </button>
                </HintTooltip>
              ) : null}
              {client ? <DropdownMenu>
                <DropdownMenuTrigger className="bh-task-actions" aria-label={webT("botHome.tasks.actions", { title: card.title })} data-task-actions={key}><EllipsisIcon aria-hidden="true" /></DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem data-task-delete={key} onClick={() => {
                    setDeleteFeedback(null);
                    void deleteBotTask({ client, card, mode: "recover" }).then((result) => {
                      if (result.status === "error" || result.status === "stop") setDeleteFeedback(result.message);
                    });
                  }}>{webT("botHome.tasks.delete")}</DropdownMenuItem>
                  {recoveryEnabled && !card.machine && botTaskCanDelete(card) ? <DropdownMenuItem data-task-delete-permanent={key} onClick={() => {
                    setDeleteFeedback(null);
                    void deleteBotTask({ client, card, mode: "permanent" }).then((result) => {
                      if (result.status === "error" || result.status === "stop") setDeleteFeedback(result.message);
                    });
                  }}>{webT("botHome.tasks.deletePermanent")}</DropdownMenuItem> : null}
                </DropdownMenuContent>
              </DropdownMenu> : null}
              </div>
            );
          })}
          {hiddenDoneCount > 0 ? (
            <button
              type="button"
              className="bh-group-footer"
              data-tasks-done-toggle=""
              aria-expanded={showAllDone}
              onClick={() => setShowAllDone((v) => !v)}
            >
              {showAllDone
                ? webT("botHome.tasks.hideDone")
                : webT("botHome.tasks.showDone", { count: hiddenDoneCount })}
            </button>
          ) : null}
        </div>
      )}
      {selected && client && botThreadId ? <Suspense fallback={null}><LazyBoardHandoffDetail client={client} boardId={"brd_" + botThreadId} memberId={selected.memberId} onClose={() => { selected.button.focus(); setSelected(null); }} /></Suspense> : null}
    </section>
  );
}
