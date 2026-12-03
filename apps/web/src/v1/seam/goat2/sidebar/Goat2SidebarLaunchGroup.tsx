// GOAT 2 seam: launch group fold row matching GOAT 1's SidebarLaunchGroup (SidebarLaunchGroup.tsx @916b5ccc1b2),
// extended with GOAT 2's failed child status dot (destructive) and status-first child ordering:
// needs-you (bg-warning) -> running (bg-info) -> failed (bg-destructive) -> done (bg-success).
import { memo, type ReactNode } from "react";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import {
  launchGroupSummaryText,
  summarizeLaunchGroup,
  type LaunchChildState,
  type LaunchFoldThread,
} from "@goat/client-runtime/state/launch-fold";
import { threadLastPromptAt } from "@goat/client-runtime/state/thread-sort";
import { ChevronRightIcon } from "../../../components/solar";
import { cn } from "../../../lib/utils";
import type { Goat2SidebarCard } from "./cardShell.ts";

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
  finished: 3,
};

const LINE_CLASS =
  "flex h-5.5 w-full min-w-0 items-center gap-1 rounded-md text-left text-xs text-sidebar-muted-foreground outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";

const defaultKeyOf = (thread: Pick<LaunchFoldThread, "environmentId" | "id">) =>
  scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));

/** Resolves a launched child's visual dot state (attention, working, failed, or finished). */
export function resolveLaunchDotState<T extends LaunchFoldThread>(
  thread: T,
  baseState: LaunchChildState | undefined,
  card: Pick<Goat2SidebarCard, "status" | "fenced" | "workspace"> | undefined,
): LaunchDotState {
  if (baseState === "attention" || baseState === "working") return baseState;
  const isFailed =
    thread.runtime?.status === "failed" ||
    card?.status === "failed" ||
    card?.fenced != null ||
    card?.workspace?.preparation === "failed";
  return isFailed ? "failed" : "finished";
}

/** Orders launched children in GOAT 1's status-first order with failed surfaced before done,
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
    const prev = children[i - 1]!;
    const curr = children[i]!;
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
  const summary = summarizeLaunchGroup(baseStates);
  const text = launchGroupSummaryText(summary);
  const dotStates = props.threads
    .slice(0, MAX_DOTS)
    .map((thread) => props.dotStateByKey.get(keyOf(thread)) ?? "finished");
  const hidden = props.expanded ? props.threads.length - props.shownChildren.length : 0;

  return (
    <div data-launch-group={props.parentKey} onPointerDown={(event) => event.stopPropagation()}>
      <button
        type="button"
        aria-expanded={props.expanded}
        aria-label={`Launched threads: ${text}`}
        onClick={() => props.onToggle(props.parentKey)}
        className={cn(LINE_CLASS, "pr-2 pl-3")}
      >
        <ChevronRightIcon
          aria-hidden
          className={cn("size-3 shrink-0 transition-transform", props.expanded && "rotate-90")}
        />
        <span className="shrink-0 tabular-nums">{text}</span>
        <span
          aria-hidden
          className="ml-auto flex min-w-0 items-center justify-end gap-0.5 overflow-hidden pl-1"
        >
          {dotStates.map((state, index) => (
            <span
              // oxlint-disable-next-line react/no-array-index-key -- Dots have no identity beyond their position.
              key={index}
              data-launch-dot-state={state}
              className={cn("size-1.5 rounded-full", DOT_CLASS[state])}
            />
          ))}
        </span>
      </button>
      {props.expanded ? (
        <ul role="group" aria-label="Launched threads" className="flex flex-col gap-px pl-3">
          {props.shownChildren.map((child) => props.renderRow(child))}
          {hidden > 0 ? (
            <li>
              <button
                type="button"
                onClick={() => props.onShowAll(props.parentKey)}
                className={cn(LINE_CLASS, "px-3")}
              >
                +{hidden} more
              </button>
            </li>
          ) : null}
        </ul>
      ) : null}
    </div>
  );
}

export const Goat2SidebarLaunchGroup = memo(Goat2SidebarLaunchGroupImpl) as typeof Goat2SidebarLaunchGroupImpl;
