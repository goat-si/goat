import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { presentThreadShell } from "../state/models.ts";
import { resolveThreadListRowStatus } from "../state/threadListPriority.ts";
import { projectShellSnapshot } from "./shellProjection.ts";

// The phone thread list reads this projection with the web sidebar's status rule (resolveThreadListRowStatus): a thread
// whose own turn ended while its children run lists as "waiting", as in GOAT 1 (client-runtime models.ts:253,
// threadListPriority.ts:56 @ origin/dev aff016ec4).
const at = "2026-12-04T08:00:00Z";
const card = (id: string, changes: Partial<ThreadCard> = {}): ThreadCard => ({
  id, kind: "human", title: id, projectId: null, botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/work/repo" },
  engineRef: { driver: "codex", id: "codex-" + id }, status: "idle", needsYou: null, latestAnswerExcerpt: "answer", children: { total: 0, running: 0 }, followUpMode: "steer", archivedAt: null, updatedAt: at, epoch: "epoch", appliedSeq: 7, cardSeq: 1, ...changes,
} as ThreadCard);
const env = EnvironmentId.make("env-phone");
const listStatus = (cards: ThreadCard[], id: string) => {
  const shell = projectShellSnapshot(cards, [], "env-phone").threads.find((thread) => thread.id === id)!;
  return resolveThreadListRowStatus(presentThreadShell(env, shell));
};

describe("phone thread list: a thread whose turn ended while its children run", () => {
  it("lists as waiting while a child card runs and as ready once none does", () => {
    const parent = card("sweeps", { children: { total: 4, running: 4 } });
    const kids = [1, 2, 3, 4].map((i) => card("sweep-" + i, { kind: "worker", parent: { threadId: "sweeps", byItemId: "item-" + i }, status: "running", activeRunId: "run-" + i }));
    expect(listStatus([parent, ...kids], "sweeps")).toBe("waiting");
    const settled = card("sweeps", { children: { total: 4, running: 0, done: 4 } });
    const finished = kids.map(({ activeRunId: _run, ...kid }): ThreadCard => ({ ...kid, status: "idle" }));
    expect(listStatus([settled, ...finished], "sweeps")).toBe("ready");
  });

  it("lists as waiting when the host counts running children whose cards it has not sent", () => {
    expect(listStatus([card("counted", { children: { total: 2, running: 2 } })], "counted")).toBe("waiting");
  });

  it("keeps a running thread working", () => {
    const parent = card("busy", { status: "running", activeRunId: "run-busy", children: { total: 1, running: 1 } });
    const kid = card("busy-kid", { kind: "worker", parent: { threadId: "busy", byItemId: "item" }, status: "running", activeRunId: "run-kid" });
    expect(listStatus([parent, kid], "busy")).toBe("working");
  });

  it("keeps a running card working before its provider session is known (no engineRef), as relayed launches arrive", () => {
    const shellOf = (changes: Partial<ThreadCard>) =>
      presentThreadShell(env, projectShellSnapshot([card("launched", { engineRef: null, ...changes })], [], "env-phone").threads[0]!);
    expect(shellOf({ status: "running", activeRunId: "run-1" }).runtime).toMatchObject({ status: "running", activeRunId: "run-1" });
    expect(listStatus([card("launched", { engineRef: null, status: "running", activeRunId: "run-1" })], "launched")).toBe("working");
    // Idle with no run and no provider session is still "never ran".
    expect(shellOf({ status: "idle" }).runtime).toBeNull();
  });
});
