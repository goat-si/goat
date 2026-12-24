import { useWebLocale, useWebT } from "../../i18n/index.ts";
// Seam: renders the inner GOAT tool calls of a Universal Code Mode (`goat_run`) cell beneath the parent
// WorkLogRow as one quiet summary line (path chips, status words, total time) that opens into flat, indented
// sub-rows. Owner-approved design B + C (2026-12-09): no card box, no second header, no green success marks.
import { use, useState } from "react";
import type { CodeRunInnerCall } from "@goat2/contracts-rs";
import { ChevronRightIcon } from "../solar";
import { cn } from "../../lib/utils";
import { localizeDurationText } from "../../durationText.ts";
import { ToolRowDecorationsContext } from "../../timeline/toolRowDecorations.ts";
import { isRecord } from "~/lib/records.ts";

/** Path chips shown on the collapsed line before the `+N` chip; keeps the line from wrapping. */
const MAX_INLINE_CHIPS = 3;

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

function callDuration(call: CodeRunInnerCall): number | undefined {
  const ms = call.durationMs;
  return typeof ms === "number" && Number.isFinite(ms) && ms >= 0 ? ms : undefined;
}

/** Wall time of the listed calls: a run of consecutive parallel calls counts once, as its longest call. */
function totalDuration(calls: ReadonlyArray<CodeRunInnerCall>): number | undefined {
  let total = 0;
  let parallelMax = 0;
  let any = false;
  for (const call of calls) {
    const ms = callDuration(call);
    if (ms !== undefined) any = true;
    if (call.parallel === true) {
      parallelMax = Math.max(parallelMax, ms ?? 0);
      continue;
    }
    total += parallelMax + (ms ?? 0);
    parallelMax = 0;
  }
  return any ? total + parallelMax : undefined;
}

const PREFIXED_HEX_ID_RE = /\b([A-Za-z]{1,12}[_-])?([0-9a-f]{8})[0-9a-f]{8,}\b/giu;
const UUID_RE = /\b([0-9a-f]{8})-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/giu;

/** Shortens long opaque ids (`thr_2c33188d9bc5…`, UUIDs) to their first 8 hex digits. */
function shortenIds(text: string): string {
  return text
    .replace(UUID_RE, (_match, head: string) => `${head}…`)
    .replace(PREFIXED_HEX_ID_RE, (_match, prefix: string | undefined, head: string) => `${prefix ?? ""}${head}…`);
}

const PR_URL_RE = /\/(?:pull|pulls|issues|merge_requests)\/(\d+)(?:\D|$)/u;
const URL_KEYS = ["url", "prUrl", "pullRequestUrl", "htmlUrl", "issueUrl"] as const;
const NUMBER_KEYS = ["number", "prNumber", "pr", "pullRequest", "pullRequestNumber", "issue", "issueNumber"] as const;
const QUERY_KEYS = ["query", "q", "pattern", "search"] as const;
const NAME_KEYS = ["title", "name", "label", "branch", "path", "file", "filePath", "command", "cwd"] as const;
const ID_KEYS = ["threadId", "taskId", "projectId", "artifactId", "handoffId", "scheduledTaskId", "id"] as const;

function parseArgs(text: string): Readonly<Record<string, unknown>> | undefined {
  try {
    const value: unknown = JSON.parse(text);
    return isRecord(value) ? value : undefined;
  } catch {
    // The host caps argsSummary at 160 characters, so a long one is not valid JSON; callers fall back.
    return undefined;
  }
}

function stringField(args: Readonly<Record<string, unknown>>, keys: ReadonlyArray<string>): string | undefined {
  for (const key of keys) {
    const value = args[key];
    if (typeof value === "string" && value.trim().length > 0) return value.trim();
  }
  return undefined;
}

/** A short, readable target for one call from its arguments: `#4848`, a quoted query, a title, a short id. */
function argsTarget(argsSummary: string | undefined): string | undefined {
  const text = argsSummary?.trim();
  if (!text) return undefined;
  const args = parseArgs(text);
  if (args === undefined) {
    // The host cuts argsSummary at 160 characters; read the first complete known field from the fragment.
    const pr = PR_URL_RE.exec(text);
    if (pr) return `#${pr[1]}`;
    const number = /"(?:number|prNumber|pr|pullRequestNumber|issueNumber)":"?(\d+)/u.exec(text);
    if (number) return `#${number[1]}`;
    const field = /"(query|q|title|name|branch|path|threadId|taskId|id)":"((?:[^"\\]|\\.)+)"/u.exec(text);
    if (!field) return undefined;
    const value = (field[2] ?? "").trim();
    if (value.length === 0) return undefined;
    return field[1] === "query" || field[1] === "q" ? `\u201c${value}\u201d` : shortenIds(value);
  }
  const url = stringField(args, URL_KEYS);
  const prFromUrl = url === undefined ? null : PR_URL_RE.exec(url);
  if (prFromUrl) return `#${prFromUrl[1]}`;
  for (const key of NUMBER_KEYS) {
    const value = args[key];
    if (typeof value === "number" && Number.isInteger(value) && value > 0) return `#${value}`;
    if (typeof value === "string" && /^\d+$/u.test(value.trim())) return `#${value.trim()}`;
  }
  const query = stringField(args, QUERY_KEYS);
  if (query !== undefined) return `“${query}”`;
  const name = stringField(args, NAME_KEYS);
  if (name !== undefined) return shortenIds(name);
  if (url !== undefined) return shortenIds(url.replace(/^[a-z]+:\/\//iu, ""));
  const id = stringField(args, ID_KEYS);
  if (id !== undefined) return shortenIds(id);
  for (const value of Object.values(args)) {
    if (typeof value === "string" && value.trim().length > 0) return shortenIds(value.trim());
  }
  return undefined;
}

function callTarget(call: CodeRunInnerCall): string | undefined {
  const summary = call.summary?.trim();
  return argsTarget(call.argsSummary) ?? (summary ? shortenIds(summary) : undefined);
}

function prettyArgs(argsSummary: string): string {
  const args = parseArgs(argsSummary);
  return args === undefined ? argsSummary : JSON.stringify(args, null, 2);
}

function hasCallDetail(call: CodeRunInnerCall): boolean {
  return Boolean(call.argsSummary?.trim() || call.summary?.trim() || call.errorCode?.trim());
}

interface PathChip {
  readonly path: string;
  readonly count: number;
}

function pathChips(calls: ReadonlyArray<CodeRunInnerCall>): ReadonlyArray<PathChip> {
  const counts = new Map<string, number>();
  for (const call of calls) counts.set(call.path, (counts.get(call.path) ?? 0) + 1);
  return [...counts].map(([path, count]) => ({ path, count }));
}

const DOT = "inline-block size-1.5 shrink-0 rounded-full";

function CallStatusMark({ status }: { readonly status: NormalizedCallStatus }) {
  const mark = (() => {
    switch (status) {
      case "running":
        return <span data-code-mode-call-icon="" className={cn(DOT, "animate-pulse bg-muted-foreground motion-reduce:animate-none")} />;
      case "failed":
        return <span data-code-mode-call-icon="" className={cn(DOT, "bg-destructive")} />;
      case "needs_human":
        return <span data-code-mode-call-icon="" className={cn(DOT, "ring-1 ring-muted-foreground")} />;
      case "stopped":
        return (
          <span
            data-code-mode-call-icon=""
            data-code-mode-stopped-icon=""
            className="inline-block size-1.5 shrink-0 rounded-xs bg-muted-foreground/60"
          />
        );
      case "completed":
        return <span data-code-mode-call-icon="" className={cn(DOT, "bg-muted-foreground/40")} />;
    }
  })();
  return (
    <span aria-hidden="true" className="flex size-3 shrink-0 items-center justify-center">
      {mark}
    </span>
  );
}

export function CodeModeInnerCallsCard({ itemId }: { readonly itemId: string | undefined }) {
  const t = useWebT();
  const locale = useWebLocale();
  const decoration = use(ToolRowDecorationsContext).get(itemId ?? "");
  const innerCalls = decoration?.innerCalls;
  const [listOpen, setListOpen] = useState(false);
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

  const chips = pathChips(innerCalls);
  const visibleChips = chips.slice(0, MAX_INLINE_CHIPS);
  const hiddenCount = totalCount - visibleChips.reduce((sum, chip) => sum + chip.count, 0);
  // A truncated or still-running list has no honest total, so the line shows no time for it.
  const total = truncated || runningCount > 0 ? undefined : totalDuration(innerCalls);

  const summaryLabel = truncated
    ? t(totalCount === 1 ? "chat.callsHeaderTruncatedOne" : "chat.callsHeaderTruncatedOther", { shown: innerCalls.length, total: totalCount })
    : t(totalCount === 1 ? "chat.callsHeaderOne" : "chat.callsHeaderOther", { count: totalCount });

  const statusWords = [
    runningCount > 0 ? t(runningCount === 1 ? "chat.callsRunningOne" : "chat.callsRunningOther", { count: runningCount }) : null,
    failedCount > 0 ? t(failedCount === 1 ? "chat.callsFailedOne" : "chat.callsFailedOther", { count: failedCount }) : null,
    needsHumanCount > 0 ? t(needsHumanCount === 1 ? "chat.callsInputOne" : "chat.callsInputOther", { count: needsHumanCount }) : null,
    stoppedCount > 0 ? t(stoppedCount === 1 ? "chat.callsStoppedOne" : "chat.callsStoppedOther", { count: stoppedCount }) : null,
  ];
  // The accessible name carries what the line shows: the count, the status words and the time.
  const accessibleName = [summaryLabel, ...statusWords, total !== undefined ? localizeDurationText(formatDuration(total), locale) : null]
    .filter((part): part is string => part !== null)
    .join(", ");

  const toggleRow = (index: number) => {
    setExpandedRows((prev) => ({ ...prev, [index]: !prev[index] }));
  };

  const statusWord = "shrink-0 text-2xs tabular-nums";

  return (
    <div
      className="ms-7 mb-0.5 flex min-w-0 flex-col text-xs text-muted-foreground"
      data-code-mode-inner-calls=""
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
    >
      <button
        type="button"
        aria-expanded={listOpen}
        aria-label={accessibleName}
        data-code-mode-inner-calls-toggle=""
        className="flex h-6 w-full min-w-0 cursor-pointer items-center gap-1.5 overflow-hidden whitespace-nowrap rounded-md px-1.5 text-left hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
        onClick={() => setListOpen(!listOpen)}
      >
        <span className="flex min-w-0 items-center gap-1 overflow-hidden">
          {visibleChips.map((chip) => (
            <span
              key={chip.path}
              data-code-mode-path-chip=""
              className="min-w-0 truncate rounded-sm bg-muted px-1.5 font-mono text-2xs text-muted-foreground"
            >
              {chip.count > 1 ? `${chip.path} ×${chip.count}` : chip.path}
            </span>
          ))}
          {hiddenCount > 0 ? (
            <span
              data-code-mode-more-chip=""
              className="shrink-0 rounded-sm bg-muted px-1.5 text-2xs text-muted-foreground tabular-nums"
            >
              +{hiddenCount}
            </span>
          ) : null}
        </span>
        <span className="min-w-0 flex-1" />
        {runningCount > 0 ? (
          <span className="flex shrink-0 items-center gap-1">
            <span aria-hidden="true" className={cn(DOT, "animate-pulse bg-muted-foreground motion-reduce:animate-none")} />
            <span data-code-mode-status="running" className={statusWord}>
              {t(runningCount === 1 ? "chat.callsRunningOne" : "chat.callsRunningOther", { count: runningCount })}
            </span>
          </span>
        ) : null}
        {failedCount > 0 ? (
          <span data-code-mode-status="failed" className={cn(statusWord, "text-destructive")}>
            {t(failedCount === 1 ? "chat.callsFailedOne" : "chat.callsFailedOther", { count: failedCount })}
          </span>
        ) : null}
        {needsHumanCount > 0 ? (
          <span data-code-mode-status="needs_human" className={statusWord}>
            {t(needsHumanCount === 1 ? "chat.callsInputOne" : "chat.callsInputOther", { count: needsHumanCount })}
          </span>
        ) : null}
        {stoppedCount > 0 ? (
          <span data-code-mode-status="stopped" className={statusWord}>
            {t(stoppedCount === 1 ? "chat.callsStoppedOne" : "chat.callsStoppedOther", { count: stoppedCount })}
          </span>
        ) : null}
        {total !== undefined ? (
          <span data-code-mode-total-duration="" className={statusWord}>
            {localizeDurationText(formatDuration(total), locale)}
          </span>
        ) : null}
        <ChevronRightIcon
          aria-hidden="true"
          className={cn("size-3 shrink-0 text-muted-foreground/70 transition-transform", listOpen && "rotate-90")}
        />
      </button>

      {listOpen ? (
        <div data-code-mode-inner-calls-list="" className="flex min-w-0 flex-col ps-4.5">
          {innerCalls.map((call, index) => {
            const status = normalizeCallStatus(call.status);
            const expandable = hasCallDetail(call);
            const rowExpanded = expandedRows[index] === true;
            const target = callTarget(call);
            const errorCode = status === "failed" ? call.errorCode?.trim() : undefined;
            const ms = callDuration(call);

            const rowContent = (
              <>
                <CallStatusMark status={status} />
                <span className="shrink-0 font-mono text-2xs text-foreground/90">{call.path}</span>
                {call.parallel === true ? (
                  <span
                    data-code-mode-parallel=""
                    aria-label={t("chat.parallelCall")}
                    className="shrink-0 font-mono text-2xs text-muted-foreground"
                  >
                    ∥
                  </span>
                ) : null}
                {target ? (
                  <span data-code-mode-call-target="" className="min-w-0 truncate text-2xs text-muted-foreground">
                    {target}
                  </span>
                ) : null}
                {errorCode ? (
                  <span data-code-mode-call-error="" className="shrink-0 font-mono text-2xs text-destructive">
                    {errorCode}
                  </span>
                ) : null}
                <span className="min-w-0 flex-1" />
                {ms !== undefined ? (
                  <span data-code-mode-call-duration="" className="shrink-0 text-2xs text-muted-foreground tabular-nums">
                    {localizeDurationText(formatDuration(ms), locale)}
                  </span>
                ) : null}
                {expandable ? (
                  <ChevronRightIcon
                    aria-hidden="true"
                    className={cn("size-3 shrink-0 text-muted-foreground/70 transition-transform", rowExpanded && "rotate-90")}
                  />
                ) : (
                  <span aria-hidden="true" className="size-3 shrink-0" />
                )}
              </>
            );
            const rowClass =
              "flex h-6 w-full min-w-0 items-center gap-1.5 overflow-hidden whitespace-nowrap rounded-md px-1.5 text-left";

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
                    className={cn(rowClass, "cursor-pointer hover:bg-muted/40 focus-visible:outline-2 focus-visible:outline-ring")}
                    onClick={() => toggleRow(index)}
                  >
                    {rowContent}
                  </button>
                ) : (
                  <div className={rowClass}>{rowContent}</div>
                )}

                {expandable && rowExpanded ? (
                  <div
                    data-code-mode-inner-call-detail=""
                    className="ms-4.5 mb-1 space-y-1 rounded-md bg-muted/40 px-2 py-1.5 text-2xs"
                  >
                    {call.argsSummary?.trim() ? (
                      <div className="flex min-w-0 flex-col gap-0.5">
                        <span className="text-muted-foreground">{t("chat.args")}</span>
                        <pre className="max-h-32 overflow-auto whitespace-pre-wrap break-words font-mono text-2xs text-foreground/90 select-text">
                          {prettyArgs(call.argsSummary.trim())}
                        </pre>
                      </div>
                    ) : null}
                    {call.summary?.trim() ? (
                      <div className="flex min-w-0 flex-col gap-0.5">
                        <span className="text-muted-foreground">{t("botHome.peekResult")}</span>
                        <p className="whitespace-pre-wrap break-words text-foreground/90 select-text">
                          {call.summary.trim()}
                        </p>
                      </div>
                    ) : null}
                    {call.errorCode?.trim() ? (
                      <div className="flex min-w-0 items-center gap-1.5">
                        <span className="text-muted-foreground">{t("settings.developer.table.error")}</span>
                        <span className="font-mono text-destructive">{call.errorCode.trim()}</span>
                      </div>
                    ) : null}
                  </div>
                ) : null}
              </div>
            );
          })}

          {truncated ? (
            <div data-code-mode-truncated="" className="px-1.5 py-0.5 text-2xs text-muted-foreground tabular-nums">
              {t(totalCount === 1 ? "chat.callsShowingOne" : "chat.callsShowingOther", { shown: innerCalls.length, total: totalCount })}
            </div>
          ) : null}

        </div>
      ) : null}
    </div>
  );
}
