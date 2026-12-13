import { threadSearchMatchKey } from "@goat2/client-runtime/state/thread-search";
import { presentThreadShell } from "@goat2/client-runtime/state/models";
import {
  EnvironmentId,
  ProjectId,
  RunId,
  RuntimeRequestId,
  ThreadId,
  type OrchestrationV2ThreadShell,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vite-plus/test";

import { makeRawThreadShell, makeThreadShellFixture } from "../../test-fixtures";
import { buildThreadListV2Items } from "./threadListV2";

const NOW = "2026-06-02T00:00:00.000Z";
const localEnvironmentId = EnvironmentId.make("travel-mac");
const homeEnvironmentId = EnvironmentId.make("home-mac");

const homeThread = (id: string, raw: Partial<OrchestrationV2ThreadShell> = {}) =>
  presentThreadShell(
    homeEnvironmentId,
    makeRawThreadShell({
      id: ThreadId.make(id),
      title: id,
      projectId: ProjectId.make("home-only-project"),
      latestRunId: RunId.make(`run-${id}`),
      status: "completed",
      ...raw,
    }),
  );

describe("thread list project filter", () => {
  it("keeps active work from every machine visible, but not finished history or subagents", () => {
    const threads = [
      makeThreadShellFixture({
        environmentId: localEnvironmentId,
        id: ThreadId.make("in-scope"),
        title: "in-scope",
        projectId: ProjectId.make("project-1"),
      }),
      homeThread("running", { status: "running", activeRunId: RunId.make("run-running") }),
      homeThread("question", {
        pendingRuntimeRequest: {
          id: RuntimeRequestId.make("question"),
          kind: "user_input",
          createdAt: DateTime.makeUnsafe(NOW),
        },
      }),
      homeThread("finished"),
      homeThread("subagent", {
        status: "running",
        activeRunId: RunId.make("run-subagent"),
        lineage: {
          rootThreadId: ThreadId.make("running"),
          parentThreadId: ThreadId.make("running"),
          relationshipToParent: "subagent",
        },
      }),
    ];
    const layout = buildThreadListV2Items({
      threads,
      environmentId: null,
      projectRefs: [{ environmentId: localEnvironmentId, projectId: ProjectId.make("project-1") }],
      searchQuery: "",
      now: NOW,
    });
    expect(layout.items.map((item) => item.thread.id).toSorted()).toEqual([
      "in-scope",
      "question",
      "running",
    ]);
  });

  it("keeps a thread with messages queued on this device, whatever its project", () => {
    const settled = { ...homeThread("queued"), settledOverride: "settled" as const };
    const layout = buildThreadListV2Items({
      threads: [settled],
      environmentId: null,
      projectRefs: [{ environmentId: localEnvironmentId, projectId: ProjectId.make("project-1") }],
      searchQuery: "",
      now: NOW,
      queuedThreadKeys: new Set([`${homeEnvironmentId}:queued`]),
    });
    expect(layout.items.map((item) => item.thread.id)).toEqual(["queued"]);
  });
});

describe("Home project window", () => {
  const projectId = ProjectId.make("project-1");
  const row = (id: string) => makeThreadShellFixture({
    environmentId: localEnvironmentId, projectId, id: ThreadId.make(id), title: id,
  });
  const scope = {
    pageProjectThreads: true, settledLimit: 10, searchQuery: "", now: NOW, environmentId: null,
    projectRefs: [{ environmentId: localEnvironmentId, projectId }],
  };
  it("keeps selection, priority, pin, explicit active and queued work outside the idle cutoff", () => {
    const threads = [
      ...Array.from({ length: 1000 }, (_, i) => row(`idle-${i}`)),
      { ...row("pin"), pinnedAt: NOW },
      { ...row("urgent"), hasPendingApprovals: true },
      { ...row("explicit"), settledOverride: "active" as const },
      row("queued"),
    ];
    const result = buildThreadListV2Items({
      ...scope, threads, selectedThreadKey: `${localEnvironmentId}:idle-999`,
      queuedThreadKeys: new Set([`${localEnvironmentId}:queued`]),
    });
    const shown = result.items.map(item => item.thread.id);
    expect(shown).toHaveLength(15);
    expect(shown).toEqual(expect.arrayContaining(["idle-999", "pin", "urgent", "explicit", "queued"]));
    expect(result.projectWindow?.hiddenIdle).toBe(989);
  });

  it("shares the limit with settled roots, preserving the legacy shelf frontier and selection on collapse", () => {
    const threads = Array.from({ length: 1000 }, (_, i) => ({
      ...row(`settled-${i}`),
      settledOverride: "settled" as const,
      settledAt: new Date(Date.parse(NOW) - i * 1000).toISOString(),
      updatedAt: new Date(Date.parse(NOW) + i * 1000).toISOString(),
    }));
    const input = {
      ...scope, threads: [...threads, { ...row("idle"), latestUserMessageAt: NOW }],
      selectedThreadKey: `${localEnvironmentId}:settled-999`,
      unloadedSettledCount: 10,
      isListedSettled: (thread: ReturnType<typeof row>) => thread.id !== "settled-1",
    };
    const list = buildThreadListV2Items(input);
    expect(list.items.map(item => item.thread.id)).toEqual([
      "idle", "settled-0", ...threads.slice(2, 10).map(thread => thread.id), "settled-999",
    ]);
    expect(list.hiddenSettledCount).toBe(1000);
    expect(buildThreadListV2Items({ ...input, settledShelfExpanded: false }).items.map(item =>
      item.thread.id)).toEqual(["idle", "settled-999"]);
  });

  it("filters title and content results by project even for running work from another project", () => {
    const threads = [
      row("match"),
      homeThread("match-other", { status: "running", activeRunId: RunId.make("run-other") }),
      row("snippet"),
    ];
    const result = buildThreadListV2Items({
      ...scope, threads, searchQuery: "match", matchedThreadKeys: new Set([
        threadSearchMatchKey({ environmentId: localEnvironmentId, threadId: ThreadId.make("snippet") }),
        threadSearchMatchKey({ environmentId: homeEnvironmentId, threadId: ThreadId.make("match-other") }),
      ]),
    });
    expect(result.items.map(item => item.thread.id)).toEqual(["match", "snippet"]);
    expect(result.projectWindow).toBeUndefined();
  });
});
