import { assert, it } from "@effect/vitest";
import { ThreadId, type OrchestrationV2ThreadShell } from "@goat/contracts";
import * as Effect from "effect/Effect";
import type * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import { liveThreadShell } from "./McpToolAccess.testkit.ts";
import { listThreadPage } from "./threadListPage.ts";

it.effect(
  "a thread moving across a candidate batch boundary is neither duplicated nor skipped",
  () =>
    Effect.gen(function* () {
      const original = Array.from({ length: 501 }, (_, index) => ({
        ...liveThreadShell(ThreadId.make(`thread:${String(index).padStart(3, "0")}`)),
        activityRunStatus: "waiting" as const,
      }));
      let ordered = [...original];
      let changed = false;
      const threads = {
        listMcpThreadPage: (input: { readonly offset: number; readonly limit: number }) =>
          Effect.sync(() => {
            const snapshot = [...ordered];
            if (!changed) {
              changed = true;
              ordered = [snapshot[500]!, ...snapshot.slice(0, 500)];
            }
            return {
              total: snapshot.length,
              threads: snapshot.slice(input.offset, input.offset + input.limit),
              orderedThreadIds: snapshot.map((thread) => thread.id),
            };
          }),
        getShellSnapshot: (input: { readonly threadIds: ReadonlyArray<ThreadId> }) =>
          Effect.succeed({
            threads: ordered.filter((thread) => input.threadIds.includes(thread.id)),
            archivedThreads: [],
          }),
      } as unknown as ThreadManagementService.ThreadManagementService["Service"];
      const result = yield* listThreadPage(
        threads,
        { statuses: ["waiting"] },
        { includeSubagents: true, offset: 498, limit: 3 },
        0,
      );
      assert.equal(result.total, 501);
      assert.deepEqual(
        result.threads.map((thread: OrchestrationV2ThreadShell) => thread.id),
        ["thread:498", "thread:499", "thread:500"],
      );
    }),
);
