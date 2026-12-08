// Part 3 #4 (docs/lanes/goat2_ts_p3_many_agents_perf.md): the open thread's screen re-renders on every keystroke in its
// composer (ThreadColumn holds the draft) and with each agents publish of a thread with running children. GOAT 1 keeps
// both away from its timeline (ChatView reads only narrow draft fields, ChatView.tsx:564-583 @ 916b5ccc1b2). V1ThreadTimeline
// memoizes its body on these props: the event callbacks it only calls go down as stable trampolines to the latest ones,
// the small inline objects compare by fields, and the subagent list goes through the conversation-link context (read by
// link and lifecycle rows only), so neither a keystroke nor an agents publish repaints every row.
import { useMemo, useState } from "react";
import { useLatestRef } from "../../../../lib/useLatest.ts";
import { extractConversationSubagents } from "./conversationLinks.ts";
import type { TimelineConversationLinkContextValue } from "./threadContext.ts";
import type { V1ThreadTimelineProps } from "./V1ThreadTimeline.tsx";

/** Event callbacks the timeline only calls (never during render). Render-time functions (rowsFilter) stay as they are. */
const TIMELINE_CALLBACK_PROPS = [
  "onOpenThread", "onUnsnooze", "onUnsettle", "onRetryWorkspacePreparation", "onSkipSetup", "onApproveSetup", "onCancelSetup", "onRunShellCommand",
  "onOpenTurnDiff", "onShowTurnDiff", "onForkFromRun", "onSetComposerDraft", "onResumeComputerUse", "onVisualFollowUp",
] as const satisfies ReadonlyArray<keyof V1ThreadTimelineProps>;
/** Small object props a caller builds inline on each render: equal when every field is. */
const FIELD_COMPARED_PROPS: ReadonlySet<string> = new Set(["history", "parentThreadLink", "forkedFromLink", "setupWorkspace"]);

export type V1ThreadTimelineBodyProps = Omit<V1ThreadTimelineProps, "conversationSubagents" | "onOpenAgentsPanel">;

type Callback = (...args: never[]) => unknown;

function fieldsEqual(a: unknown, b: unknown): boolean {
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
  const ka = Object.keys(a);
  if (ka.length !== Object.keys(b).length) return false;
  return ka.every((key) => Object.is((a as Record<string, unknown>)[key], (b as Record<string, unknown>)[key]));
}

/** React.memo equality for the timeline body. */
export function timelineBodyPropsEqual(a: V1ThreadTimelineBodyProps, b: V1ThreadTimelineBodyProps): boolean {
  const ra = a as unknown as Record<string, unknown>;
  const rb = b as unknown as Record<string, unknown>;
  const keys = Object.keys(ra);
  if (keys.length !== Object.keys(rb).length) return false;
  return keys.every((key) => key in rb && (Object.is(ra[key], rb[key]) || (FIELD_COMPARED_PROPS.has(key) && fieldsEqual(ra[key], rb[key]))));
}

/** The body's props with stable callbacks, and the conversation-link context the wrapper provides. */
export function useStableTimelineProps(props: V1ThreadTimelineProps): { body: V1ThreadTimelineBodyProps; conversationLinkContext: TimelineConversationLinkContextValue } {
  const latest = useLatestRef(props);
  const [trampolines] = useState(() => new Map<string, Callback>());
  const trampoline = (key: string, read: (current: V1ThreadTimelineProps) => unknown): Callback => {
    let fn = trampolines.get(key);
    if (!fn) {
      fn = (...args: never[]) => (read(latest.current) as Callback | null | undefined)?.(...args);
      trampolines.set(key, fn);
    }
    return fn;
  };
  const { conversationSubagents, onOpenAgentsPanel, ...rest } = props;
  const body = { ...rest } as Record<string, unknown>;
  for (const key of TIMELINE_CALLBACK_PROPS) {
    if (typeof props[key] === "function") body[key] = trampoline(key, (current) => current[key]);
  }
  if (props.history) body.history = { ...props.history, onLoadOlder: trampoline("history.onLoadOlder", (current) => current.history?.onLoadOlder) };
  const openThread = body.onOpenThread as V1ThreadTimelineProps["onOpenThread"];
  const openAgentsPanel = typeof onOpenAgentsPanel === "function" ? trampoline("onOpenAgentsPanel", (current) => current.onOpenAgentsPanel) as NonNullable<V1ThreadTimelineProps["onOpenAgentsPanel"]> : undefined;
  const subagents = useMemo(
    () => extractConversationSubagents(props.lines, props.running, conversationSubagents),
    [props.lines, props.running, conversationSubagents],
  );
  const conversationLinkContext = useMemo<TimelineConversationLinkContextValue>(
    () => ({ subagents, onOpenThread: openThread, ...(openAgentsPanel ? { onOpenAgentsPanel: openAgentsPanel } : {}) }),
    [subagents, openThread, openAgentsPanel],
  );
  return { body: body as unknown as V1ThreadTimelineBodyProps, conversationLinkContext };
}

