// Bot Home Overview > Tasks priority list: single flat list sorted needs_you -> failed -> running -> done
// (newest first within each group), with quiet remote peer pills and done-row collapse after 5 items.
import { useEffect, useState } from "react";
import { botTaskBucket, sortBotTasks, type BotTaskBucket } from "../host/cardSelectors.ts";
import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { duration, shortTime } from "../lib/format.ts";
import * as P from "../paper/parts.tsx";

const FONT = '"SF Pro", system-ui, sans-serif';
export const BOT_TASKS_DONE_LIMIT = 5;

function TaskStatusGlyph({ bucket }: { readonly bucket: BotTaskBucket }) {
  if (bucket === "needs_you") {
    return (
      <span
        data-task-glyph="needs_you"
        aria-hidden="true"
        style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, height: 14, justifyContent: "center", width: 14 }}
      >
        <svg width="14" height="14" viewBox="0 0 16 16" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: 0 }}>
          <circle cx="8" cy="8" r="6" fill="none" stroke="var(--goat2-accent-blue, #0169CC)" strokeWidth="1.75" style={{ opacity: 0.3 }} />
          <circle cx="8" cy="8" r="3.5" fill="var(--goat2-accent-blue, #0169CC)" />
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
      <span data-spin="" data-task-glyph="running" aria-hidden="true" style={{ display: "inline-flex", flexShrink: 0 }}>
        <P.TaskRunningIcon />
      </span>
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
  childTimes,
  now,
  onOpenTask,
}: {
  readonly tasks: ReadonlyArray<ThreadCard>;
  readonly childTimes?: ReadonlyMap<string, string>;
  readonly now: Date;
  readonly onOpenTask: (threadId: string) => void;
}) {
  const webT = useWebT();
  const [showAllDone, setShowAllDone] = useState(false);

  const sorted = sortBotTasks(tasks);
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
    let timer: ReturnType<typeof setInterval> | null = null;
    const stop = () => {
      if (timer !== null) {
        clearInterval(timer);
        timer = null;
      }
    };
    const start = () => {
      stop();
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      timer = setInterval(() => {
        setElapsedTickMs((prev) => prev + 1000);
      }, 1000);
    };
    start();
    const onVisibility = () => {
      if (document.visibilityState === "hidden") stop();
      else start();
    };
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onVisibility);
    }
    return () => {
      stop();
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onVisibility);
      }
    };
  }, [hasRunning, baseNowMs]);

  const hiddenDoneCount = Math.max(0, doneRows.length - BOT_TASKS_DONE_LIMIT);
  const visibleDone = showAllDone ? doneRows : doneRows.slice(0, BOT_TASKS_DONE_LIMIT);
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

  const rowMeta = (card: ThreadCard, bucket: BotTaskBucket): string => {
    const label = statusLabel(bucket);
    if (bucket === "running") {
      return card.activeRunStartedAt ? `${label} · ${duration(card.activeRunStartedAt, nowIso)}` : label;
    }
    if (bucket === "done") {
      return childTimes?.get(card.id) ?? shortTime(card.updatedAt, now).toLowerCase();
    }
    const when = shortTime(card.updatedAt, now).toLowerCase();
    return when ? `${label} · ${when}` : label;
  };

  return (
    <P.PanelSectionCount label={webT("botHome.tasks.title")} count={sorted.length}>
      {sorted.length === 0 ? (
        <div
          data-tasks-empty=""
          style={{
            color: "var(--goat2-muted, #5D5D5D)",
            fontFamily: FONT,
            fontSize: 12,
            lineHeight: "16px",
            padding: "6px 8px",
          }}
        >
          {webT("botHome.tasks.empty")}
        </div>
      ) : (
        <div data-bot-tasks-list="" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          {visibleRows.map(({ card, bucket }) => {
            const peerName = card.machine?.name?.trim() || null;
            const meta = rowMeta(card, bucket);
            const label = statusLabel(bucket);
            const metaColor =
              bucket === "needs_you"
                ? "var(--goat2-accent-blue, #0169CC)"
                : bucket === "failed"
                  ? "var(--goat2-danger, #D83A3A)"
                  : "var(--goat2-muted, #5D5D5D)";
            return (
              <button
                key={card.id}
                type="button"
                data-task={card.id}
                data-task-status={bucket}
                aria-label={peerName ? `${card.title}, ${label}, ${peerName}` : `${card.title}, ${label}`}
                title={card.title}
                onClick={() => onOpenTask(card.id)}
                style={{
                  alignItems: "center",
                  appearance: "none",
                  background: "transparent",
                  border: "none",
                  borderRadius: 6,
                  boxSizing: "border-box",
                  cursor: "pointer",
                  display: "flex",
                  flexShrink: 0,
                  gap: 10,
                  minHeight: 44,
                  padding: "4px 8px",
                  textAlign: "left",
                  width: "100%",
                }}
              >
                <TaskStatusGlyph bucket={bucket} />
                <span
                  style={{
                    boxSizing: "border-box",
                    display: "flex",
                    flex: "1 1 0%",
                    flexDirection: "column",
                    gap: 1,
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
                        lineHeight: "16px",
                        minWidth: 0,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {card.title}
                    </span>
                    {peerName ? (
                      <span
                        data-task-peer=""
                        title={peerName}
                        style={{
                          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                          border: "1px solid var(--goat2-border, #ECECEC)",
                          borderRadius: 999,
                          color: "var(--goat2-muted, #5D5D5D)",
                          flexShrink: 0,
                          fontFamily: FONT,
                          fontSize: 11,
                          lineHeight: "14px",
                          maxWidth: 108,
                          overflow: "hidden",
                          padding: "1px 6px",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {peerName}
                      </span>
                    ) : null}
                  </span>
                  <span
                    data-task-meta=""
                    style={{
                      color: metaColor,
                      fontFamily: FONT,
                      fontSize: 12,
                      lineHeight: "16px",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {meta}
                  </span>
                </span>
              </button>
            );
          })}
          {hiddenDoneCount > 0 ? (
            <button
              type="button"
              data-tasks-done-toggle=""
              aria-expanded={showAllDone}
              onClick={() => setShowAllDone((v) => !v)}
              style={{
                alignItems: "center",
                appearance: "none",
                background: "transparent",
                border: "none",
                borderRadius: 6,
                boxSizing: "border-box",
                color: "var(--goat2-muted, #5D5D5D)",
                cursor: "pointer",
                display: "flex",
                fontFamily: FONT,
                fontSize: 12,
                fontWeight: 500,
                height: 28,
                justifyContent: "flex-start",
                padding: "0 8px",
                textAlign: "left",
                width: "100%",
              }}
            >
              {showAllDone
                ? webT("botHome.tasks.hideDone")
                : webT("botHome.tasks.showDone", { count: hiddenDoneCount })}
            </button>
          ) : null}
        </div>
      )}
    </P.PanelSectionCount>
  );
}
