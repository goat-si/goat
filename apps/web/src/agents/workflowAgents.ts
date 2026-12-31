// The agents of a thread's workflows as entries of its agents list. A workflow agent has no turn item: the workflow's
// snapshot names it, and the live list has it while it runs.
import { projectWorkflowRun, type WorkflowAgentDisplayState, type WorkflowAgentView } from "@goat2/client/runtime/state/workflowRun";
import type { LiveWorkItem } from "@goat2/contracts-rs";
import { nativeRunKey, type AgentEntry, type AgentLifecycle, type NativeAgentRecord } from "./model.ts";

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

function workflowEntry(
  threadId: string, providerInstanceId: string | null, parent: NativeAgentRecord, key: string,
  agent: WorkflowAgentView | null, phase: string | null, work: LiveWorkItem | undefined,
): AgentEntry {
  const lifecycle = agent ? LIFECYCLES[agent.state] : "running";
  const durationMs = work?.durationMs ?? agent?.durationMs ?? null;
  const updatedAt = time(work?.updatedAt) ?? (parent.live ? null : parent.lastAt);
  return {
    key, origin: "provider_native", parentThreadId: threadId, childThreadId: null, itemId: null,
    runId: work?.runId ?? parent.runId ?? null, driver: parent.driver, subagentId: work?.taskId ?? agent?.agentId ?? null,
    title: agent?.label ?? work?.title ?? null, task: [parent.workflow?.workflowName, phase].filter(Boolean).join(" · ") || null,
    providerInstanceId, model: agent?.model ?? null, effort: null, lifecycle, needsYou: false,
    ...(lifecycle === "running" && work?.status === "waiting" ? { waiting: true as const } : {}),
    createdAt: time(work?.startedAt), updatedAt, summary: work?.progress ?? null, canOpen: false,
    canStop: lifecycle === "running" && work?.runId !== undefined && STOPPABLE.has(work.status), canOpenDetail: true,
    workflowKey: nativeAgentKey(threadId, parent.driver, parent.subagentId),
    durationMs, tokens: work?.tokens ?? agent?.tokens ?? null, toolCalls: work?.toolCalls ?? agent?.toolCalls ?? null,
    lastToolName: work?.lastToolName ?? agent?.lastToolName ?? null,
    lastToolSummary: work?.lastToolSummary ?? agent?.lastToolSummary ?? null, error: agent?.error ?? null,
  };
}

export function workflowAgentsOf(threadId: string, providerInstanceId: string | null, records: Iterable<NativeAgentRecord>) {
  const workflows = new Map<string, NativeAgentRecord>();
  const over = new Set<NativeAgentRecord>();
  const byTask = new Map<string, NativeAgentRecord>();
  const represented = new Set<NativeAgentRecord>();
  const scope = (record: NativeAgentRecord, id: string) => nativeRunKey(record.driver, record.runId, id);
  for (const record of records) {
    if (record.workflow) workflows.set(scope(record, record.subagentId), record);
    else if (record.live && !record.ending) byTask.set(scope(record, record.subagentId), record);
  }
  const entries: AgentEntry[] = [];
  for (const parent of workflows.values()) {
    if (!parent.workflow) continue;
    const run = projectWorkflowRun(parent.workflow, parent.status);
    if (!run.isActive) over.add(parent);
    for (const phase of run.phases) {
      for (const agent of [...phase.agents].sort((a, b) => a.index - b.index)) {
        const candidate = agent.agentId === null ? undefined : byTask.get(scope(parent, agent.agentId));
        const member = candidate?.parentTaskId && candidate.parentTaskId !== parent.subagentId ? undefined : candidate;
        if (member) represented.add(member);
        entries.push(workflowEntry(threadId, providerInstanceId, parent, workflowAgentKey(threadId, parent.driver, parent.subagentId, agent.index), agent, phase.title, member?.live));
      }
    }
  }
  // Agents that run and did not fit into the snapshot's list.
  for (const member of byTask.values()) {
    const workflow = member.parentTaskId && workflows.get(scope(member, member.parentTaskId));
    if (!workflow || represented.has(member)) continue;
    represented.add(member);
    // The live list still names it for a moment after its workflow ended.
    if (over.has(workflow)) continue;
    entries.push(workflowEntry(threadId, providerInstanceId, workflow, nativeAgentKey(threadId, member.driver, member.subagentId), null, null, member.live));
  }
  return { represented, entries };
}

/** The entry under `key`. A running agent the snapshot had left out goes by the engine's id until the snapshot lists it. */
export function findAgentEntry(entries: ReadonlyArray<AgentEntry>, key: string): AgentEntry | undefined {
  return entries.find((entry) => entry.key === key) ??
    entries.find((entry) => entry.workflowKey !== undefined && entry.driver !== null && entry.subagentId !== null && nativeAgentKey(entry.parentThreadId, entry.driver, entry.subagentId) === key);
}

/** The agents of the same workflow, in start order: what the drawer steps through. */
export function workflowSiblings(entries: ReadonlyArray<AgentEntry>, agent: AgentEntry): AgentEntry[] {
  return agent.workflowKey == null ? [] : entries.filter((other) => other.workflowKey === agent.workflowKey);
}
