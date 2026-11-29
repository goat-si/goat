// traceFromV1Threads on synthetic v1 stored events. Run in a v1 export copy like the runner
// (run-v1.sh --unit copies this directory).
import { describe, expect, it } from "vite-plus/test";

import { archiveKey, traceFromV1Threads, v1RefusalCode } from "./traceFromV1Threads.ts";

const M = "thread:m";
const S = "thread:s";
const W = "/work/space";
let sequence = 0;
const thread = (id: string, extra: object = {}) => ({
  id, providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m1" }, runtimeMode: "auto-accept-edits",
  worktreePath: W, lineage: { parentThreadId: null }, archivedAt: null, ...extra,
});
const ev = (type: string, threadId: string, payload: any) => ({ sequence: ++sequence, event: { type, threadId, payload } });
const trace = (stored: any[], refusals: any[] = []) => traceFromV1Threads({
  scenario: { name: "synthetic" }, stored, threadAliases: new Map([[M, "main"], [S, "side"], ["thread:gone", "gone"]]), workspace: W, refusals,
});

describe("thread events", () => {
  it("maps creation with the side chat relation and settings, and archive times to shared stamps", () => {
    sequence = 0;
    const t1 = "2026-11-29T00:00:00.001Z";
    const t2 = { epochMilliseconds: Date.parse("2026-11-29T00:00:00.002Z") };
    const t = trace([
      ev("thread.created", M, thread(M)),
      ev("thread.created", S, thread(S, { sideChatOf: "thread:gone", worktreePath: "/elsewhere" })),
      ev("thread.archived", S, thread(S, { archivedAt: t1 })),
      ev("thread.archived", M, thread(M, { archivedAt: t1 })),
      ev("thread.unarchived", M, thread(M)),
      ev("thread.archived", M, thread(M, { archivedAt: t2 })),
    ], [{ watermark: 3, event: { kind: "command.refused", thread: "main", command: "x", code: "OrchestratorDispatchError" } }]);
    expect(t.outcome).toEqual({ outcome: "ok" });
    expect(t.events).toEqual([
      { seq: 1, kind: "thread.created", thread: "main", threadKind: "user", model: "m1", runtimeMode: "auto-accept-edits", provider: "codex", cwd: "<workspace>" },
      { seq: 2, kind: "thread.created", thread: "side", threadKind: "user", sideChatOf: "gone", model: "m1", runtimeMode: "auto-accept-edits", provider: "codex", cwd: "/elsewhere" },
      { seq: 3, kind: "thread.archived", thread: "side", archived: true, stamp: "a1" },
      { seq: 4, kind: "command.refused", thread: "main", command: "x", code: "OrchestratorDispatchError" },
      { seq: 5, kind: "thread.archived", thread: "main", archived: true, stamp: "a1" },
      { seq: 6, kind: "thread.archived", thread: "main", archived: false },
      { seq: 7, kind: "thread.archived", thread: "main", archived: true, stamp: "a2" },
    ]);
  });

  it("is incomplete on an event it does not map, and on a thread with a lineage parent", () => {
    sequence = 0;
    expect(trace([ev("thread.created", M, thread(M)), ev("run.created", M, { id: "r" })]).outcome.outcome).toBe("incomplete");
    sequence = 0;
    expect(trace([ev("thread.created", M, thread(M, { lineage: { parentThreadId: S } }))]).incomplete).toBe(true);
  });

  it("is incomplete on any thread event other than created, archived and unarchived", () => {
    for (const type of ["thread.metadata-updated", "thread.deleted", "thread.runtime-mode-updated", "thread.model-selection-updated", "thread.provider-switched"]) {
      sequence = 0;
      const t = trace([ev("thread.created", M, thread(M)), ev(type, M, thread(M))]);
      expect(t.outcome).toEqual({ outcome: "incomplete", reason: "v1 event " + type + " is not mapped by the thread runner" });
    }
  });

  it("is incomplete on an archive event that does not archive, or an unarchive that does not unarchive", () => {
    const at = "2026-11-29T00:00:00.001Z";
    sequence = 0;
    expect(trace([ev("thread.created", M, thread(M)), ev("thread.archived", M, thread(M))]).incomplete).toBe(true);
    sequence = 0;
    expect(trace([ev("thread.created", M, thread(M)), ev("thread.unarchived", M, thread(M, { archivedAt: at }))]).incomplete).toBe(true);
    sequence = 0;
    expect(trace([ev("thread.created", M, thread(M)), ev("thread.archived", M, thread(M, { archivedAt: at })), ev("thread.archived", M, thread(M, { archivedAt: at }))]).incomplete).toBe(true);
  });

  it("codes the two archive refusals and keeps the tag for any other", () => {
    expect(v1RefusalCode("OrchestratorDispatchError", "Thread thread:parity:main is already archived.")).toBe("already_archived");
    expect(v1RefusalCode("OrchestratorDispatchError", "Thread thread:parity:side1 is not archived.")).toBe("not_archived");
    expect(v1RefusalCode("OrchestratorDispatchError", "Thread thread:parity:main is no longer empty.")).toBe("OrchestratorDispatchError");
    expect(v1RefusalCode("SomeOtherError", "Thread thread:parity:main is not archived.")).toBe("SomeOtherError");
  });

  it("reads both archive time forms as the same millisecond", () => {
    expect(archiveKey("2026-11-29T00:00:00.002Z")).toBe(archiveKey({ epochMilliseconds: Date.parse("2026-11-29T00:00:00.002Z") }));
    expect(archiveKey(null)).toBeNull();
  });
});
