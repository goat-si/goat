// The agents of a thread's workflows as entries of its agents list. A workflow agent has no turn item: the workflow's
// snapshot names it, and the live list has it while it runs.
import { endedInLog, liveWorkDriver, loggedNativeSubagents, threadWorkflows, type NativeWorkflow } from "@goat2/client/runtime/state/liveWork";
import { projectWorkflowRun, type WorkflowAgentDisplayState, type WorkflowAgentView } from "@goat2/client/runtime/state/workflowRun";
import type { LiveWorkItem, ThreadLiveWork } from "@goat2/contracts-rs";
import type { LogLine, TurnItem } from "../host/wire.ts";
import type { AgentEntry, AgentLifecycle } from "./model.ts";

export const nativeAgentKey = (threadId: string, driver: string, subagentId: string): string => `native:${threadId}:${driver}:${subagentId}`;

/** An agent keeps this key when the engine starts it under an id, or starts it again under another. */
export const workflowAgentKey = (threadId: string, driver: string, workflowId: string, index: number): string =>
  `${nativeAgentKey(threadId, driver, workflowId)}#${index}`;

const LIFECYCLES: Readonly<Record<WorkflowAgentDisplayState, AgentLifecycle>> = {
  failed: "failed", running: "running", queued: "queued", completed: "done", stopped: "interrupted", unknown: "unknown",
};
const STOPPABLE: ReadonlySet<string> = new Set(["pending", "running", "waiting"]);

const time = (value: string | null | undefined): number | null => {
  const at = value ? Date.parse(value) : Number.NaN;
  return Number.isFinite(at) ? at : null;
};

export interface WorkflowAgents {
  /** Tasks that run now and whose end is not stored yet. */
  readonly live: ReadonlyArray<LiveWorkItem>;
  /** The live tasks an entry in `entries` stands for. */
  readonly memberIds: ReadonlySet<string>;
  readonly workflows: ReadonlyMap<string, NativeWorkflow>;
  readonly entries: ReadonlyArray<AgentEntry>;
}

export function workflowAgentsOf(input: {
  readonly threadId: string;
  readonly providerInstanceId: string | null;
  readonly liveWork: ThreadLiveWork | null | undefined;
  readonly running: Readonly<Record<string, TurnItem>>;
  readonly lines: ReadonlyArray<LogLine>;
}): WorkflowAgents {
  const logged = loggedNativeSubagents(input.lines);
  const live = (input.liveWork?.items ?? []).filter((work) => !endedInLog(work, logged));
  const workflows = threadWorkflows(input);
  const over = new Set<NativeWorkflow>();
  const byTask = new Map(live.map((work) => [work.taskId, work]));
  const memberIds = new Set<string>();
  const entries: AgentEntry[] = [];
  const entry = (workflow: NativeWorkflow, key: string, agent: WorkflowAgentView | null, phase: string | null, work: LiveWorkItem | undefined): AgentEntry => {
    const lifecycle = agent ? LIFECYCLES[agent.state] : "running";
    const durationMs = work?.durationMs ?? agent?.durationMs ?? null;
    const updatedAt = time(work?.updatedAt ?? (workflow.live ? null : workflow.updatedAt));
    return {
      key, origin: "provider_native", parentThreadId: input.threadId, childThreadId: null, itemId: null,
      runId: work?.runId ?? workflow.runId, driver: workflow.driver, subagentId: work?.taskId ?? agent?.agentId ?? null,
      title: agent?.label ?? work?.title ?? null, task: [workflow.run.workflowName, phase].filter(Boolean).join(" · ") || null,
      providerInstanceId: input.providerInstanceId, model: agent?.model ?? null, effort: null, lifecycle, needsYou: false,
      createdAt: time(work?.startedAt), updatedAt, summary: work?.progress ?? null, canOpen: false,
      canStop: lifecycle === "running" && work?.runId !== undefined && STOPPABLE.has(work.status), canOpenDetail: true,
      workflowKey: nativeAgentKey(input.threadId, workflow.driver, workflow.subagentId),
      durationMs, tokens: work?.tokens ?? agent?.tokens ?? null, toolCalls: work?.toolCalls ?? agent?.toolCalls ?? null,
      lastToolName: work?.lastToolName ?? agent?.lastToolName ?? null,
      lastToolSummary: work?.lastToolSummary ?? agent?.lastToolSummary ?? null, error: agent?.error ?? null,
    };
  };
  for (const workflow of workflows.values()) {
    const run = projectWorkflowRun(workflow.run, workflow.status);
    if (!run.isActive) over.add(workflow);
    for (const phase of run.phases) {
      for (const agent of [...phase.agents].sort((a, b) => a.index - b.index)) {
        const work = agent.agentId === null ? undefined : byTask.get(agent.agentId);
        if (work) memberIds.add(work.taskId);
        entries.push(entry(workflow, workflowAgentKey(input.threadId, workflow.driver, workflow.subagentId, agent.index), agent, phase.title, work));
      }
    }
  }
  // Agents that run and did not fit into the snapshot's list.
  for (const work of live) {
    const workflow = work.parentTaskId === undefined ? undefined : workflows.get(work.parentTaskId);
    if (!workflow || memberIds.has(work.taskId)) continue;
    memberIds.add(work.taskId);
    // The live list still names it for a moment after its workflow ended.
    if (over.has(workflow)) continue;
    entries.push(entry(workflow, nativeAgentKey(input.threadId, liveWorkDriver(work), work.taskId), null, null, work));
  }
  return { live, memberIds, workflows, entries };
}

/** The agents of the same workflow, in start order: what the drawer steps through. */
export function workflowSiblings(entries: ReadonlyArray<AgentEntry>, agent: AgentEntry): AgentEntry[] {
  return agent.workflowKey == null ? [] : entries.filter((other) => other.workflowKey === agent.workflowKey);
}
