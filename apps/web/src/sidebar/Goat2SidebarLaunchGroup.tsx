// GOAT 2 seam: launch group fold row matching GOAT 1's SidebarLaunchGroup (SidebarLaunchGroup.tsx @916b5ccc1b2),
// extended with GOAT 2's unread-failure dot (destructive) and a legend for the dots (owner 2026-12-04,
// docs/parity/failed-marks.md). GOAT 1 has three dots (needs you bg-warning, running bg-info, finished bg-success) and
// a failed child is a finished one; GOAT 2 draws it red only until the person reads it (the host's mark_read, which
// opening it, Mark all as read and Clear read all send), then it is v1's green dot. Children keep v1's order: needs you,
// running, then every finished child (failed ones included) newest first (launchFold.ts:261-271).
import { memo, useState, type ReactNode } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import type { SidebarPartitionResult } from "./sidebarPartitionCache.ts";
import type {
  summarizeLaunchGroup,
  LaunchFoldThread,
} from "@goat2/client/runtime/state/launchFold";
import type { LaunchChildState } from "@goat2/client/runtime/shared/threadLaunchState";
import { ChevronRightIcon } from "../components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { cn } from "../lib/utils";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { LAUNCH_GROUP_PAGE_COUNT } from "./launchGroupShowMore.ts";
import { useWebT, webT, type WebTranslationKey, type WebTranslationVars } from "../i18n/index.ts";

type Translate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export type LaunchDotState = LaunchChildState | "failed";

const MAX_DOTS = 8;

const DOT_CLASS: Record<LaunchDotState, string> = {
  attention: "bg-warning",
  working: "bg-info",
  failed: "bg-destructive",
  finished: "bg-success",
};

/** What each dot color means, in the order the legend lists them. */
const DOT_LEGEND: ReadonlyArray<{ readonly state: LaunchDotState; readonly label: (count: number) => WebTranslationKey; readonly color: WebTranslationKey }> = [
  { state: "attention", label: (count) => (count === 1 ? "sidebar.launch.dot.needsYouOne" : "sidebar.launch.dot.needsYouOther"), color: "sidebar.launch.color.amber" },
  { state: "working", label: () => "sidebar.launch.dot.running", color: "sidebar.launch.color.blue" },
  { state: "failed", label: () => "sidebar.launch.dot.failedUnread", color: "sidebar.launch.color.red" },
  { state: "finished", label: () => "sidebar.launch.dot.done", color: "sidebar.launch.color.green" },
];

const dotCounts = new WeakMap<readonly LaunchDotState[], Record<LaunchDotState, number>>();
/** held: threads the host holds back. It never holds running, waiting or unread failed ones, so they are done. */
function launchDotCounts(states: readonly LaunchDotState[], t: Translate, held = 0) {
  let counts = dotCounts.get(states);
  if (!counts) {
    counts = { attention: 0, working: 0, failed: 0, finished: 0 };
    for (const state of states) counts[state] += 1;
    dotCounts.set(states, counts);
  }
  return DOT_LEGEND.flatMap(({ state, label, color }) => {
    const count = counts[state] + (state === "finished" ? held : 0);
    return count > 0 ? [{ state, count, label: t(label(count), { count }), color: t(color) }] : [];
  });
}

/** "Dots: 1 running (blue) · 2 failed, not read yet (red) · 3 done (green)" over every child of the group. */
export function launchDotLegend(states: readonly LaunchDotState[], t: Translate = webT, held = 0): string {
  const parts = launchDotCounts(states, t, held).map(({ label, color }) => t("sidebar.launch.legendPart", { label, color }));
  return parts.length === 0 ? "" : t("sidebar.launch.legend", { parts: parts.join(" · ") });
}

/** GOAT 1's fold line (launchFold.ts launchGroupSummaryText: "3 threads · 1 running · 1 needs you") in the active language. */
function launchGroupSummary(summary: ReturnType<typeof summarizeLaunchGroup>, t: Translate): string {
  return [
    t(summary.count === 1 ? "sidebar.launch.threadsOne" : "sidebar.launch.threadsOther", { count: summary.count }),
    summary.running > 0 ? t("sidebar.launch.dot.running", { count: summary.running }) : null,
    summary.attention > 0 ? t(summary.attention === 1 ? "sidebar.launch.dot.needsYouOne" : "sidebar.launch.dot.needsYouOther", { count: summary.attention }) : null,
  ].filter((part) => part !== null).join(" · ");
}

const LINE_CLASS =
  "flex h-5.5 w-full min-w-0 items-center gap-1 rounded-md text-left text-xs text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";

/** Resolves a launched child's visual dot state: attention, working, an unread failure, or finished (a read failure too). */
export function resolveLaunchDotState<T extends LaunchFoldThread>(
  thread: T,
  baseState: LaunchChildState | undefined,
  card: Pick<Goat2SidebarCard, "status" | "fenced" | "workspace" | "unread"> | undefined,
): LaunchDotState {
  if (baseState === "attention" || baseState === "working") return baseState;
  const isFailed =
    thread.runtime?.status === "failed" ||
    card?.status === "failed" ||
    card?.fenced != null ||
    card?.workspace?.preparation === "failed";
  return isFailed && card?.unread === true ? "failed" : "finished";
}

type LaunchSummary = ReturnType<typeof summarizeLaunchGroup> & {
  readonly dotStates: readonly LaunchDotState[];
  /** An external job counts threads that are not loaded: how many of its children are here, and its page size. */
  readonly loaded?: number;
  readonly page?: number;
  /** Threads counted in `count` that the host holds back: they have no entry in `dotStates`. */
  readonly held?: number;
};

export const MAX_LAUNCH_INDENT = 4;

interface LaunchGroupProps {
  readonly depth: number;
  readonly parentKey: string;
  readonly summary: LaunchSummary;
  readonly expanded: boolean;
  readonly onToggle: (parentKey: string) => void;
  readonly children?: ReactNode;
}

/** The partition owns one immutable summary per family. Reuse a closed
 * control with that summary without walking child keys on every card frame. */
export function useLaunchControls<T extends LaunchFoldThread>(
  summaries: SidebarPartitionResult["launchSummaryByParentKey"],
  groups: {
    readonly shownChildren: (key: string) => readonly T[];
    readonly isExpanded: (key: string) => boolean;
    readonly toggle: (key: string) => void;
    readonly showAll: (key: string) => void;
  },
  remaining: (key: string) => number = () => 0,
) {
  const current = useLatestRef(groups);
  const [{ closed, merged, toggle, more }] = useState(() => ({
    closed: new WeakMap<LaunchSummary, ReactNode>(),
    merged: new Map<string, { readonly original: LaunchSummary; readonly summary: LaunchSummary }>(),
    toggle: (key: string) => current.current.toggle(key),
    more: (key: string) => current.current.showAll(key),
  }));
  const control = (parentKey: string, depth: number, renderChild?: (child: T) => ReactNode) => {
    const original = summaries.get(parentKey);
    if (!original) return undefined;
    const extra = remaining(parentKey);
    // An external job's count has every thread in it already.
    let summary: LaunchSummary = original;
    if (extra && original.loaded === undefined) {
      const last = merged.get(parentKey);
      summary = last?.original === original && last.summary.held === extra ? last.summary : { ...original, count: original.count + extra, held: extra };
      if (summary !== last?.summary) merged.set(parentKey, { original, summary });
    } else merged.delete(parentKey);
    const expanded = groups.isExpanded(parentKey);
    if (!expanded && closed.has(summary)) return closed.get(summary);
    // Only plain and grouped views nest children. LegendList places the
    // same paging control after the last visible descendant as a flat item.
    const shown = expanded && renderChild ? groups.shownChildren(parentKey) : null;
    const hidden = shown ? (summary.loaded === undefined ? summary.count : summary.loaded + extra) - shown.length : 0;
    const element = (
      <Goat2SidebarLaunchGroup depth={depth} parentKey={parentKey} summary={summary} expanded={expanded} onToggle={toggle}>
        {shown && renderChild ? <>
          {shown.map(renderChild)}
          {hidden > 0 ? <LaunchGroupMore parentKey={parentKey} hidden={hidden} page={summary.page} onShowAll={more} /> : null}
        </> : null}
      </Goat2SidebarLaunchGroup>
    );
    if (!expanded) closed.set(summary, element);
    return element;
  };
  return { control, more };
}

export function LaunchGroupMore({ parentKey, hidden, page = LAUNCH_GROUP_PAGE_COUNT, onShowAll }: {
  readonly parentKey: string;
  readonly hidden: number;
  readonly page?: number | undefined;
  readonly onShowAll: (parentKey: string) => void;
}) {
  const t = useWebT();
  return (
    <li onPointerDown={(event) => event.stopPropagation()}>
      <button
        type="button"
        data-launch-group-control=""
        data-launch-more={parentKey}
        onClick={() => onShowAll(parentKey)}
        className={cn(LINE_CLASS, "px-3")}
      >
        {t("sidebar.launch.more", { count: Math.min(hidden, page) })}
      </button>
    </li>
  );
}

export const Goat2SidebarLaunchGroup = memo(function Goat2SidebarLaunchGroup(props: LaunchGroupProps) {
  const t = useWebT();
  const { summary } = props;
  const text = launchGroupSummary(summary, t);
  const allDotStates = summary.dotStates;
  const held = summary.held ?? 0;
  const dotStates = [...allDotStates.slice(0, MAX_DOTS), ...Array.from({ length: Math.min(held, Math.max(0, MAX_DOTS - allDotStates.length)) }, () => "finished" as const)];
  const legend = launchDotLegend(allDotStates, t, held);
  return (
    <div data-launch-group={props.parentKey} onPointerDown={(event) => event.stopPropagation()}>
      <button
        type="button"
        data-launch-group-control=""
        aria-expanded={props.expanded}
        aria-label={legend ? t("sidebar.launch.groupAriaWithLegend", { summary: text, legend }) : t("sidebar.launch.groupAria", { summary: text })}
        onClick={() => props.onToggle(props.parentKey)}
        className={cn(LINE_CLASS, "pr-2 pl-3")}
      >
        <ChevronRightIcon
          aria-hidden
          className={cn("size-3 shrink-0 transition-transform", props.expanded && "rotate-90")}
        />
        <span className="shrink-0 tabular-nums">{text}</span>
        {/* The dots say what they mean on hover (owner 2026-12-04); the button's label says it to screen readers. */}
        <Tooltip>
          <TooltipTrigger
            delay={80}
            render={
              <span
                aria-hidden
                aria-label={legend}
                data-launch-dot-legend=""
                className="ml-auto flex min-w-0 items-center justify-start gap-0.5 overflow-hidden pl-1"
              />
            }
          >
            {dotStates.map((state, index) => (
              <span
                // oxlint-disable-next-line react/no-array-index-key -- Dots have no identity beyond their position.
                key={index}
                data-launch-dot-state={state}
                className={cn("size-1.5 rounded-full", DOT_CLASS[state])}
              />
            ))}
          </TooltipTrigger>
          <TooltipPopup side="right">
            <span className="flex flex-col gap-0.5" data-launch-dot-legend-popup="">
              {launchDotCounts(allDotStates, t, held).map(({ state, label }) => (
                <span key={state} className="flex items-center gap-1.5">
                  <span aria-hidden className={cn("size-1.5 shrink-0 rounded-full", DOT_CLASS[state])} />
                  <span className="tabular-nums">
                    {label}
                  </span>
                </span>
              ))}
            </span>
          </TooltipPopup>
        </Tooltip>
      </button>
      {props.children ? (
        <ul role="group" aria-label={t("sidebar.launch.listAria")} className={cn("flex flex-col gap-px", props.depth < MAX_LAUNCH_INDENT && "pl-3")}>
          {props.children}
        </ul>
      ) : null}
    </div>
  );
});
