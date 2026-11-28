import {
  isSideChatThread,
  type OrchestratorMcpThreadListInput,
  type OrchestrationV2ThreadShell,
} from "@goat/contracts";
import * as Effect from "effect/Effect";
import { isSnoozed } from "../orchestration-v2/ThreadSettlementService.ts";
import type * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import type { McpPageStatus } from "../orchestration-v2/ProjectionMcpThreadPage.ts";
import { listedThreadStatus, threadSettlement } from "./threadListView.ts";

const CANDIDATE_PAGE_SIZE = 500;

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
  const candidates = yield* threads.listMcpThreadPage({
    ...query,
    statuses: sqlStatuses,
    offset: 0,
    limit: 0,
  });
  const page: Array<OrchestrationV2ThreadShell> = [];
  let total = 0;
  const titleContains = input.titleContains?.toLocaleLowerCase();
  for (let offset = 0; offset < candidates.orderedThreadIds.length; offset += CANDIDATE_PAGE_SIZE) {
    const ids = candidates.orderedThreadIds.slice(offset, offset + CANDIDATE_PAGE_SIZE);
    const snapshot = yield* threads.getShellSnapshot({ location: "active", threadIds: ids });
    const byId = new Map(snapshot.threads.map((thread) => [thread.id, thread]));
    for (const id of ids) {
      const thread = byId.get(id);
      if (thread === undefined) continue;
      if (query.projectId !== undefined && thread.projectId !== query.projectId) continue;
      if (
        !query.includeSubagents &&
        (thread.lineage.relationshipToParent === "subagent" || isSideChatThread(thread))
      )
        continue;
      if (statuses !== null && !statuses.has(listedThreadStatus(thread))) continue;
      if (input.settled !== undefined && threadSettlement(thread).settled !== input.settled)
        continue;
      if (input.snoozed !== undefined && isSnoozed(thread, nowMs) !== input.snoozed) continue;
      if (titleContains !== undefined && !thread.title.toLocaleLowerCase().includes(titleContains))
        continue;
      if (total >= query.offset && page.length < query.limit) page.push(thread);
      total++;
    }
    if (offset + CANDIDATE_PAGE_SIZE < candidates.orderedThreadIds.length) yield* Effect.yieldNow;
  }
  return { threads: page, total };
});
