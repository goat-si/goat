// GOAT 2 (no v1 counterpart): a pull request watch update (goat2-host-core core/pr_watch.rs) as one quiet event row.
// The host sends it to the agent as thread input; people see a one-line summary that opens to each pull request's
// status, its failing checks and comments with their links, and never the agent's instructions.
import "../../i18n/groups/prWatch.ts";
import { use, useState, type MouseEvent } from "react";
import {
  freshPrWatchEvents,
  parsePrWatchWake,
  summarizePrWatchWake,
  type PrWatchEvent,
  type PrWatchItem,
  type PrWatchStatus,
  type PrWatchWake,
} from "@goat2/client";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { ChevronRightIcon, ExternalLinkIcon, GitPullRequestArrowIcon } from "../solar";
import { Badge } from "../ui/badge";
import { WorkLogDetails, WorkLogRow } from "./WorkLog";
import { TimelineRowTimestamp } from "./TimelineRowParts";
import { TimelineRowCtx, type TimelineRow } from "./timelineRowContext";
import { openPullRequestInSystemBrowser } from "../../forge/pullRequestExternalClick.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";

type T = ReturnType<typeof useWebT>;

const STATUS_KEY: Readonly<Record<PrWatchStatus, WebTranslationKey>> = {
  merged: "prWatch.status.merged",
  closed: "prWatch.status.closed",
  stopped: "prWatch.stoppedWatching",
  checks_failed: "prWatch.status.checksFailed",
  conflict: "prWatch.status.conflict",
  queue_removed: "prWatch.status.queueRemoved",
  rebase: "prWatch.status.rebase",
  approval: "prWatch.status.approval",
  comment: "prWatch.status.comment",
  checks_passed: "prWatch.status.checksPassed",
  no_checks: "prWatch.status.noChecks",
  other: "prWatch.status.other",
};

/**
 * The pull request watch update in a message GOAT itself sent into the thread, or null. A person's message that quotes
 * the host's words stays theirs: the projection marks the system input and its engine echo createdBy "system".
 */
export function prWatchWakeOf(message: {
  readonly role: string;
  readonly text: string;
  readonly createdBy?: string | undefined;
}): PrWatchWake | null {
  return message.role === "user" && message.createdBy === "system" ? parsePrWatchWake(message.text) : null;
}

export function prWatchEventLabel(event: PrWatchEvent, t: T): string {
  const count = event.count ?? 0;
  const plural = (one: WebTranslationKey, other: WebTranslationKey) => t(count === 1 ? one : other, { count });
  switch (event.kind) {
    case "checks_passed":
      return event.count === undefined
        ? t(STATUS_KEY.checks_passed)
        : event.required
          ? plural("prWatch.event.checksPassedRequiredOne", "prWatch.event.checksPassedRequiredOther")
          : plural("prWatch.event.checksPassedOne", "prWatch.event.checksPassedOther");
    case "checks_failed":
      return count === 0 ? t(STATUS_KEY.checks_failed) : plural("prWatch.event.checksFailedOne", "prWatch.event.checksFailedOther");
    case "comment":
      return plural("prWatch.event.commentsOne", "prWatch.event.commentsOther");
    case "approval":
      return plural("prWatch.event.approvalOne", "prWatch.event.approvalOther");
    case "conflict":
      return t("prWatch.event.conflict", { base: event.base ?? "" });
    case "rebase":
      return t("prWatch.event.rebase", { base: event.base ?? "" });
    case "queue_removed":
      return t("prWatch.event.queueRemoved");
    case "no_checks":
      return event.count === undefined
        ? t("prWatch.event.noChecks")
        : plural("prWatch.event.noChecksAfterOne", "prWatch.event.noChecksAfterOther");
    case "other":
      // An event this build does not know keeps the host's words.
      return event.text ?? t(STATUS_KEY.other);
  }
}

/** The collapsed row: "PR #4856 · All 25 checks passed" or "4 PR updates · Merged #4833, #4844, #4849, #4854". */
export function prWatchSummaryLabel(wake: PrWatchWake, t: T): string {
  const summary = summarizePrWatchWake(wake);
  if (summary.kind === "single") {
    const { item } = summary;
    const fresh = freshPrWatchEvents(item);
    const status =
      item.status === "merged" || item.status === "closed" || fresh.length === 0
        ? t(STATUS_KEY[item.status])
        : fresh.map((event) => prWatchEventLabel(event, t)).join(", ");
    return `${t("prWatch.pr", { number: item.number })} · ${status}`;
  }
  const groups = summary.groups.map((group) =>
    group.numbers.length > 4
      ? t("prWatch.groupCount", { status: t(STATUS_KEY[group.status]), count: group.numbers.length })
      : t("prWatch.group", {
          status: t(STATUS_KEY[group.status]),
          refs: group.numbers.map((number) => `#${number}`).join(", "),
        }),
  );
  const total = t(summary.total === 1 ? "prWatch.updatesOne" : "prWatch.updatesOther", { count: summary.total });
  return `${total} · ${groups.join(", ")}`;
}

function openLink(event: MouseEvent<HTMLAnchorElement>, url: string) {
  event.preventDefault();
  event.stopPropagation();
  openPullRequestInSystemBrowser(url);
}

function EventLines({ events, t }: { events: ReadonlyArray<PrWatchEvent>; t: T }) {
  return events.map((event, index) => (
    <div key={index} data-pr-watch-event={event.kind} className="space-y-0.5">
      <p className="text-foreground/90">
        {prWatchEventLabel(event, t)}
        {event.commit ? <code className="ms-1.5 font-mono text-muted-foreground">{event.commit}</code> : null}
      </p>
      {event.details.length > 0 ? (
        <ul className="space-y-0.5 ps-3">
          {event.details.map((detail, detailIndex) => (
            <li key={detailIndex} className="flex min-w-0 items-start gap-1.5 text-muted-foreground">
              <span className="min-w-0 flex-1 whitespace-pre-wrap break-words">{detail.text}</span>
              {detail.url ? (
                <a
                  href={detail.url}
                  target="_blank"
                  rel="noreferrer"
                  aria-label={t("prWatch.openLink")}
                  onClick={(clickEvent) => openLink(clickEvent, detail.url ?? "")}
                  className="mt-0.5 shrink-0 rounded-sm hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
                >
                  <ExternalLinkIcon aria-hidden className="size-3" />
                </a>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  ));
}

function ItemDetails({ item, t }: { item: PrWatchItem; t: T }) {
  const fresh = item.events.filter((event) => !event.earlier);
  const earlier = item.events.filter((event) => event.earlier);
  return (
    <li data-pr-watch-item={item.number} className="space-y-1">
      <div className="flex min-w-0 flex-wrap items-center gap-1.5">
        <a
          href={item.url}
          target="_blank"
          rel="noreferrer"
          aria-label={t("prWatch.openPr", { number: item.number })}
          onClick={(event) => openLink(event, item.url)}
          className="font-medium text-foreground tabular-nums hover:underline focus-visible:outline-2 focus-visible:outline-ring"
        >
          #{item.number}
        </a>
        <Badge size="sm" variant="secondary">{t(STATUS_KEY[item.status])}</Badge>
        {item.stoppedWatching && item.status !== "merged" && item.status !== "closed" ? (
          <span className="text-muted-foreground">{t("prWatch.stoppedWatching")}</span>
        ) : null}
      </div>
      {fresh.length > 0 ? <div className="space-y-1 ps-1"><EventLines events={fresh} t={t} /></div> : null}
      {earlier.length > 0 ? (
        <div className="space-y-1 ps-1 opacity-80">
          <p className="text-muted-foreground">{t("prWatch.earlier")}</p>
          <EventLines events={earlier} t={t} />
        </div>
      ) : null}
    </li>
  );
}

/** One pull request watch update: a single neutral line that opens to the pull requests it names. */
export function PrWatchEventRow({ row, wake }: { row: Extract<TimelineRow, { kind: "message" }>; wake: PrWatchWake }) {
  const ctx = use(TimelineRowCtx);
  const t = useWebT();
  const [expanded, setExpanded] = useState(false);
  const toggle = () => setExpanded((value) => !value);
  return (
    <div data-pr-watch-wake="" data-user-message-attribution="pr-watch">
      <WorkLogRow
        icon={<GitPullRequestArrowIcon aria-hidden="true" className="size-3.5" />}
        label={prWatchSummaryLabel(wake, t)}
        trailing={
          <span className="flex shrink-0 items-center gap-1.5">
            <TimelineRowTimestamp createdAt={row.message.createdAt} timestampFormat={ctx.timestampFormat} alwaysVisible />
            <ChevronRightIcon aria-hidden="true" className={expanded ? "size-3.5 rotate-90" : "size-3.5"} />
          </span>
        }
        toggle={{
          role: "button",
          tabIndex: 0,
          "aria-expanded": expanded,
          onClick: toggle,
          onKeyDown: (event) => {
            if (!isImeComposingEvent(event) && (event.key === "Enter" || event.key === " ")) {
              event.preventDefault();
              toggle();
            }
          },
        }}
      >
        {expanded ? (
          <WorkLogDetails kind="text">
            <ul data-pr-watch-items="" className="space-y-2 text-xs">
              {wake.items.map((item, index) => <ItemDetails key={`${item.number}:${index}`} item={item} t={t} />)}
            </ul>
          </WorkLogDetails>
        ) : null}
      </WorkLogRow>
    </div>
  );
}
