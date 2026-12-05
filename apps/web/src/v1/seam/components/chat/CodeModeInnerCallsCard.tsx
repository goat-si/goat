import { useWebT } from "../../../../i18n/index.ts";
// Seam: renders the decomposed inner GOAT tool calls executed inside a Universal Code Mode
// (`goat_run`) cell directly beneath the parent WorkLogRow.
import { use, useState } from "react";
import type { CodeRunInnerCall } from "@goat2/contracts-rs";
import {
  ChevronDownIcon,
  ChevronRightIcon,
  CircleCheckIcon,
  CircleXIcon,
  CodeIcon,
  LoaderCircleIcon,
  TriangleAlertIcon,
} from "../../../components/solar";
import { Badge } from "../../../components/ui/badge";
import { cn } from "../../../lib/utils";
import { ToolRowDecorationsContext } from "../../goat2/timeline/toolRowDecorations.ts";

const INLINE_EXPAND_THRESHOLD = 8;

type NormalizedCallStatus = "running" | "completed" | "failed" | "needs_human" | "stopped";

function normalizeCallStatus(status: string): NormalizedCallStatus {
  const lower = status.trim().toLowerCase();
  if (lower === "running" || lower === "in_progress" || lower === "inprogress" || lower === "pending") {
    return "running";
  }
  if (lower === "needs_human" || lower === "needshuman" || lower === "waiting") {
    return "needs_human";
  }
  if (lower === "stopped" || lower === "aborted" || lower === "cancelled" || lower === "canceled") {
    return "stopped";
  }
  if (lower === "failed" || lower === "error" || lower === "denied") {
    return "failed";
  }
  return "completed";
}

function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
  const mins = Math.floor(seconds / 60);
  const rem = Math.round(seconds % 60);
  return rem === 0 ? `${mins}m` : `${mins}m ${rem}s`;
}

function CallStatusIcon({ status }: { readonly status: NormalizedCallStatus }) {
  switch (status) {
    case "running":
      return (
        <LoaderCircleIcon
          aria-hidden="true"
          className="size-3 shrink-0 animate-spin text-info-foreground"
        />
      );
    case "failed":
      return <CircleXIcon aria-hidden="true" className="size-3 shrink-0 text-destructive" />;
    case "needs_human":
      return (
        <TriangleAlertIcon aria-hidden="true" className="size-3 shrink-0 text-warning-foreground" />
      );
    case "stopped":
      return (
        <span
          aria-hidden="true"
          data-code-mode-stopped-icon=""
          className="inline-block size-2 shrink-0 rounded-xs bg-muted-foreground/60"
        />
      );
    case "completed":
      return <CircleCheckIcon aria-hidden="true" className="size-3 shrink-0 text-success-foreground" />;
  }
}

function hasCallDetail(call: CodeRunInnerCall): boolean {
  return Boolean(call.argsSummary?.trim() || call.summary?.trim() || call.errorCode?.trim());
}

export function CodeModeInnerCallsCard({ itemId }: { readonly itemId: string | undefined }) {
  const t = useWebT();
  const decoration = use(ToolRowDecorationsContext).get(itemId ?? "");
  const innerCalls = decoration?.innerCalls;
  const [listOpenOverride, setListOpenOverride] = useState<boolean | null>(null);
  const [expandedRows, setExpandedRows] = useState<Readonly<Record<number, boolean>>>({});

  if (innerCalls === undefined || innerCalls.length === 0) return null;

  const totalCount =
    decoration?.innerCallsTotal !== undefined && decoration.innerCallsTotal > innerCalls.length
      ? decoration.innerCallsTotal
      : innerCalls.length;
  const truncated = totalCount > innerCalls.length;

  let runningCount = 0;
  let failedCount = 0;
  let needsHumanCount = 0;
  let stoppedCount = 0;
  for (const call of innerCalls) {
    const status = normalizeCallStatus(call.status);
    if (status === "running") runningCount += 1;
    else if (status === "failed") failedCount += 1;
    else if (status === "needs_human") needsHumanCount += 1;
    else if (status === "stopped") stoppedCount += 1;
  }

  const defaultOpen = runningCount > 0 || innerCalls.length <= INLINE_EXPAND_THRESHOLD;
  const listOpen = listOpenOverride ?? defaultOpen;

  const headerLabel = truncated
    ? t(totalCount === 1 ? "chat.callsHeaderTruncatedOne" : "chat.callsHeaderTruncatedOther", { shown: innerCalls.length, total: totalCount })
    : t(totalCount === 1 ? "chat.callsHeaderOne" : "chat.callsHeaderOther", { count: totalCount });

  const toggleRow = (index: number) => {
    setExpandedRows((prev) => ({ ...prev, [index]: !prev[index] }));
  };

  return (
    <div
      className="ms-7 mt-1 mb-1 flex min-w-0 flex-col rounded-lg border border-border/60 bg-card/40 text-xs text-foreground"
      data-code-mode-inner-calls=""
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
    >
      <button
        type="button"
        aria-expanded={listOpen}
        data-code-mode-inner-calls-toggle=""
        className="flex w-full cursor-pointer items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-left text-2xs font-medium text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
        onClick={() => setListOpenOverride(!listOpen)}
      >
        <span className="flex min-w-0 flex-wrap items-center gap-1.5">
          <CodeIcon aria-hidden="true" className="size-3 shrink-0 text-muted-foreground" />
          <span className="text-foreground/90 tabular-nums">{headerLabel}</span>
          {runningCount > 0 ? (
            <Badge size="sm" variant="info" data-code-mode-status="running">
              {t(runningCount === 1 ? "chat.callsRunningOne" : "chat.callsRunningOther", { count: runningCount })}
            </Badge>
          ) : null}
          {failedCount > 0 ? (
            <Badge size="sm" variant="error" data-code-mode-status="failed">
              {t(failedCount === 1 ? "chat.callsFailedOne" : "chat.callsFailedOther", { count: failedCount })}
            </Badge>
          ) : null}
          {needsHumanCount > 0 ? (
            <Badge size="sm" variant="warning" data-code-mode-status="needs_human">
              {t(needsHumanCount === 1 ? "chat.callsInputOne" : "chat.callsInputOther", { count: needsHumanCount })}
            </Badge>
          ) : null}
          {stoppedCount > 0 ? (
            <Badge size="sm" variant="secondary" data-code-mode-status="stopped">
              {t(stoppedCount === 1 ? "chat.callsStoppedOne" : "chat.callsStoppedOther", { count: stoppedCount })}
            </Badge>
          ) : null}
        </span>
        <ChevronDownIcon
          aria-hidden="true"
          className={cn("size-3.5 shrink-0 transition-transform", listOpen && "rotate-180")}
        />
      </button>

      {listOpen ? (
        <div
          data-code-mode-inner-calls-list=""
          className="divide-y divide-border/40 border-t border-border/50"
        >
          {innerCalls.map((call, index) => {
            const status = normalizeCallStatus(call.status);
            const expandable = hasCallDetail(call);
            const rowExpanded = expandedRows[index] === true;
            const preview = call.summary?.trim() || (status === "failed" ? call.errorCode?.trim() : undefined);
            const duration =
              typeof call.durationMs === "number" &&
              Number.isFinite(call.durationMs) &&
              call.durationMs >= 0
                ? formatDuration(call.durationMs)
                : null;

            const rowContent = (
              <>
                <CallStatusIcon status={status} />
                <span className="shrink-0 font-mono text-2xs font-medium text-foreground/90">
                  {call.path}
                </span>
                {call.parallel === true ? (
                  <span
                    data-code-mode-parallel=""
                    aria-label={t("chat.parallelCall")}
                    className="inline-flex shrink-0 items-center rounded border border-border/70 bg-muted/60 px-1 text-2xs font-mono leading-tight text-muted-foreground"
                  >
                    ∥
                  </span>
                ) : null}
                {preview ? (
                  <span
                    className={cn(
                      "min-w-0 flex-1 truncate text-2xs",
                      status === "failed" && !call.summary?.trim()
                        ? "font-mono text-destructive/90"
                        : "text-muted-foreground",
                    )}
                  >
                    {preview}
                  </span>
                ) : (
                  <span className="min-w-0 flex-1" />
                )}
                {duration !== null ? (
                  <span
                    data-code-mode-call-duration=""
                    className="shrink-0 text-2xs text-muted-foreground tabular-nums"
                  >
                    {duration}
                  </span>
                ) : null}
                {expandable ? (
                  <ChevronRightIcon
                    aria-hidden="true"
                    className={cn(
                      "size-3 shrink-0 text-muted-foreground/70 transition-transform",
                      rowExpanded && "rotate-90",
                    )}
                  />
                ) : null}
              </>
            );

            return (
              <div
                key={`${call.path}-${index}`}
                data-code-mode-inner-call={call.path}
                data-code-mode-inner-call-status={status}
                className="flex min-w-0 flex-col"
              >
                {expandable ? (
                  <button
                    type="button"
                    aria-expanded={rowExpanded}
                    data-code-mode-inner-call-toggle={call.path}
                    className="flex w-full cursor-pointer items-center gap-1.5 px-2.5 py-1 text-left transition-colors hover:bg-muted/40 focus-visible:outline-2 focus-visible:outline-ring"
                    onClick={() => toggleRow(index)}
                  >
                    {rowContent}
                  </button>
                ) : (
                  <div className="flex w-full items-center gap-1.5 px-2.5 py-1">{rowContent}</div>
                )}

                {expandable && rowExpanded ? (
                  <div
                    data-code-mode-inner-call-detail=""
                    className="space-y-1 border-t border-border/30 bg-muted/25 px-3 py-1.5 text-2xs"
                  >
                    {call.argsSummary?.trim() ? (
                      <div className="flex min-w-0 flex-col gap-0.5">
                        <span className="font-medium text-muted-foreground">{t("chat.args")}</span>
                        <pre className="max-h-32 overflow-auto whitespace-pre-wrap break-words font-mono text-2xs text-foreground/90 select-text">
                          {call.argsSummary.trim()}
                        </pre>
                      </div>
                    ) : null}
                    {call.summary?.trim() ? (
                      <div className="flex min-w-0 flex-col gap-0.5">
                        <span className="font-medium text-muted-foreground">{t("botHome.peekResult")}</span>
                        <p className="whitespace-pre-wrap break-words text-foreground/90 select-text">
                          {call.summary.trim()}
                        </p>
                      </div>
                    ) : null}
                    {call.errorCode?.trim() ? (
                      <div className="flex min-w-0 items-center gap-1.5">
                        <span className="font-medium text-muted-foreground">{t("settings.developer.table.error")}</span>
                        <span className="font-mono text-destructive">{call.errorCode.trim()}</span>
                      </div>
                    ) : null}
                  </div>
                ) : null}
              </div>
            );
          })}

          {truncated ? (
            <div
              data-code-mode-truncated=""
              className="px-2.5 py-1 text-2xs text-muted-foreground tabular-nums"
            >
              {t(totalCount === 1 ? "chat.callsShowingOne" : "chat.callsShowingOther", { shown: innerCalls.length, total: totalCount })}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
