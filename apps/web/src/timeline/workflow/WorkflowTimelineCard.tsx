import { liveWorkDriver, workflowParents } from "@goat2/client/runtime/state/liveWork";
import { projectWorkflowRun, type WorkflowAgentView } from "@goat2/client/runtime/state/workflowRun";
import { isKnownTurnItem, type LiveWorkItem, type WorkflowRunSnapshot } from "@goat2/contracts-rs";
import type { OrchestrationV2TurnItem } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { lazy, Suspense, use, useState, useSyncExternalStore } from "react";
import { workflowAgentKey } from "../../agents/workflowAgents.ts";
import { createStopAgentsPort, type StopStatus } from "../../agents/stopAgents.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { useWebLocale, useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { formatUpcomingTimestamp } from "../../timestampFormat.ts";
import { useTimelineThreadId } from "../threadContext.ts";
import { useOpenNativeAgent } from "../useOpenNativeAgent.ts";
import { useLiveVisualFollowUp } from "../../components/chat/liveVisualFollowUp.ts";
import { TimelineRowCtx } from "../../components/chat/timelineRowContext.ts";
import type { WorkflowContinue, WorkflowStop } from "./WorkflowCard.tsx";
import { workflowMarkText } from "./workflowPresentation.ts";
import { matchesWorkflowWork } from "../itemKeys.ts";
import { useWorkflowDisclosure } from "./workflowDisclosure.ts";

type SubagentItem = Extract<OrchestrationV2TurnItem, { type: "subagent" }>;

const WorkflowCard = lazy(() => import("./WorkflowCard.tsx").then(m => ({ default: m.WorkflowCard })));
const NEVER = () => () => {};
const READ_NULL = () => null;
const READ_FALSE = () => false;
const EMPTY_STARTS: ReadonlyMap<string, string> = new Map();
const agentStartsCache = new WeakMap<object, Map<string, ReadonlyMap<string, string>>>();
/** A stop that was taken but did not end the run by then can be asked for again. */
const STOP_RETRY_MS = 15_000;

/** The live row of a task, which names the run a stop is fenced on. */
function useLiveWorkItem(client: HostClient | null, threadId: string | null, item: SubagentItem, enabled: boolean): LiveWorkItem | null {
  const subscribe = enabled && client ? client.subscribe : NEVER;
  const read = enabled && client && threadId
    ? () => client.getSnapshot().state.threads[threadId]?.liveWork?.items.find((work) => matchesWorkflowWork(threadId, item, work)) ?? null
    : READ_NULL;
  return useSyncExternalStore(subscribe, read, READ_NULL);
}

function agentStartsOf(
  liveWork: { readonly items: ReadonlyArray<LiveWorkItem> } | null,
  item: LiveWorkItem | null,
): ReadonlyMap<string, string> {
  if (!item || !liveWork || liveWork.items.length === 0) return EMPTY_STARTS;
  let byTask = agentStartsCache.get(liveWork);
  const scope = JSON.stringify([liveWorkDriver(item), item.runId, item.taskId]);
  const hit = byTask?.get(scope);
  if (hit !== undefined) return hit;
  let map: Map<string, string> | null = null;
  const parentOf = workflowParents(liveWork.items);
  for (const work of liveWork.items) {
    if (parentOf(work) === item) {
      if (map === null) map = new Map();
      map.set(work.taskId, work.startedAt);
    }
  }
  const result = map ?? EMPTY_STARTS;
  if (!byTask) {
    byTask = new Map();
    agentStartsCache.set(liveWork, byTask);
  }
  byTask.set(scope, result);
  return result;
}

/** When the agents a workflow runs now began. Its snapshot has only how long they had run by then. */
function useAgentStarts(client: HostClient | null, threadId: string | null, item: LiveWorkItem | null, enabled: boolean): ReadonlyMap<string, string> {
  const subscribe = enabled && client ? client.subscribe : NEVER;
  const read = enabled && client && threadId
    ? () => client.getSnapshot().state.threads[threadId]?.liveWork ?? null
    : READ_NULL;
  const liveWork = useSyncExternalStore(subscribe, read, READ_NULL);
  return agentStartsOf(liveWork, item);
}

/** Whether a task ended and its stored item is still to come. */
function useEndingWork(client: HostClient | null, threadId: string | null, item: SubagentItem, enabled: boolean): boolean {
  const subscribe = enabled && client ? client.subscribe : NEVER;
  const read = enabled && client && threadId
    ? () => client.getSnapshot().state.threads[threadId]?.endingWork?.some((work) => matchesWorkflowWork(threadId, item, work)) === true
    : READ_FALSE;
  return useSyncExternalStore(subscribe, read, READ_FALSE);
}

const STOP_FAILURES: Readonly<Partial<Record<StopStatus, WebTranslationKey>>> = {
  not_running: "workflow.stopNotRunning",
  unsupported: "workflow.stopUnsupported",
  failed: "workflow.stopFailed",
};

function useWorkflowStop(client: HostClient | null, threadId: string | null, taskId: string, live: LiveWorkItem | null): WorkflowStop | null {
  const t = useWebT();
  const [state, setState] = useState<{ readonly stopping: boolean; readonly error: string | null }>({ stopping: false, error: null });
  if (!client || threadId === null || live?.runId === undefined) return null;
  const target = { kind: "native", driver: live.driver, subagentId: live.taskId, expectedRunId: live.runId } as const;
  const onStop = () => {
    setState({ stopping: true, error: null });
    void createStopAgentsPort(client, threadId)([{ key: taskId, target }]).then(
      ([result]) => {
        const failure = STOP_FAILURES[result?.status ?? "failed"];
        if (failure) setState({ stopping: false, error: t(failure) });
        else setTimeout(() => setState((now) => (now.stopping ? { stopping: false, error: null } : now)), STOP_RETRY_MS);
      },
      () => setState({ stopping: false, error: t("workflow.stopFailed") }),
    );
  };
  return { ...state, onStop };
}

const PROMPTS_KEPT = 20;
/** Prompts read from the host, by thread and call: a row that scrolls away and back does not ask again. */
const readPrompts = new Map<string, string>();

/** Fetch scripts on demand because the live list omits them and finished turns drop the call item. */
function useWorkflowPrompt(client: HostClient | null, threadId: string | null, item: SubagentItem, live: LiveWorkItem | null) {
  // An engine may use a task's id again for another script.
  const key = JSON.stringify([threadId, item.id, item.runId]);
  const [answered, setAnswered] = useState<{ readonly key: string; readonly prompt: string } | null>(null);
  const setRead = (prompt: string) => setAnswered({ key, prompt });
  const read = answered?.key === key ? answered.prompt : (readPrompts.get(key) ?? null);
  const itemId = live?.itemId;
  const onLoad = client && threadId !== null && itemId !== undefined
    ? () => {
        void client.command({ type: "get_turn_item", threadId, itemId, ...(live?.runId ? { runId: live.runId } : {}) }).then(
          (result) => {
            const answer = result.ok ? result.value?.turnItem : undefined;
            const prompt = answer && isKnownTurnItem(answer) && answer.type === "subagent" ? answer.prompt : "";
            if (prompt !== "") {
              const oldest = readPrompts.size >= PROMPTS_KEPT ? readPrompts.keys().next().value : undefined;
              if (oldest !== undefined) readPrompts.delete(oldest);
              readPrompts.set(key, prompt);
            }
            setRead(prompt);
          },
          () => setRead(""),
        );
      }
    : undefined;
  return { prompt: item.prompt !== "" ? item.prompt : read, onLoad };
}

export function WorkflowTimelineCard({ item, workflow }: { readonly item: SubagentItem; readonly workflow: WorkflowRunSnapshot }) {
  const t = useWebT();
  const locale = useWebLocale();
  const ctx = use(TimelineRowCtx);
  const client = useOptionalHostClient();
  const threadId = useTimelineThreadId();
  const openNativeAgent = useOpenNativeAgent(item.threadId);
  const sendNext = useLiveVisualFollowUp(undefined);
  const disclosure = useWorkflowDisclosure(ctx.workGroupViewState.expandedEntries, (collapsed) => ctx.onToggleWorkEntry(item.id, collapsed));
  const run = projectWorkflowRun(workflow, item.status);
  // Completed workflow cards only need liveWork if the script prompt still has to be loaded on demand.
  const needLiveWork = run.isActive || item.prompt === "";
  const live = useLiveWorkItem(client, threadId, item, needLiveWork);
  const agentStarts = useAgentStarts(client, threadId, live, run.isActive);
  const finishing = useEndingWork(client, threadId, item, run.isActive);
  const stop = useWorkflowStop(client, threadId, item.subagentId, live);
  const script = useWorkflowPrompt(client, threadId, item, live);
  // The run a request was sent for, so the next one can be continued too.
  const [asked, setAsked] = useState<string | null>(null);
  const name = run.name ?? item.title ?? t("workflow.title");
  const asking = `${run.runId ?? run.taskId}:${run.status}`;
  const next: WorkflowContinue | null =
    sendNext && (run.resumableRunId !== null || run.status === "interrupted")
      ? {
          kind: run.resumableRunId === null ? "again" : "resume",
          sent: asked === asking,
          // False: the thread cannot take a message now, and the words wait in the composer.
          onContinue: () => {
            const sent = sendNext({ prompt: run.resumableRunId === null ? t("workflow.runAgainMessage", { name }) : t("workflow.resumeMessage", { name, run: run.resumableRunId }) });
            if (sent !== false) setAsked(asking);
          },
        }
      : null;
  const openAgent = (agent: WorkflowAgentView) =>
    openNativeAgent(agent.agentId ?? item.subagentId, item.driver, workflowAgentKey(threadId ?? item.threadId, live ? liveWorkDriver(live) : item.driver, item.subagentId, agent.index));
  return (
    <Suspense fallback={<div aria-busy="true" className="workflow-card flex min-h-16 items-center gap-2 px-3">
      <span className="workflow-title">{name}</span>
      <span className="workflow-status">{workflowMarkText(run.status, locale)}</span>
    </div>}>
      <WorkflowCard
        run={run}
        id={`workflow:${item.id}`}
        fallbackName={item.title}
        startedAt={item.startedAt ? DateTime.formatIso(item.startedAt) : null}
        endedAt={item.completedAt ? DateTime.formatIso(item.completedAt) : DateTime.formatIso(item.updatedAt)}
        prompt={script.prompt}
        onLoadPrompt={script.onLoad}
        resumesAt={run.usageLimitResetsAt === null ? null : formatUpcomingTimestamp(run.usageLimitResetsAt, ctx.timestampFormat, undefined, undefined, locale) || null}
        disclosure={disclosure}
        onOpenAgent={openAgent}
        agentStarts={agentStarts}
        finishing={run.isActive && finishing}
        stop={run.isActive ? stop : null}
        next={next}
      />
    </Suspense>
  );
}
