// GOAT 2 seam: launch group fold row matching GOAT 1's SidebarLaunchGroup (SidebarLaunchGroup.tsx @916b5ccc1b2),
// extended with GOAT 2's unread-failure dot (destructive) and a legend for the dots (owner 2026-12-04,
// docs/parity/failed-marks.md). GOAT 1 has three dots (needs you bg-warning, running bg-info, finished bg-success) and
// a failed child is a finished one; GOAT 2 draws it red only until the person reads it (the host's mark_read, which
// opening it, Mark all as read and Clear read all send), then it is v1's green dot. Children keep v1's order: needs you,
// running, then every finished child (failed ones included) newest first (launchFold.ts:261-271).
import { memo, type ReactNode } from "react";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import {
  summarizeLaunchGroup,
  type LaunchChildState,
  type LaunchFoldThread,
} from "@goat/client-runtime/state/launch-fold";
import { threadLastPromptAt } from "@goat/client-runtime/state/thread-sort";
import { ChevronRightIcon } from "../../../components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { LAUNCH_GROUP_PAGE_COUNT } from "./launchGroupShowMore.ts";
import { useWebT, webT, type WebTranslationKey, type WebTranslationVars } from "../../../../i18n/index.ts";

type Translate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export type LaunchDotState = LaunchChildState | "failed";

const MAX_DOTS = 8;

const DOT_CLASS: Record<LaunchDotState, string> = {
  attention: "bg-warning",
  working: "bg-info",
  failed: "bg-destructive",
  finished: "bg-success",
};

export const LAUNCH_DOT_RANK: Record<LaunchDotState, number> = {
  attention: 0,
  working: 1,
  failed: 2,
  finished: 2,
};

/** What each dot color means, in the order the legend lists them. */
const DOT_LEGEND: ReadonlyArray<{ readonly state: LaunchDotState; readonly label: (count: number) => WebTranslationKey; readonly color: WebTranslationKey }> = [
  { state: "attention", label: (count) => (count === 1 ? "sidebar.launch.dot.needsYouOne" : "sidebar.launch.dot.needsYouOther"), color: "sidebar.launch.color.amber" },
  { state: "working", label: () => "sidebar.launch.dot.running", color: "sidebar.launch.color.blue" },
  { state: "failed", label: () => "sidebar.launch.dot.failedUnread", color: "sidebar.launch.color.red" },
  { state: "finished", label: () => "sidebar.launch.dot.done", color: "sidebar.launch.color.green" },
];

function launchDotCounts(states: readonly LaunchDotState[], t: Translate) {
  return DOT_LEGEND.flatMap(({ state, label, color }) => {
    const count = states.filter((candidate) => candidate === state).length;
    return count > 0 ? [{ state, count, label: t(label(count), { count }), color: t(color) }] : [];
  });
}

/** "Dots: 1 running (blue) · 2 failed, not read yet (red) · 3 done (green)" over every child of the group. */
export function launchDotLegend(states: readonly LaunchDotState[], t: Translate = webT): string {
  const parts = launchDotCounts(states, t).map(({ label, color }) => t("sidebar.launch.legendPart", { label, color }));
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

const defaultKeyOf = (thread: Pick<LaunchFoldThread, "environmentId" | "id">) =>
  scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));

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

/** Orders launched children in GOAT 1's status-first order (needs you, running, then finished and failed together),
 * then by threadLastPromptAt DESC (stable across streaming updatedAt), then key ASC. */
export function sortLaunchGroupChildren<T extends LaunchFoldThread>(
  children: readonly T[],
  dotStateByKey: ReadonlyMap<string, LaunchDotState>,
  keyOf: (thread: Pick<LaunchFoldThread, "environmentId" | "id">) => string = defaultKeyOf,
): readonly T[] {
  if (children.length < 2) return children;
  const rankOf = (thread: T) => LAUNCH_DOT_RANK[dotStateByKey.get(keyOf(thread)) ?? "finished"];
  let alreadySorted = true;
  for (let i = 1; i < children.length; i++) {
    const prev = children[i - 1];
    const curr = children[i];
    if (prev === undefined || curr === undefined) continue;
    const cmp =
      rankOf(prev) - rankOf(curr) ||
      threadLastPromptAt(curr) - threadLastPromptAt(prev) ||
      keyOf(prev).localeCompare(keyOf(curr));
    if (cmp > 0) {
      alreadySorted = false;
      break;
    }
  }
  if (alreadySorted) return children;
  return children.toSorted(
    (left, right) =>
      rankOf(left) - rankOf(right) ||
      threadLastPromptAt(right) - threadLastPromptAt(left) ||
      keyOf(left).localeCompare(keyOf(right)),
  );
}

export interface Goat2SidebarLaunchGroupProps<T extends LaunchFoldThread> {
  readonly parentKey: string;
  readonly threads: readonly T[];
  readonly stateByKey: ReadonlyMap<string, LaunchChildState>;
  readonly dotStateByKey: ReadonlyMap<string, LaunchDotState>;
  readonly shownChildren: readonly T[];
  readonly expanded: boolean;
  readonly onToggle: (parentKey: string) => void;
  readonly onShowAll: (parentKey: string) => void;
  readonly renderRow: (thread: T) => ReactNode;
  readonly keyOf?: (thread: Pick<LaunchFoldThread, "environmentId" | "id">) => string;
}

function Goat2SidebarLaunchGroupImpl<T extends LaunchFoldThread>(
  props: Goat2SidebarLaunchGroupProps<T>,
) {
  const keyOf = props.keyOf ?? defaultKeyOf;
  const baseStates = props.threads.map((thread) => props.stateByKey.get(keyOf(thread)) ?? "finished");
  const t = useWebT();
  const summary = summarizeLaunchGroup(baseStates);
  const text = launchGroupSummary(summary, t);
  const allDotStates = props.threads.map((thread) => props.dotStateByKey.get(keyOf(thread)) ?? "finished");
  const dotStates = allDotStates.slice(0, MAX_DOTS);
  const legend = launchDotLegend(allDotStates, t);
  const hidden = props.expanded ? props.threads.length - props.shownChildren.length : 0;
  // "+N more" names what one press reveals (PERF-P1-05 pages of LAUNCH_GROUP_PAGE_COUNT), as the sections' "Show N more".
  const nextPage = Math.min(hidden, LAUNCH_GROUP_PAGE_COUNT);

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
                className="ml-auto flex min-w-0 items-center justify-end gap-0.5 overflow-hidden pl-1"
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
              {launchDotCounts(allDotStates, t).map(({ state, label }) => (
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
      {props.expanded ? (
        <ul role="group" aria-label={t("sidebar.launch.listAria")} className="flex flex-col gap-px pl-3">
          {props.shownChildren.map((child) => props.renderRow(child))}
          {hidden > 0 ? (
            <li>
              <button
                type="button"
                data-launch-group-control=""
                onClick={() => props.onShowAll(props.parentKey)}
                className={cn(LINE_CLASS, "px-3")}
              >
                {t("sidebar.launch.more", { count: nextPage })}
              </button>
            </li>
          ) : null}
        </ul>
      ) : null}
    </div>
  );
}

export const Goat2SidebarLaunchGroup = memo(Goat2SidebarLaunchGroupImpl) as typeof Goat2SidebarLaunchGroupImpl;
