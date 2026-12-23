// What the person asked of a heavy agent in the machine warning (RailHostPressureWarning.tsx): stopping it, or moving it
// to a healthier machine. Kept outside the popover, since a move takes minutes and the popover closes: the outcome is
// then a toast. The host owns the move and answers with its phase, so the same request is sent again until it ends.
import "./i18n/groups/hostPressureAgents.ts";
import type { HostAgentLoad, HostOffloadRecommendation, ThreadOffloadResult } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { toastManager } from "./components/ui/toast.tsx";
import type { StrainedMachine } from "./hostLoad.ts";
import type { useOptionalHostClient } from "./host/HostProvider";
import type { useWebT } from "./i18n/index.ts";

type WebT = ReturnType<typeof useWebT>;
type Client = NonNullable<ReturnType<typeof useOptionalHostClient>>;

export type AgentAction =
  | { readonly kind: "stopping" }
  | { readonly kind: "moving"; readonly agent: HostAgentLoad; readonly target: string }
  /** The target may already run it: only trying again, or keeping it here, ends this. */
  | { readonly kind: "unsettled"; readonly agent: HostAgentLoad; readonly message: string }
  | { readonly kind: "failed"; readonly message: string };

const POLL_MS = 2000;
/** The open question about each unsettled move: it outlives the popover, which closes when the pressure ends. */
const questions = new Map<string, string>();
let actions: ReadonlyMap<string, AgentAction> = new Map();
const listeners = new Set<() => void>();

const keyOf = (machine: StrainedMachine, threadId: string) => machine.nodeId + "\n" + threadId;

function set(key: string, action: AgentAction | null): void {
  const next = new Map(actions);
  if (action === null) next.delete(key);
  else next.set(key, action);
  actions = next;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

export function useAgentActions(): ReadonlyMap<string, AgentAction> {
  return useSyncExternalStore(subscribe, () => actions, () => actions);
}

export const agentAction = (all: ReadonlyMap<string, AgentAction>, machine: StrainedMachine, threadId: string) =>
  all.get(keyOf(machine, threadId)) ?? null;

/** The machine's agents, and those still being moved: a stopped agent leaves the measured list before its move ends. */
export function agentsShown(all: ReadonlyMap<string, AgentAction>, machine: StrainedMachine): ReadonlyArray<HostAgentLoad> {
  const measured = new Set(machine.topAgents.map((agent) => agent.threadId as string));
  const leaving = [...all].flatMap(([key, action]) =>
    (action.kind === "moving" || action.kind === "unsettled") && key.startsWith(machine.nodeId + "\n") && !measured.has(action.agent.threadId)
      ? [action.agent]
      : [],
  );
  return [...machine.topAgents, ...leaving];
}

/** Asks what to do about a move the target did not confirm, until the person answers or it settles. */
function askAbout(key: string, title: string, message: string, t: WebT, again: () => void, keep: () => void): void {
  closeQuestion(key);
  questions.set(key, toastManager.add({
    type: "warning", title, description: message, timeout: 0,
    actionProps: { children: t("rail.hostPressureAgents.tryAgain"), onClick: again },
    data: { actionLayout: "stacked-end", secondaryActionProps: { children: t("rail.hostPressureAgents.keepHere"), onClick: keep } },
  }));
}

function closeQuestion(key: string): void {
  const open = questions.get(key);
  questions.delete(key);
  if (open !== undefined) toastManager.close(open);
}

const machineOf = (machine: StrainedMachine) => (machine.local ? {} : { machine: { nodeId: machine.nodeId, name: machine.name } });

/** This machine ends the engine at once, fenced by the run the person sees; another machine gets its ordinary stop. */
export async function stopAgent(client: Client, t: WebT, machine: StrainedMachine, agent: HostAgentLoad): Promise<void> {
  const key = keyOf(machine, agent.threadId);
  if (actions.get(key)?.kind === "stopping") return;
  set(key, { kind: "stopping" });
  const runId = client.getSnapshot().state.cards[agent.threadId]?.activeRunId;
  const answer = machine.local
    ? await client.changeOrchestration({
        op: "force_stop",
        input: { threadId: agent.threadId, reason: t("rail.hostPressureAgents.forceStop"), ...(runId ? { runId } : {}) },
      })
    : await client.command({ type: "stop_thread", threadId: agent.threadId, ...machineOf(machine) });
  set(key, answer.ok ? null : { kind: "failed", message: answer.error?.message || t("rail.hostPressureAgents.actionFailed") });
}

const open = (move: ThreadOffloadResult) => !["moved", "failed", "abandoned"].includes(move.phase);

export async function moveAgent(
  client: Client, t: WebT, machine: StrainedMachine, agent: HostAgentLoad, plan: HostOffloadRecommendation | null,
): Promise<void> {
  const key = keyOf(machine, agent.threadId);
  if (actions.get(key)?.kind === "moving") return;
  const target = plan?.targetName ?? plan?.targetNodeId ?? "";
  closeQuestion(key);
  set(key, { kind: "moving", agent, target });
  const failed = (message: string | undefined) => {
    const text = message || t("rail.hostPressureAgents.actionFailed");
    set(key, { kind: "failed", message: text });
    toastManager.add({ type: "error", title: t("rail.hostPressureAgents.notMoved", { title: agent.title }), description: text });
  };
  const requestId = crypto.randomUUID();
  let known = false;
  for (;;) {
    const answer = await client.command({
      type: "offload_thread", threadId: agent.threadId, sourceNodeId: machine.nodeId,
      ...(plan?.targetNodeId ? { targetNodeId: plan.targetNodeId } : {}), ...machineOf(machine),
    }, requestId);
    const move = answer.ok ? answer.value?.threadOffload : undefined;
    if (move === undefined) {
      // A lost answer about a move the host already took is no failure of the move: ask again.
      if (!known || answer.ok) return failed(answer.error?.message);
    } else if (!open(move)) {
      if (move.phase !== "moved") return failed(move.message);
      set(key, null);
      toastManager.add({ type: "success", title: t("rail.hostPressureAgents.movedToHost", { title: agent.title, name: target || move.targetNodeId }) });
      return;
    } else if (move.message) {
      set(key, { kind: "unsettled", agent, message: move.message });
      askAbout(key, t("rail.hostPressureAgents.unconfirmed", { title: agent.title, name: target || move.targetNodeId }), move.message, t,
        () => void moveAgent(client, t, machine, agent, plan), () => void keepAgent(client, t, machine, agent));
      return;
    } else {
      known = true;
    }
    await new Promise((resolve) => setTimeout(resolve, POLL_MS));
  }
}

/** Gives up a move whose outcome is unknown and restores the thread here. */
export async function keepAgent(client: Client, t: WebT, machine: StrainedMachine, agent: HostAgentLoad): Promise<void> {
  const key = keyOf(machine, agent.threadId);
  const answer = await client.command({
    type: "offload_thread", threadId: agent.threadId, sourceNodeId: machine.nodeId, abandon: true, ...machineOf(machine),
  });
  if (!answer.ok) {
    // Still unsettled: the question and its two answers stay.
    const message = answer.error?.message || t("rail.hostPressureAgents.actionFailed");
    set(key, { kind: "unsettled", agent, message });
    toastManager.add({ type: "error", title: agent.title, description: message });
    return;
  }
  closeQuestion(key);
  set(key, null);
  const message = answer.value?.threadOffload?.message;
  if (message) toastManager.add({ type: "info", title: agent.title, description: message });
}
