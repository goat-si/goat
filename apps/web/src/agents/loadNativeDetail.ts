import { isKnownTurnItem } from "@goat2/contracts-rs";
import { visibleInterval } from "../lib/visibleInterval.ts";
import type { HostClient } from "../host/client.ts";
import type { AgentDetailData } from "./AgentDetail.tsx";
import type { AgentEntry } from "./model.ts";
import { webT } from "../i18n/index.ts";

export const NATIVE_AGENT_POLL_MS = 2000;
const ACTIVE_NATIVE_ITEM_STATUSES = new Set(["pending", "running", "waiting"]);

async function readNativeTurnItem(
  client: Pick<HostClient, "command">,
  threadId: string,
  agent: AgentEntry,
  unavailableReason: string,
): Promise<{ readonly data: AgentDetailData; readonly stillActive: boolean }> {
  // A workflow's agent has no item. A host that can read its transcript takes the engine's id for it.
  const member = agent.workflowKey !== undefined;
  const itemId = agent.itemId ?? (member ? agent.subagentId : null);
  if (!itemId) return { data: { kind: "unavailable", reason: unavailableReason }, stillActive: false };
  const result = await client.command({
    type: "get_turn_item",
    threadId,
    itemId,
    ...(agent.runId ? { runId: agent.runId } : {}),
  });
  if (!result.ok) {
    if (member || result.error?.reason === "not_available") {
      return { data: { kind: "unavailable", reason: unavailableReason }, stillActive: false };
    }
    throw new Error(result.error?.message ?? webT("appError.agentActivityFailed"));
  }
  const item = result.value?.turnItem;
  if (!item || !isKnownTurnItem(item) || item.type !== "subagent") {
    return { data: { kind: "unavailable", reason: unavailableReason }, stillActive: false };
  }
  const subagentActivity = result.value?.subagentActivity ?? null;
  return {
    data: {
      kind: "available",
      activity: item.progress ?? null,
      finalResponse: item.result,
      task: item.prompt ?? null,
      model: item.model ?? null,
      durationMs: item.durationMs ?? null,
      ...(subagentActivity ? { subagentActivity } : {}),
    },
    stillActive: ACTIVE_NATIVE_ITEM_STATUSES.has(item.status),
  };
}

export async function loadNativeAgentDetail(
  client: Pick<HostClient, "command">,
  threadId: string,
  agent: AgentEntry,
  signal: AbortSignal,
  onUpdate: ((data: AgentDetailData) => void) | undefined,
  unavailableReason: string,
  pollMs = NATIVE_AGENT_POLL_MS,
): Promise<AgentDetailData> {
  const first = await readNativeTurnItem(client, threadId, agent, unavailableReason);
  if (
    !signal.aborted &&
    onUpdate &&
    first.data.kind === "available" &&
    (agent.lifecycle === "running" || first.stillActive)
  ) {
    let inFlight = false;
    const stop = () => {
      stopPolling();
      signal.removeEventListener("abort", stop);
    };
    const stopPolling = visibleInterval(() => {
      if (signal.aborted || inFlight) return;
      inFlight = true;
      void readNativeTurnItem(client, threadId, agent, unavailableReason)
        .then((next) => {
          if (signal.aborted) return;
          if (next.data.kind === "available") onUpdate(next.data);
          if (!next.stillActive) stop();
        })
        .catch(() => {
          // Keep the last good activity on transient background poll failures.
        })
        .finally(() => {
          inFlight = false;
        });
    }, pollMs);
    signal.addEventListener("abort", stop, { once: true });
  }
  return first.data;
}
