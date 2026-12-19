import {
  EnvironmentId,
  ProjectId,
  RunId,
  RuntimeRequestId,
  ThreadId,
  type OrchestrationV2ShellSnapshot,
  type OrchestrationV2ThreadShell,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { Atom, AtomRegistry } from "effect/reactivity";
import { describe, expect, it, vi } from "vite-plus/test";

import { PrimaryConnectionTarget } from "../connection/model.ts";
import { childThreadRequestsTitle } from "./models.ts";
import { v2Now, v2ShellSnapshot, v2ThreadShell } from "./orchestrationV2TestFixtures.ts";
import { applyShellStreamEvent } from "./shellReducer.ts";
import { isThreadWorking } from "./threadInbox.ts";
import { childThreadInputsTitle, createEnvironmentThreadShellAtoms } from "./threadShell.ts";

const environmentId = EnvironmentId.make("environment-v2");
const remoteEnvironmentId = EnvironmentId.make("remote-environment-v2");
const otherProjectId = ProjectId.make("other-project");

function makeHarness(environmentIds: ReadonlyArray<EnvironmentId> = [environmentId]) {
  const snapshotAtom = Atom.family((_environmentId: EnvironmentId) =>
    Atom.make<OrchestrationV2ShellSnapshot | null>(v2ShellSnapshot),
  );
  const catalogValueAtom = Atom.make({
    isReady: true,
    entries: new Map(
      environmentIds.map((id) => [
        id,
        {
          target: new PrimaryConnectionTarget({
            environmentId: id,
            label: "Environment",
            httpBaseUrl: "https://example.test",
            wsBaseUrl: "wss://example.test",
          }),
          profile: Option.none(),
          enabled: true,
        },
      ]),
    ),
  });
  return {
    registry: AtomRegistry.make(),
    snapshotAtom,
    catalogValueAtom,
    threads: createEnvironmentThreadShellAtoms({ catalogValueAtom, snapshotAtom }),
  };
}

describe("v2 thread shell lists", () => {
  it("does not build a second full map for a changed row in one environment", () => {
    const h = makeHarness();
    const rows = Array.from({ length: 8000 }, (_, i) => ({
      ...v2ThreadShell, id: ThreadId.make(`single-${i}`),
    }));
    h.registry.set(h.snapshotAtom(environmentId), { ...v2ShellSnapshot, threads: rows });
    const dispose = h.registry.mount(h.threads.quietThreadShellsAtom);
    const before = h.registry.get(h.threads.quietThreadShellsAtom);
    const changed = [...rows];
    changed[4000] = { ...rows[4000]!, title: "changed" };
    const sets = vi.spyOn(Map.prototype, "set");
    try {
      h.registry.set(h.snapshotAtom(environmentId), { ...v2ShellSnapshot, threads: changed });
      const after = h.registry.get(h.threads.quietThreadShellsAtom);
      expect(after[4000]?.title).toBe("changed");
      expect(after.every((row, i) => i === 4000 || row === before[i])).toBe(true);
      expect(sets.mock.calls.length).toBeLessThan(1000);
    } finally {
      sets.mockRestore();
      dispose();
      h.registry.dispose();
    }
  });
  it("reuses an unchanged 8000-row environment without walking its rows", () => {
    const h = makeHarness([environmentId, remoteEnvironmentId]);
    let reads = 0;
    const rows = Array.from({ length: 8000 }, (_, i) => {
      const id = ThreadId.make(`fleet-${i}`);
      return { ...v2ThreadShell, get id() { reads++; return id; } };
    });
    h.registry.set(h.snapshotAtom(remoteEnvironmentId), { ...v2ShellSnapshot, threads: rows });
    h.registry.set(h.snapshotAtom(environmentId), { ...v2ShellSnapshot, threads: [v2ThreadShell] });
    const dispose = h.registry.mount(h.threads.quietThreadShellsAtom);
    const before = h.registry.get(h.threads.quietThreadShellsAtom);
    reads = 0;
    h.registry.set(h.snapshotAtom(environmentId), {
      ...v2ShellSnapshot, threads: [{ ...v2ThreadShell, title: "changed" }],
    });
    const after = h.registry.get(h.threads.quietThreadShellsAtom);
    expect(after[0]?.title).toBe("changed");
    expect(after.slice(1).every((row, i) => row === before[i + 1])).toBe(true);
    expect(reads).toBe(0);
    const changed = [...rows];
    changed[4000] = { ...rows[4000]!, title: "one changed" };
    h.registry.set(h.snapshotAtom(remoteEnvironmentId), { ...v2ShellSnapshot, threads: changed });
    const updated = h.registry.get(h.threads.quietThreadShellsAtom);
    expect(updated[4001]?.title).toBe("one changed");
    expect(updated.every((row, i) => i === 4001 || row === after[i])).toBe(true);
    dispose();
    h.registry.dispose();
  });

  it("reuses the unchanged live shell slice for another environment", () => {
    const h = makeHarness([environmentId, remoteEnvironmentId]);
    let reads = 0;
    const rows = Array.from({ length: 100 }, (_, i) => {
      const id = ThreadId.make(`live-${i}`);
      return { ...v2ThreadShell, get id() { reads++; return id; } };
    });
    h.registry.set(h.snapshotAtom(remoteEnvironmentId), { ...v2ShellSnapshot, threads: rows });
    h.registry.set(h.snapshotAtom(environmentId), { ...v2ShellSnapshot, threads: [v2ThreadShell] });
    const dispose = h.registry.mount(h.threads.threadShellsAtom);
    const before = h.registry.get(h.threads.threadShellsAtom);
    reads = 0;
    h.registry.set(h.snapshotAtom(environmentId), {
      ...v2ShellSnapshot, threads: [{ ...v2ThreadShell, title: "changed" }],
    });
    const after = h.registry.get(h.threads.threadShellsAtom);
    expect(after.slice(1).every((row, i) => row === before[i + 1])).toBe(true);
    expect(reads).toBe(0);
    dispose();
    h.registry.dispose();
  });
  it("builds no child index while no child asks for input", () => {
    const { registry, threads, snapshotAtom } = makeHarness();
    let parentIdReads = 0;
    const child = {
      ...v2ThreadShell,
      id: ThreadId.make("child"),
      creationSource: "mcp" as const,
      lineage: {
        rootThreadId: v2ThreadShell.id,
        relationshipToParent: "subagent" as const,
        get parentThreadId() {
          parentIdReads++;
          return v2ThreadShell.id;
        },
      },
    };
    const inputs = threads.childThreadInputsAtom({ environmentId, threadId: v2ThreadShell.id });
    const dispose = registry.mount(inputs);
    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      threads: [v2ThreadShell, child],
    });
    expect(registry.get(inputs)).toEqual([]);
    expect(parentIdReads).toBe(0);
    dispose();
    registry.dispose();
  });

  it("keeps mounted thread environment ids stable across streaming and same-environment additions", () => {
    const { registry, threads, snapshotAtom } = makeHarness();
    const snapshot = { ...v2ShellSnapshot, threads: [v2ThreadShell] };
    registry.set(snapshotAtom(environmentId), snapshot);
    let notifications = 0;
    const dispose = registry.subscribe(
      threads.threadEnvironmentIdsAtom,
      () => {
        notifications += 1;
      },
      { immediate: true },
    );
    const before = registry.get(threads.threadEnvironmentIdsAtom);
    const initialNotifications = notifications;
    expect([...before]).toEqual([environmentId]);
    registry.set(snapshotAtom(environmentId), {
      ...snapshot,
      threads: [{ ...v2ThreadShell, title: "Streaming" }],
    });
    expect(registry.get(threads.threadEnvironmentIdsAtom)).toBe(before);
    expect(notifications).toBe(initialNotifications);
    registry.set(snapshotAtom(environmentId), {
      ...snapshot,
      threads: [v2ThreadShell, { ...v2ThreadShell, id: ThreadId.make("second") }],
    });
    expect(registry.get(threads.threadEnvironmentIdsAtom)).toBe(before);
    expect(notifications).toBe(initialNotifications);
    registry.set(snapshotAtom(environmentId), { ...snapshot, threads: [] });
    expect([...registry.get(threads.threadEnvironmentIdsAtom)]).toEqual([]);
    expect(notifications).toBe(initialNotifications + 1);
    dispose();
    registry.dispose();
  });
  it("preserves ordered reference arrays when a middle thread changes", () => {
    const { registry, threads, snapshotAtom } = makeHarness();
    const snapshot = {
      ...v2ShellSnapshot,
      threads: ["a", "b", "c"].map((id) => ({ ...v2ThreadShell, id: ThreadId.make(id) })),
    };
    registry.set(snapshotAtom(environmentId), snapshot);
    const dispose = registry.mount(threads.threadRefsAtom);
    const before = registry.get(threads.threadRefsAtom);
    registry.set(
      snapshotAtom(environmentId),
      applyShellStreamEvent(snapshot, {
        kind: "thread.updated",
        location: "active",
        sequence: 1,
        thread: { ...snapshot.threads[1]!, title: "Updated" },
      }),
    );
    expect(registry.get(threads.threadRefsAtom)).toBe(before);
    dispose();
    registry.dispose();
  });

  it("keeps navigation stable on hidden subagent updates and retains user forks", () => {
    const { registry, threads, snapshotAtom } = makeHarness();
    const root = v2ThreadShell;
    const child = {
      ...root,
      id: ThreadId.make("child"),
      lineage: {
        ...root.lineage,
        parentThreadId: root.id,
        relationshipToParent: "subagent" as const,
      },
    };
    const fork = {
      ...child,
      id: ThreadId.make("fork"),
      lineage: { ...child.lineage, relationshipToParent: "fork" as const },
    };
    const snapshot = { ...v2ShellSnapshot, threads: [root, child, fork] };
    registry.set(snapshotAtom(environmentId), snapshot);
    const dispose = registry.mount(threads.navigationThreadShellsAtom);
    const before = registry.get(threads.navigationThreadShellsAtom);
    expect(before.map((thread) => thread.id)).toEqual([root.id, fork.id]);
    registry.set(snapshotAtom(environmentId), {
      ...snapshot,
      threads: [root, { ...child, title: "Child streaming" }, fork],
    });
    expect(registry.get(threads.navigationThreadShellsAtom)).toBe(before);
    expect(registry.get(threads.threadShellsAtom)).toHaveLength(3);
    dispose();
    registry.dispose();
  });

  it("keeps a live subagent question visible without flagging its parent", () => {
    const { registry, threads, snapshotAtom } = makeHarness();
    const root = v2ThreadShell;
    const child = {
      ...root,
      id: ThreadId.make("child"),
      creationSource: "mcp" as const,
      status: "running" as const,
      activityRunStatus: "running" as const,
      lineage: {
        ...root.lineage,
        parentThreadId: root.id,
        relationshipToParent: "subagent" as const,
      },
      pendingRuntimeRequest: {
        id: RuntimeRequestId.make("question"),
        kind: "user_input" as const,
        createdAt: v2Now,
      },
    };
    const inputs = threads.childThreadInputsAtom({ environmentId, threadId: root.id });
    const dispose = registry.mount(inputs);
    registry.set(snapshotAtom(environmentId), { ...v2ShellSnapshot, threads: [root, child] });
    expect(registry.get(inputs).map((thread) => thread.id)).toEqual([child.id]);
    expect(
      registry.get(threads.threadShellAtom({ environmentId, threadId: root.id }))
        ?.pendingSubagentRequest,
    ).toBeNull();
    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      threads: [root, { ...child, status: "queued" as const }],
    });
    expect(registry.get(inputs).map((thread) => thread.id)).toEqual([child.id]);
    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      threads: [root, { ...child, status: "completed" as const, activityRunStatus: null }],
    });
    expect(registry.get(inputs)).toEqual([]);
    const { activityRunStatus: _omitted, ...legacyChild } = child;
    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      threads: [root, { ...legacyChild, status: "completed" as const }],
    });
    expect(registry.get(inputs)).toEqual([]);
    dispose();
    registry.dispose();
  });

  it("flags the parent while a live subagent waits on a secret card", () => {
    const { registry, threads, snapshotAtom } = makeHarness();
    const root = v2ThreadShell;
    const child = {
      ...root,
      id: ThreadId.make("child"),
      creationSource: "mcp" as const,
      status: "running" as const,
      activityRunStatus: "running" as const,
      lineage: {
        ...root.lineage,
        parentThreadId: root.id,
        relationshipToParent: "subagent" as const,
      },
      pendingRuntimeRequest: {
        id: RuntimeRequestId.make("secret-card"),
        kind: "user_input" as const,
        createdAt: v2Now,
        blocking: true,
        userOnly: true,
      },
    };
    registry.set(snapshotAtom(environmentId), { ...v2ShellSnapshot, threads: [root, child] });
    expect(
      registry.get(threads.threadShellAtom({ environmentId, threadId: root.id }))
        ?.pendingSubagentRequest,
    ).toBe("user_input");
    registry.dispose();
  });

  it("keeps the parent at Input needed while a finished subagent's handoff card is still pending", () => {
    const { registry, threads, snapshotAtom } = makeHarness();
    const root = v2ThreadShell;
    const child = {
      ...root,
      id: ThreadId.make("child"),
      creationSource: "mcp" as const,
      status: "idle" as const,
      activityRunStatus: null,
      lineage: {
        ...root.lineage,
        parentThreadId: root.id,
        relationshipToParent: "subagent" as const,
      },
      pendingRuntimeRequest: {
        id: RuntimeRequestId.make("handoff-card"),
        kind: "user_input" as const,
        createdAt: v2Now,
        blocking: true,
        userOnly: true,
      },
    };
    registry.set(snapshotAtom(environmentId), { ...v2ShellSnapshot, threads: [root, child] });
    expect(
      registry.get(threads.threadShellAtom({ environmentId, threadId: root.id }))
        ?.pendingSubagentRequest,
    ).toBe("user_input");
    registry.dispose();
  });

  it.each([
    { status: "running", activityRunStatus: "running" },
    { status: "completed", activityRunStatus: null },
  ] as const)("shows a $status child's approval handoff on the parent and in detail", (run) => {
    const { registry, threads, snapshotAtom } = makeHarness();
    const root = v2ThreadShell;
    const child: OrchestrationV2ThreadShell = {
      ...root,
      ...run,
      id: ThreadId.make("approval-child"),
      creationSource: "mcp",
      lineage: {
        ...root.lineage,
        parentThreadId: root.id,
        relationshipToParent: "subagent",
      },
      pendingRuntimeRequest: {
        id: RuntimeRequestId.make("approval-handoff"),
        kind: "user_input",
        createdAt: v2Now,
        blocking: true,
        userOnly: true,
        handoff: { kind: "approval", title: "Approve handoff" },
      },
    };
    const ref = { environmentId, threadId: root.id };
    const parent = threads.threadShellAtom(ref);
    const inputs = threads.childThreadInputsAtom(ref);
    const disposeParent = registry.mount(parent);
    const disposeInputs = registry.mount(inputs);
    registry.set(snapshotAtom(environmentId), { ...v2ShellSnapshot, threads: [root, child] });

    const asking = registry.get(inputs);
    expect({
      parentRequest: registry.get(parent)?.pendingSubagentRequest,
      detailChildIds: asking.map((thread) => thread.id),
    }).toEqual({ parentRequest: "approval", detailChildIds: [child.id] });
    expect(childThreadInputsTitle(asking)).toBe("Subagent needs approval");
    expect(childThreadRequestsTitle(asking)).toBe("Subagent needs approval");

    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      threads: [root, { ...child, pendingRuntimeRequest: null }],
    });
    expect(registry.get(parent)?.pendingSubagentRequest).toBeNull();
    expect(registry.get(inputs)).toEqual([]);
    disposeInputs();
    disposeParent();
    registry.dispose();
  });

  it("brings a parent back from Working while a nested subagent waits for approval", () => {
    const { registry, threads, snapshotAtom } = makeHarness();
    const child = {
      ...v2ThreadShell,
      id: ThreadId.make("review"),
      creationSource: "mcp" as const,
      status: "running" as const,
      activityRunStatus: "running" as const,
      lineage: {
        ...v2ThreadShell.lineage,
        parentThreadId: v2ThreadShell.id,
        relationshipToParent: "subagent" as const,
      },
    };
    const grandchild = {
      ...child,
      id: ThreadId.make("review-helper"),
      lineage: { ...child.lineage, parentThreadId: child.id },
    };
    const root = {
      ...v2ThreadShell,
      latestRunId: RunId.make("root-run"),
      status: "completed" as const,
      pendingBackgroundTasks: [
        { taskId: "review", kind: "subagent" as const, childThreadId: child.id },
      ],
    };
    const approval = {
      id: RuntimeRequestId.make("cat-file"),
      kind: "command" as const,
      createdAt: v2Now,
    };
    const parent = threads.threadShellAtom({ environmentId, threadId: root.id });
    const inputs = threads.childThreadInputsAtom({ environmentId, threadId: root.id });
    const disposeParent = registry.mount(parent);
    const disposeInputs = registry.mount(inputs);
    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      threads: [root, child, grandchild],
    });
    expect(isThreadWorking(registry.get(parent)!)).toBe(true);

    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      threads: [root, child, { ...grandchild, pendingRuntimeRequest: approval }],
    });
    expect(registry.get(parent)?.pendingSubagentRequest).toBe("approval");
    expect(isThreadWorking(registry.get(parent)!)).toBe(false);
    const asking = registry.get(inputs);
    expect(asking.map((thread) => thread.id)).toEqual([grandchild.id]);
    expect(childThreadInputsTitle(asking)).toBe("Subagent needs approval");

    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      threads: [root, child, grandchild],
    });
    expect(registry.get(parent)?.pendingSubagentRequest).toBeNull();
    expect(isThreadWorking(registry.get(parent)!)).toBe(true);
    disposeInputs();
    disposeParent();
    registry.dispose();
  });

  it.each([
    { reason: "switched-off", state: { enabled: false } },
    {
      reason: "unsupported",
      state: { enabled: true, unsupportedReason: "Use a compatible client." },
    },
  ])("leaves $reason environments out of navigation until restored", ({ state }) => {
    const { registry, threads, catalogValueAtom } = makeHarness([
      environmentId,
      remoteEnvironmentId,
    ]);
    const dispose = registry.mount(threads.navigationThreadShellsAtom);
    const environmentsOf = () =>
      new Set(registry.get(threads.navigationThreadShellsAtom).map((t) => t.environmentId));
    expect(environmentsOf()).toEqual(new Set([environmentId, remoteEnvironmentId]));

    const setRemotePaused = (paused: boolean) => {
      const catalog = registry.get(catalogValueAtom);
      const entries = new Map(catalog.entries);
      entries.set(remoteEnvironmentId, {
        ...entries.get(remoteEnvironmentId)!,
        ...(paused ? state : { enabled: true, unsupportedReason: undefined }),
      });
      registry.set(catalogValueAtom, { ...catalog, entries });
    };
    setRemotePaused(true);
    expect(environmentsOf()).toEqual(new Set([environmentId]));
    setRemotePaused(false);
    expect(environmentsOf()).toEqual(new Set([environmentId, remoteEnvironmentId]));
    dispose();
    registry.dispose();
  });

  it("preserves project memberships on updates and keeps the same thread separate per environment", () => {
    const harness = makeHarness([environmentId, remoteEnvironmentId]);
    const otherThread = {
      ...v2ThreadShell,
      id: ThreadId.make("other-thread"),
      projectId: otherProjectId,
    };
    const snapshot = { ...v2ShellSnapshot, threads: [v2ThreadShell, otherThread] };
    harness.registry.set(harness.snapshotAtom(environmentId), snapshot);
    const membershipAtom = harness.threads.environmentThreadRefsByProjectAtom(environmentId);
    const listAtom = harness.threads.threadShellsForProjectRefsAtom([
      { environmentId: remoteEnvironmentId, projectId: v2ThreadShell.projectId },
      { environmentId, projectId: v2ThreadShell.projectId },
    ]);
    const disposeList = harness.registry.mount(listAtom);
    try {
      const membership = harness.registry.get(membershipAtom);
      const before = harness.registry.get(listAtom);
      expect(before).toHaveLength(2);
      expect(before[0]).not.toBe(before[1]);
      expect(before.map((thread) => thread.environmentId)).toEqual([
        remoteEnvironmentId,
        environmentId,
      ]);

      harness.registry.set(harness.snapshotAtom(environmentId), {
        ...snapshot,
        threads: [v2ThreadShell, { ...otherThread, title: "Changed elsewhere" }],
      });
      expect(harness.registry.get(membershipAtom)).toBe(membership);
      expect(harness.registry.get(listAtom)).toBe(before);

      harness.registry.set(harness.snapshotAtom(environmentId), {
        ...snapshot,
        threads: [{ ...v2ThreadShell, projectId: otherProjectId }, otherThread],
      });
      expect(harness.registry.get(listAtom)).toEqual([before[0]]);
      harness.registry.set(harness.snapshotAtom(remoteEnvironmentId), {
        ...v2ShellSnapshot,
        threads: [],
      });
      expect(harness.registry.get(listAtom)).toEqual([]);
    } finally {
      disposeList();
      harness.registry.dispose();
    }
  });

  it("keeps the quiet shell through streaming ticks and follows every change once the run stops", () => {
    const harness = makeHarness();
    const runId = RunId.make("streaming-run");
    const running: OrchestrationV2ThreadShell = {
      ...v2ThreadShell,
      latestRunId: runId,
      activeRunId: runId,
      status: "running",
      itemCount: 1,
      visibleItemCount: 1,
    };
    const setThread = (thread: OrchestrationV2ThreadShell, sequence: number) =>
      harness.registry.set(harness.snapshotAtom(environmentId), {
        ...v2ShellSnapshot,
        snapshotSequence: sequence,
        threads: [thread],
      });
    const at = (seconds: number) => DateTime.add(v2Now, { seconds });
    setThread(running, 1);
    const ref = { environmentId, threadId: v2ThreadShell.id };
    const quietAtom = harness.threads.quietThreadShellAtom(ref);
    const dispose = harness.registry.mount(quietAtom);
    try {
      const first = harness.registry.get(quietAtom);
      setThread({ ...running, updatedAt: at(1), itemCount: 4, visibleItemCount: 3 }, 2);
      expect(harness.registry.get(quietAtom)).toBe(first);
      expect(harness.registry.get(harness.threads.threadShellAtom(ref))?.itemCount).toBe(4);

      setThread({ ...running, updatedAt: at(2), itemCount: 5, title: "Renamed" }, 3);
      const renamed = harness.registry.get(quietAtom);
      expect(renamed?.title).toBe("Renamed");

      const stopped: OrchestrationV2ThreadShell = {
        ...running,
        activeRunId: null,
        status: "completed",
      };
      setThread({ ...stopped, title: "Renamed", updatedAt: at(3) }, 4);
      const completed = harness.registry.get(quietAtom);
      expect(completed).not.toBe(renamed);
      setThread({ ...stopped, title: "Renamed", updatedAt: at(4) }, 5);
      expect(harness.registry.get(quietAtom)?.updatedAt).toBe(DateTime.formatIso(at(4)));
      expect(harness.registry.get(quietAtom)).not.toBe(completed);
    } finally {
      dispose();
      harness.registry.dispose();
    }
  });

  it("keeps the quiet shell list through streaming ticks", () => {
    const harness = makeHarness();
    const runId = RunId.make("streaming-list-run");
    const running: OrchestrationV2ThreadShell = {
      ...v2ThreadShell,
      latestRunId: runId,
      activeRunId: runId,
      status: "running",
      itemCount: 1,
      visibleItemCount: 1,
    };
    const setThread = (thread: OrchestrationV2ThreadShell, sequence: number) =>
      harness.registry.set(harness.snapshotAtom(environmentId), {
        ...v2ShellSnapshot,
        snapshotSequence: sequence,
        threads: [thread],
      });
    setThread(running, 1);
    const listAtom = harness.threads.quietThreadShellsAtom;
    const dispose = harness.registry.mount(listAtom);
    try {
      const first = harness.registry.get(listAtom);
      expect(first).toHaveLength(1);
      setThread({ ...running, updatedAt: DateTime.add(v2Now, { seconds: 1 }), itemCount: 4 }, 2);
      expect(harness.registry.get(listAtom)).toBe(first);

      setThread({ ...running, title: "Renamed" }, 3);
      expect(harness.registry.get(listAtom)).not.toBe(first);
      expect(harness.registry.get(listAtom)[0]?.title).toBe("Renamed");
    } finally {
      dispose();
      harness.registry.dispose();
    }
  });

  it("holds quiet shells steady when active streaming cards bump lastVisitedAt and latestAnswerExcerpt", () => {
    const harness = makeHarness();
    const runId = RunId.make("streaming-goat2-card-run");
    const running: OrchestrationV2ThreadShell = {
      ...v2ThreadShell,
      latestRunId: runId,
      activeRunId: runId,
      status: "running",
      itemCount: 1,
      visibleItemCount: 1,
      lastVisitedAt: v2Now,
      latestAnswerExcerpt: "Starting",
    };
    const setThread = (thread: OrchestrationV2ThreadShell, sequence: number) =>
      harness.registry.set(harness.snapshotAtom(environmentId), {
        ...v2ShellSnapshot,
        snapshotSequence: sequence,
        threads: [thread],
      });
    const at = (seconds: number) => DateTime.add(v2Now, { seconds });
    const ref = { environmentId, threadId: v2ThreadShell.id };
    setThread(running, 1);
    const quietAtom = harness.threads.quietThreadShellAtom(ref);
    const listAtom = harness.threads.quietThreadShellsAtom;
    const disposeQuiet = harness.registry.mount(quietAtom);
    const disposeList = harness.registry.mount(listAtom);
    let listNotifications = 0;
    const unsubList = harness.registry.subscribe(listAtom, () => {
      listNotifications += 1;
    });
    try {
      const firstShell = harness.registry.get(quietAtom);
      const firstList = harness.registry.get(listAtom);

      // GOAT 2 shellProjection derives lastVisitedAt from card.updatedAt and updates latestAnswerExcerpt on assistant steps.
      setThread(
        {
          ...running,
          updatedAt: at(1),
          lastVisitedAt: at(1),
          latestAnswerExcerpt: "Tool finished",
          itemCount: 5,
        },
        2,
      );
      expect(harness.registry.get(quietAtom)).toBe(firstShell);
      expect(harness.registry.get(listAtom)).toBe(firstList);
      expect(listNotifications).toBe(0);

      // A follow-up / steer message updates latestUserMessageAt and MUST still propagate.
      setThread(
        {
          ...running,
          updatedAt: at(2),
          lastVisitedAt: at(2),
          latestUserMessageAt: at(2),
          itemCount: 6,
        },
        3,
      );
      expect(harness.registry.get(quietAtom)).not.toBe(firstShell);
      expect(harness.registry.get(listAtom)).not.toBe(firstList);
      expect(listNotifications).toBe(1);

      // Unread and wake transitions during an active run MUST still propagate.
      setThread(
        {
          ...running,
          updatedAt: at(3),
          lastVisitedAt: at(3),
          latestUserMessageAt: at(2),
          markedUnreadCompletionAt: at(3),
          itemCount: 7,
        },
        4,
      );
      expect(listNotifications).toBe(2);

      setThread(
        {
          ...running,
          updatedAt: at(4),
          lastVisitedAt: at(4),
          latestUserMessageAt: at(2),
          markedUnreadCompletionAt: at(3),
          wokeAt: at(4),
          itemCount: 8,
        },
        5,
      );
      expect(listNotifications).toBe(3);

      // A GOAT 2 card that is unread carries its updatedAt as the unread mark, so the mark ticks with the run:
      // its time alone changes nothing a row shows.
      const beforeUnreadTick = harness.registry.get(quietAtom);
      setThread(
        {
          ...running,
          updatedAt: at(5),
          lastVisitedAt: at(5),
          latestUserMessageAt: at(2),
          markedUnreadCompletionAt: at(5),
          wokeAt: at(4),
          itemCount: 9,
        },
        6,
      );
      expect(harness.registry.get(quietAtom)).toBe(beforeUnreadTick);
      expect(listNotifications).toBe(3);
      // Marked read during the run: the mark is gone, and that reaches the row.
      setThread(
        {
          ...running,
          updatedAt: at(6),
          lastVisitedAt: at(6),
          latestUserMessageAt: at(2),
          markedUnreadCompletionAt: null,
          wokeAt: at(4),
          itemCount: 10,
        },
        7,
      );
      expect(harness.registry.get(quietAtom)).not.toBe(beforeUnreadTick);
      expect(harness.registry.get(quietAtom)?.source.markedUnreadCompletionAt).toBeNull();
      expect(listNotifications).toBe(4);

      // Once the run stops, latestAnswerExcerpt and lastVisitedAt reflect the final state.
      setThread(
        {
          ...running,
          activeRunId: null,
          status: "completed",
          updatedAt: at(7),
          lastVisitedAt: at(7),
          latestAnswerExcerpt: "Final answer",
        },
        8,
      );
      expect(harness.registry.get(quietAtom)?.source.latestAnswerExcerpt).toBe("Final answer");
    } finally {
      unsubList();
      disposeQuiet();
      disposeList();
      harness.registry.dispose();
    }
  });
});

describe("child thread requests", () => {
  it("indexes subagent children once per snapshot, however many rows are mounted", () => {
    const { registry, threads, snapshotAtom } = makeHarness();
    let parentIdReads = 0;
    const rows = 10;
    const parents = Array.from({ length: rows }, (_, index) => ({
      ...v2ThreadShell,
      id: ThreadId.make(`parent-${index}`),
    }));
    const children = parents.map((parent, index) => ({
      ...v2ThreadShell,
      id: ThreadId.make(`child-${index}`),
      creationSource: "mcp" as const,
      activityRunStatus: "running" as const,
      lineage: {
        rootThreadId: parent.id,
        relationshipToParent: "subagent" as const,
        get parentThreadId() {
          parentIdReads++;
          return parent.id;
        },
      },
      // Only the first child asks; the others are plain running subagents.
      pendingRuntimeRequest:
        index === 0
          ? {
              id: RuntimeRequestId.make("question"),
              kind: "user_input" as const,
              createdAt: DateTime.makeUnsafe("2026-10-12T01:00:00Z"),
              userOnly: true,
            }
          : null,
    }));
    const inputs = parents.map((parent) =>
      threads.childThreadInputsAtom({ environmentId, threadId: parent.id }),
    );
    const disposers = inputs.map((atom) => registry.mount(atom));
    const snapshot = { ...v2ShellSnapshot, threads: [...parents, ...children] };
    registry.set(snapshotAtom(environmentId), snapshot);
    expect(inputs.map((atom) => registry.get(atom).map((thread) => thread.id))).toEqual([
      [ThreadId.make("child-0")],
      ...Array.from({ length: rows - 1 }, () => []),
    ]);
    // One walk over the children builds the index for all ten rows (each row walking them all read it 100 times).
    expect(parentIdReads).toBeLessThanOrEqual(3 * rows);

    parentIdReads = 0;
    registry.set(snapshotAtom(environmentId), {
      ...snapshot,
      threads: [
        ...parents.map((parent, index) => (index === 0 ? { ...parent, title: "Renamed" } : parent)),
        ...children,
      ],
    });
    expect(inputs.map((atom) => registry.get(atom).length)).toEqual([
      1,
      ...Array.from({ length: rows - 1 }, () => 0),
    ]);
    expect(parentIdReads).toBeLessThanOrEqual(3 * rows);
    for (const dispose of disposers) dispose();
    registry.dispose();
  });

  it("lists a delegated child's questions and approvals on its parent", () => {
    const { registry, threads, snapshotAtom } = makeHarness();
    const root = v2ThreadShell;
    const request = (kind: "user_input" | "command" | "auth_refresh") => ({
      id: RuntimeRequestId.make(kind),
      kind,
      createdAt: DateTime.makeUnsafe("2026-10-12T01:00:00Z"),
    });
    const child = (id: string, overrides: Partial<typeof root> = {}) => ({
      ...root,
      id: ThreadId.make(id),
      creationSource: "mcp" as const,
      lineage: {
        ...root.lineage,
        parentThreadId: root.id,
        relationshipToParent: "subagent" as const,
      },
      // A request counts only while the child's run is live.
      activityRunStatus: "running" as const,
      ...overrides,
    });
    const question = child("question", { pendingRuntimeRequest: request("user_input") });
    const approval = child("approval", { pendingRuntimeRequest: request("command") });
    const snapshot = {
      ...v2ShellSnapshot,
      threads: [
        root,
        question,
        approval,
        child("auth", { pendingRuntimeRequest: request("auth_refresh") }),
        child("native", { creationSource: "provider", pendingRuntimeRequest: request("command") }),
        child("idle"),
      ],
    };
    registry.set(snapshotAtom(environmentId), snapshot);
    const atom = threads.childThreadInputsAtom({ environmentId, threadId: root.id });
    const dispose = registry.mount(atom);
    const listed = registry.get(atom);
    expect(listed.map((thread) => thread.id)).toEqual([question.id, approval.id]);
    expect(childThreadRequestsTitle(listed)).toBe("2 subagents need a response");
    expect(childThreadRequestsTitle(listed.slice(0, 1))).toBe("Subagent needs input");
    expect(childThreadRequestsTitle(listed.slice(1))).toBe("Subagent needs approval");
    registry.set(snapshotAtom(environmentId), {
      ...snapshot,
      threads: [root, question, { ...approval, pendingRuntimeRequest: request("user_input") }],
    });
    expect(childThreadRequestsTitle(registry.get(atom))).toBe("2 subagents need input");
    dispose();
    registry.dispose();
  });
});

it("switches each environment between Home links and legacy listed work", () => {
  const harness = makeHarness([environmentId, remoteEnvironmentId]);
  const main = ThreadId.make("current");
  const legacy = ThreadId.make("legacy");
  const current = Atom.make({
    rosterKnown: true,
    byBot: [{ botId: "main" as never, eligible: true, list: "ready" as const }],
    links: [{ taskId: "task" as never, environmentId, threadId: main, kind: "coding" as const }],
  });
  const old = Atom.make({
    rosterKnown: true,
    byBot: [{ botId: "main" as never, eligible: false, list: "ready" as const }],
    links: [],
  });
  harness.registry.set(harness.snapshotAtom(environmentId), {
    ...v2ShellSnapshot,
    threads: [{ ...v2ThreadShell, id: main }],
  });
  harness.registry.set(harness.snapshotAtom(remoteEnvironmentId), {
    ...v2ShellSnapshot,
    threads: [{ ...v2ThreadShell, id: legacy }],
  });
  const shells = createEnvironmentThreadShellAtoms({
    catalogValueAtom: harness.catalogValueAtom,
    snapshotAtom: harness.snapshotAtom,
    goatBotHomeWork: (id) => (id === environmentId ? current : old),
    goatBotListedWork: ({ environmentIdsAtom }) =>
      Atom.make((get) =>
        get(environmentIdsAtom).map((id) => ({
          environmentId: id,
          threadId: id === environmentId ? main : legacy,
        })),
      ),
  });
  harness.registry.mount(shells.goatBotObservationThreadKeysAtom);
  const hidden = () => harness.registry.get(shells.goatBotObservationThreadKeysAtom);
  expect(hidden().has(`${environmentId}:${main}`)).toBe(true);
  expect(hidden().has(`${remoteEnvironmentId}:${legacy}`)).toBe(true);
  harness.registry.set(current, {
    rosterKnown: true,
    byBot: [{ botId: "main" as never, eligible: true, list: "ready" }],
    links: [],
  });
  expect(hidden().has(`${environmentId}:${main}`)).toBe(false);
  expect(hidden().has(`${remoteEnvironmentId}:${legacy}`)).toBe(true);
  harness.registry.dispose();
});

it("lists a deleted member's work again and falls back to listed work while a bot is not eligible", () => {
  const harness = makeHarness([environmentId]);
  const mainThread = ThreadId.make("main-work");
  const memberThread = ThreadId.make("member-work");
  const link = (threadId: ThreadId) => ({
    taskId: "task" as never,
    environmentId,
    threadId,
    kind: "coding" as const,
  });
  const work = Atom.make({
    rosterKnown: true,
    byBot: [
      { botId: "main" as never, eligible: true, list: "ready" as const },
      { botId: "member" as never, eligible: true, list: "ready" as const },
    ],
    links: [link(mainThread), link(memberThread)],
  });
  harness.registry.set(harness.snapshotAtom(environmentId), {
    ...v2ShellSnapshot,
    threads: [
      { ...v2ThreadShell, id: mainThread },
      { ...v2ThreadShell, id: memberThread },
    ],
  });
  const shells = createEnvironmentThreadShellAtoms({
    catalogValueAtom: harness.catalogValueAtom,
    snapshotAtom: harness.snapshotAtom,
    goatBotHomeWork: () => work,
    goatBotListedWork: ({ environmentIdsAtom }) =>
      Atom.make((get) =>
        get(environmentIdsAtom).map((id) => ({ environmentId: id, threadId: mainThread })),
      ),
  });
  harness.registry.mount(shells.goatBotObservationThreadKeysAtom);
  const hidden = () => harness.registry.get(shells.goatBotObservationThreadKeysAtom);
  expect(hidden().has(`${environmentId}:${memberThread}`)).toBe(true);
  // The member is deleted: the roster no longer names it, so its link goes with it.
  harness.registry.set(work, {
    rosterKnown: true,
    byBot: [{ botId: "main" as never, eligible: true, list: "ready" }],
    links: [link(mainThread)],
  });
  expect(hidden().has(`${environmentId}:${memberThread}`)).toBe(false);
  expect(hidden().has(`${environmentId}:${mainThread}`)).toBe(true);
  // One bot not eligible: Home's links stop governing and the legacy listed work decides.
  harness.registry.set(work, {
    rosterKnown: true,
    byBot: [
      { botId: "main" as never, eligible: true, list: "ready" },
      { botId: "member" as never, eligible: false, list: "ready" },
    ],
    links: [link(memberThread)],
  });
  expect(hidden().has(`${environmentId}:${memberThread}`)).toBe(false);
  expect(hidden().has(`${environmentId}:${mainThread}`)).toBe(true);
  harness.registry.dispose();
});

it("governs Threads only for the computer whose bot Home this client opens", () => {
  const computerA = environmentId;
  const computerB = remoteEnvironmentId;
  const harness = makeHarness([computerA, computerB]);
  const thread = (id: string) => ThreadId.make(id);
  for (const computer of [computerA, computerB]) {
    harness.registry.set(harness.snapshotAtom(computer), {
      ...v2ShellSnapshot,
      threads: ["coding", "worker"].map((id) => ({ ...v2ThreadShell, id: thread(id) })),
    });
  }
  // Each computer's own bot is governed and has a current task with a coding thread; its worker
  // is what the legacy rule hides.
  const reads = { [computerA]: 0, [computerB]: 0 } as Record<string, number>;
  const homeWork = Atom.family((computer: EnvironmentId) =>
    Atom.make(() => {
      reads[computer] = (reads[computer] ?? 0) + 1;
      return {
        rosterKnown: true,
        byBot: [{ botId: "main" as never, eligible: true, list: "ready" as const }],
        links: [
          {
            taskId: "task" as never,
            environmentId: computer,
            threadId: thread("coding"),
            kind: "coding" as const,
          },
        ],
      };
    }),
  );
  const selected = Atom.make<EnvironmentId | null>(computerA);
  const shells = createEnvironmentThreadShellAtoms({
    catalogValueAtom: harness.catalogValueAtom,
    snapshotAtom: harness.snapshotAtom,
    goatBotHomeWork: homeWork,
    goatBotHomeEnvironmentId: selected,
    goatBotListedWork: ({ environmentIdsAtom }) =>
      Atom.make((get) =>
        get(environmentIdsAtom).map((id) => ({ environmentId: id, threadId: thread("worker") })),
      ),
  });
  harness.registry.mount(shells.goatBotObservationThreadKeysAtom);
  // The complete hidden set, so an extra key or a worker kept hidden under Home's rule fails too.
  const hidden = () =>
    [...harness.registry.get(shells.goatBotObservationThreadKeysAtom)].toSorted();
  const key = (computer: EnvironmentId, id: string) => `${computer}:${id}`;
  // (a) A is the bot Home on screen: B keeps dev's legacy rule and reads no list of its own.
  expect(hidden()).toEqual([key(computerA, "coding"), key(computerB, "worker")].toSorted());
  expect(reads[computerB]).toBe(0);
  // (b) The bot Home moves to B: A returns to the legacy rule and B's links hide.
  harness.registry.set(selected, computerB);
  expect(hidden()).toEqual([key(computerA, "worker"), key(computerB, "coding")].toSorted());
  // (c) No bot Home: both computers keep dev's legacy set.
  harness.registry.set(selected, null);
  expect(hidden()).toEqual([key(computerA, "worker"), key(computerB, "worker")].toSorted());
  harness.registry.dispose();
});

it("keeps navigationThreadShellsAtom quiet across active streaming ticks and emits on status, title, new thread, or completion", () => {
  const { registry, threads, snapshotAtom } = makeHarness();
  const activeThread: OrchestrationV2ThreadShell = {
    ...v2ThreadShell,
    status: "running",
    activeRunId: RunId.make("run-active"),
    latestRunId: RunId.make("run-active"),
    itemCount: 3,
    visibleItemCount: 2,
    updatedAt: v2Now,
    latestVisibleMessage: {
      id: "msg-1" as never,
      role: "assistant",
      text: "Streaming chunk 1",
      updatedAt: v2Now,
    },
  };
  registry.set(snapshotAtom(environmentId), {
    ...v2ShellSnapshot,
    threads: [activeThread],
  });

  let notifications = 0;
  const dispose = registry.subscribe(
    threads.navigationThreadShellsAtom,
    () => {
      notifications += 1;
    },
    { immediate: true },
  );

  try {
    const initial = registry.get(threads.navigationThreadShellsAtom);
    const initialNotifications = notifications;
    expect(initial).toHaveLength(1);

    // Streaming tick: updatedAt, itemCount, visibleItemCount, latestVisibleMessage all change while running.
    const tickAt = DateTime.makeUnsafe("2026-11-01T12:00:05.000Z");
    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      snapshotSequence: 2,
      threads: [
        {
          ...activeThread,
          updatedAt: tickAt,
          itemCount: 8,
          visibleItemCount: 5,
          latestVisibleMessage: {
            id: "msg-2" as never,
            role: "assistant",
            text: "Streaming chunk 2",
            updatedAt: tickAt,
          },
        },
      ],
    });
    expect(registry.get(threads.navigationThreadShellsAtom)).toBe(initial);
    expect(notifications).toBe(initialNotifications);

    // Title change DOES emit immediately.
    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      snapshotSequence: 3,
      threads: [{ ...activeThread, title: "Renamed while running" }],
    });
    expect(notifications).toBe(initialNotifications + 1);
    expect(registry.get(threads.navigationThreadShellsAtom)[0]?.title).toBe("Renamed while running");

    // New thread DOES emit immediately.
    const secondThread: OrchestrationV2ThreadShell = {
      ...v2ThreadShell,
      id: ThreadId.make("thread-second"),
      title: "Second thread",
    };
    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      snapshotSequence: 4,
      threads: [{ ...activeThread, title: "Renamed while running" }, secondThread],
    });
    expect(notifications).toBe(initialNotifications + 2);
    expect(registry.get(threads.navigationThreadShellsAtom)).toHaveLength(2);

    // Run completion (status -> idle, activeRunId -> null) DOES emit immediately.
    const completedAt = DateTime.makeUnsafe("2026-11-01T12:01:00.000Z");
    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      snapshotSequence: 5,
      threads: [
        {
          ...activeThread,
          title: "Renamed while running",
          status: "idle",
          activeRunId: null,
          updatedAt: completedAt,
        },
        secondThread,
      ],
    });
    expect(notifications).toBe(initialNotifications + 3);
    expect(registry.get(threads.navigationThreadShellsAtom)[0]?.runtime?.status).toBe("idle");
    expect(registry.get(threads.navigationThreadShellsAtom)[0]?.runtime?.activeRunId).toBeNull();
  } finally {
    dispose();
    registry.dispose();
  }
});

it("updates quietThreadShellsAtom and navigationThreadShellsAtom when a row is deleted and the remaining row is archived", () => {
  const { registry, threads, snapshotAtom } = makeHarness();
  const alpha: OrchestrationV2ThreadShell = {
    ...v2ThreadShell,
    id: ThreadId.make("thread-alpha"),
    title: "Alpha",
    archivedAt: null,
  };
  const beta: OrchestrationV2ThreadShell = {
    ...v2ThreadShell,
    id: ThreadId.make("thread-beta"),
    title: "Beta",
    archivedAt: null,
  };
  registry.set(snapshotAtom(environmentId), {
    ...v2ShellSnapshot,
    snapshotSequence: 1,
    threads: [alpha, beta],
  });
  const dispose = registry.subscribe(threads.navigationThreadShellsAtom, () => {});
  try {
    expect(registry.get(threads.navigationThreadShellsAtom).map((t) => t.title)).toEqual([
      "Alpha",
      "Beta",
    ]);

    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      snapshotSequence: 2,
      threads: [alpha],
    });
    expect(registry.get(threads.navigationThreadShellsAtom).map((t) => t.title)).toEqual(["Alpha"]);

    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      snapshotSequence: 3,
      threads: [{ ...alpha, archivedAt: v2Now }],
    });
    expect(registry.get(threads.navigationThreadShellsAtom)).toEqual([]);

    // Repeated IDs still resolve to their last row without reading a separate index atom.
    registry.set(snapshotAtom(environmentId), {
      ...v2ShellSnapshot,
      snapshotSequence: 4,
      threads: [
        { ...alpha, title: "Stale duplicate", archivedAt: null },
        { ...alpha, title: "Latest duplicate", archivedAt: null },
      ],
    });
    expect(registry.get(threads.navigationThreadShellsAtom).map((t) => t.title)).toEqual([
      "Latest duplicate",
      "Latest duplicate",
    ]);
  } finally {
    dispose();
    registry.dispose();
  }
});
