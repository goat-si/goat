import { isSideChatThread, type OrchestratorMcpThreadListInput } from "@goat/contracts";
import * as Effect from "effect/Effect";
import { isSnoozed } from "../orchestration-v2/ThreadSettlementService.ts";
import type * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import type { McpPageStatus } from "../orchestration-v2/ProjectionMcpThreadPage.ts";
import { listedThreadStatus, threadSettlement } from "./threadListView.ts";

export const listThreadPage = Effect.fn("OrchestratorMcpService.listThreadPage")(function* (
  threads: ThreadManagementService.ThreadManagementService["Service"],
  input: OrchestratorMcpThreadListInput,
  query: Parameters<
    ThreadManagementService.ThreadManagementService["Service"]["listMcpThreadPage"]
  >[0],
  nowMs: number,
) {
  const statuses =
    input.statuses === undefined || input.statuses.length === 0 ? null : new Set(input.statuses);
  const sqlStatuses =
    input.statuses !== undefined &&
    input.statuses.length > 0 &&
    input.statuses.every(
      (status): status is McpPageStatus =>
        status === "preparing" || status === "starting" || status === "running",
    )
      ? input.statuses
      : undefined;
  const needsScan =
    input.snoozed !== undefined ||
    input.titleContains !== undefined ||
    (statuses !== null && sqlStatuses === undefined);
  if (!needsScan) return yield* threads.listMcpThreadPage({ ...query, statuses: sqlStatuses });
  const titleContains = input.titleContains?.toLocaleLowerCase();
  return yield* threads.listMcpThreadPage({
    ...query,
    statuses: sqlStatuses,
    matchesShell: (thread) =>
      (query.projectId === undefined || thread.projectId === query.projectId) &&
      (query.includeSubagents ||
        (thread.lineage.relationshipToParent !== "subagent" && !isSideChatThread(thread))) &&
      (statuses === null || statuses.has(listedThreadStatus(thread))) &&
      (input.settled === undefined || threadSettlement(thread).settled === input.settled) &&
      (input.snoozed === undefined || isSnoozed(thread, nowMs) === input.snoozed) &&
      (titleContains === undefined || thread.title.toLocaleLowerCase().includes(titleContains)),
  });
});
