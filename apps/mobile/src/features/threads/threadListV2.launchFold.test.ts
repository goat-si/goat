import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { EnvironmentId, ProviderInstanceId, RunId, ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { makeThreadShellFixture } from "../../test-fixtures";
import { relativeTime } from "../../lib/time";
import { threadArrangementSections } from "./threadArrangementSections";
import {
  buildThreadListV2Items,
  buildThreadListV2ListItems,
  resolveThreadListV2Status,
} from "./threadListV2";
import {
  liftedThreadListV2Status,
  projectLaunchSubagentRows,
  threadListV2ReorderExcludedKeys,
  type ThreadListV2LaunchGroupState,
} from "./threadListV2LaunchFold";

const environmentId = EnvironmentId.make("environment-1");
const NOW = "2026-06-02T00:00:00.000Z";
const key = (id: string) => `${environmentId}:${id}`;
const environments = new Set([environmentId]);

function shell(
  id: string,
  options: {
    readonly launchedBy?: string;
    readonly createdAt?: string;
    readonly running?: boolean;
    readonly approval?: boolean;
    readonly settled?: boolean;
    readonly snoozedUntil?: string;
    readonly pinned?: boolean;
    readonly unread?: boolean;
    readonly subagentOf?: string;
  } = {},
): EnvironmentThreadShell {
  const base = makeThreadShellFixture({ environmentId, id: ThreadId.make(id), title: id });
  return {
    ...base,
    createdAt: options.createdAt ?? "2026-06-01T00:00:00.000Z",
    hasPendingApprovals: options.approval ?? false,
    settledOverride: options.settled ? "settled" : null,
    snoozedUntil: options.snoozedUntil ?? null,
    snoozedAt: options.snoozedUntil ? "2026-06-01T00:00:00.000Z" : null,
    pinnedAt: options.pinned ? "2026-06-01T00:00:00.000Z" : null,
    lineage: {
      rootThreadId: ThreadId.make(options.subagentOf ?? id),
      parentThreadId: options.subagentOf ? ThreadId.make(options.subagentOf) : null,
      relationshipToParent: options.subagentOf ? "subagent" : null,
    },
    runtime: options.running
      ? {
          status: "running",
          activeRunId: RunId.make(`run-${id}`),
          providerInstanceId: ProviderInstanceId.make("codex"),
          providerName: "Codex",
          lastError: null,
          updatedAt: NOW,
        }
      : base.runtime,
    ...(options.unread
      ? {
          lastVisitedAt: "2026-06-01T09:00:00.000Z",
          latestRun: {
            runId: RunId.make(`run-${id}`),
            status: "completed",
            requestedAt: "2026-06-01T09:30:00.000Z",
            startedAt: "2026-06-01T09:30:00.000Z",
            completedAt: "2026-06-01T10:00:00.000Z",
            assistantMessageId: null,
          },
        }
      : {}),
    source: {
      ...base.source,
      ...(options.launchedBy === undefined
        ? {}
        : {
            launchedBy: {
              kind: "launch",
              threadId: ThreadId.make(options.launchedBy),
              environmentId: null,
              environmentLabel: null,
              threadTitle: null,
              via: "thread_launch",
            },
          }),
    },
  };
}

const COLLAPSED: ThreadListV2LaunchGroupState = {
  expanded: {},
  routeCollapsed: new Set(),
};
const expandedFor = (...ids: string[]): ThreadListV2LaunchGroupState => ({
  ...COLLAPSED,
  expanded: Object.fromEntries(ids.map((id) => [key(id), true])),
});

function layoutOf(
  threads: readonly EnvironmentThreadShell[],
  options: Partial<Parameters<typeof buildThreadListV2Items>[0]> = {},
) {
  return buildThreadListV2Items({
    threads,
    environmentId: null,
    searchQuery: "",
    now: NOW,
    settlementEnvironmentIds: environments,
    snoozeEnvironmentIds: environments,
    launchGroups: COLLAPSED,
    ...options,
  });
}

const rows = (layout: ReturnType<typeof layoutOf>) =>
  layout.items.map((item) => `${"  ".repeat(item.depth ?? 0)}${item.thread.id}`);

describe("mobile thread list launch folds", () => {
  it("counts a coordinator's relayed remote launches while Home is filtered to the coordinator's machine", () => {
    // shellMethod's remote shells: the phone's environment, the peer in the id and source, launchedBy pointing at
    // the coordinator here (mapRemoteLaunchedBy).
    const remote = (
      nodeId: string,
      id: string,
      running: boolean,
      launcher: string | null = "coordinator",
    ): EnvironmentThreadShell => {
      const base = shell(`goat2-remote:${nodeId}:${id}`, { launchedBy: launcher ?? "none", running });
      return {
        ...base,
        projectId: `goat2-folder:remote:${nodeId}:/work` as EnvironmentThreadShell["projectId"],
        source: {
          ...base.source,
          remoteMachine: { nodeId, name: nodeId },
          launchedBy: launcher === null ? undefined : { ...base.source.launchedBy!, environmentId },
        },
      };
    };
    const threads = [
      shell("coordinator"),
      shell("local-done", { launchedBy: "coordinator" }),
      shell("local-busy", { launchedBy: "coordinator", running: true }),
      remote("cc-05", "a", true),
      remote("lidge", "b", true),
      remote("macmini", "c", true),
      remote("macmini", "d", false),
      // A thread a remote child launched in turn folds under that child.
      remote("lidge", "b-child", true, "goat2-remote:lidge:b"),
      // Launched by nothing here: it stays out of the machine-filtered list.
      remote("cc-01", "other-root", true, null),
    ];
    const groupLine = (layout: ReturnType<typeof layoutOf>) =>
      buildThreadListV2ListItems({ items: layout.items, launchMarkers: layout.launchMarkers, pendingTasks: [] }).find(
        (item) => item.type === "v2-launch-group" && item.parentKey === key("coordinator"),
      );

    const all = layoutOf(threads);
    expect(groupLine(all)).toMatchObject({ label: "6 threads · 4 running" });

    // Home filtered to the coordinator's machine: the remote children still count, and none gets its own row.
    const filtered = layoutOf(threads, { environmentId });
    expect(rows(filtered)).toEqual(["coordinator"]);
    expect(groupLine(filtered)).toMatchObject({ label: "6 threads · 4 running" });
    const expanded = layoutOf(threads, { environmentId, launchGroups: expandedFor("coordinator", "goat2-remote:lidge:b") });
    expect(rows(expanded)).toEqual(expect.arrayContaining(["  goat2-remote:cc-05:a", "  goat2-remote:lidge:b", "    goat2-remote:lidge:b-child"]));
    expect(rows(expanded)).not.toContain("goat2-remote:cc-01:other-root");
  });

  it("keeps settled children of card rows as cards with the normal card time label", () => {
    const child = {
      ...shell("done", { launchedBy: "launcher", settled: true }),
      latestUserMessageAt: "2026-06-01T08:00:00.000Z",
    };
    const layout = layoutOf([shell("launcher"), child], {
      launchGroups: expandedFor("launcher"),
    });
    expect(layout.items.find((item) => item.thread.id === "done")).toMatchObject({
      variant: "card",
      wokeAt: null,
    });
    const list = buildThreadListV2ListItems({ items: layout.items, pendingTasks: [] });
    const row = list.find((item) => item.key === `v2-thread:${key("done")}`);
    expect(row?.type === "v2-thread" && row.timeLabel).toBe(
      relativeTime(child.latestUserMessageAt),
    );
  });

  it("keeps settled children of settled shelf rows and snoozed children slim", () => {
    const settled = layoutOf(
      [shell("parent", { settled: true }), shell("child", { launchedBy: "parent", settled: true })],
      { launchGroups: expandedFor("parent"), settledShelfExpanded: true },
    );
    expect(settled.items.map((item) => item.variant)).toEqual(["slim", "slim"]);
    const snoozed = layoutOf(
      [
        shell("parent"),
        shell("child", { launchedBy: "parent", snoozedUntil: "2026-06-03T00:00:00.000Z" }),
      ],
      { launchGroups: expandedFor("parent") },
    );
    expect(snoozed.items.map((item) => item.variant)).toEqual(["card", "slim"]);
  });

  it("uses the direct parent's variant at each level of a launch tree", () => {
    const underSnoozed = layoutOf(
      [
        shell("root"),
        shell("middle", { launchedBy: "root", snoozedUntil: "2026-06-03T00:00:00.000Z" }),
        shell("leaf", { launchedBy: "middle", settled: true }),
      ],
      { launchGroups: expandedFor("root", "middle") },
    );
    expect(underSnoozed.items.map((item) => item.variant)).toEqual(["card", "slim", "slim"]);
    const underActive = layoutOf(
      [
        shell("root", { snoozedUntil: "2026-06-03T00:00:00.000Z" }),
        shell("middle", { launchedBy: "root" }),
        shell("leaf", { launchedBy: "middle", settled: true }),
      ],
      { launchGroups: expandedFor("root", "middle"), snoozedShelfExpanded: true },
    );
    expect(underActive.items.map((item) => item.variant)).toEqual(["slim", "card", "card"]);
  });

  it("folds launched threads under their launcher behind one collapsed line", () => {
    const layout = layoutOf([
      shell("launcher"),
      shell("done", { launchedBy: "launcher" }),
      shell("busy", { launchedBy: "launcher", running: true }),
      shell("other"),
    ]);
    expect(rows(layout).toSorted()).toEqual(["launcher", "other"]);
    const list = buildThreadListV2ListItems({
      items: layout.items,
      launchMarkers: layout.launchMarkers,
      pendingTasks: [],
    });
    const launcherIndex = list.findIndex((item) => item.key === `v2-thread:${key("launcher")}`);
    expect(list[launcherIndex + 1]).toMatchObject({
      type: "v2-launch-group",
      parentKey: key("launcher"),
      label: "2 threads · 1 running",
      states: ["working", "finished"],
      expanded: false,
    });
  });

  it("lists children people first, then running work, newest launch first, one level deeper", () => {
    const layout = layoutOf(
      [
        shell("launcher"),
        shell("old", { launchedBy: "launcher", createdAt: "2026-06-01T01:00:00.000Z" }),
        shell("new", { launchedBy: "launcher", createdAt: "2026-06-01T02:00:00.000Z" }),
        shell("busy", { launchedBy: "launcher", running: true }),
        shell("asks", { launchedBy: "launcher", approval: true }),
      ],
      { launchGroups: expandedFor("launcher") },
    );
    expect(rows(layout)).toEqual(["launcher", "  asks", "  busy", "  new", "  old"]);
  });

  it("folds work a subagent launched under the row that owns the subagent", () => {
    const layout = layoutOf([shell("owner"), shell("lane", { launchedBy: "helper" })], {
      launchOwners: [shell("helper", { subagentOf: "owner" })],
    });
    expect(rows(layout)).toEqual(["owner"]);
    expect(layout.launchMarkers?.map((marker) => marker.entry.parentKey)).toEqual([key("owner")]);
  });

  it("lifts a settled launcher with running work to the top of the list, out of the settled shelf", () => {
    const layout = layoutOf(
      [
        shell("active"),
        shell("launcher", { settled: true }),
        shell("busy", { launchedBy: "launcher", running: true, settled: true }),
      ],
      { workingShelfEnabled: true, workingShelfExpanded: false },
    );
    expect(rows(layout)).toEqual(["launcher", "active"]);
    expect(layout.items[0]).toMatchObject({ variant: "card", lift: "working" });
    expect(layout.settledCount).toBe(0);
    expect(layout.workingCount).toBe(0);
  });

  it("shows a request waiting under a launcher as its own, and keeps it out of the working shelf", () => {
    const layout = layoutOf(
      [
        shell("launcher", { running: true }),
        shell("asks", { launchedBy: "launcher", approval: true }),
      ],
      { workingShelfEnabled: true, workingShelfExpanded: false },
    );
    expect(rows(layout)).toEqual(["launcher"]);
    expect(layout.workingCount).toBe(0);
    const item = layout.items[0];
    expect(item?.lift).toBe("approval");
    expect(liftedThreadListV2Status(resolveThreadListV2Status(item!.thread), item?.lift)).toBe(
      "approval",
    );
  });

  it("keeps a launcher's own request ahead of one waiting under it", () => {
    expect(liftedThreadListV2Status("input", "approval")).toBe("input");
    expect(liftedThreadListV2Status("approval", "input")).toBe("approval");
    expect(liftedThreadListV2Status("working", "input")).toBe("input");
    expect(liftedThreadListV2Status("ready", "working")).toBe("ready");
  });

  it("keeps a launch group with its launcher at a section boundary", () => {
    const layout = layoutOf(
      [
        shell("launcher", { running: true }),
        shell("done", { launchedBy: "launcher" }),
        shell("idle-elsewhere"),
      ],
      { workingShelfEnabled: true, workingShelfExpanded: true },
    );
    const list = buildThreadListV2ListItems({
      items: layout.items,
      launchMarkers: layout.launchMarkers,
      pendingTasks: [],
      priorityCount: layout.priorityCount,
    });
    expect(list.map((item) => item.type)).toEqual([
      "v2-priority-header",
      "v2-thread",
      "v2-launch-group",
      "v2-threads-header",
      "v2-thread",
    ]);
  });

  it("lists a settled launcher once work folded under it has loaded", () => {
    const layout = layoutOf(
      [
        shell("launcher", { settled: true }),
        shell("done", { launchedBy: "launcher", settled: true }),
      ],
      { isListedSettled: (thread) => thread.id === "done", settledShelfExpanded: true },
    );
    expect(layout.listedSettledThreads.map((thread) => String(thread.id))).toEqual(["launcher"]);
    expect(rows(layout)).toEqual(["launcher"]);
  });

  it("marks a launcher unread for unread work folded under it, settled work included", () => {
    const active = layoutOf([
      shell("launcher"),
      shell("finished", { launchedBy: "launcher", unread: true }),
    ]);
    expect(active.items[0]?.lift).toBe("unseen");
    const settled = layoutOf([
      shell("launcher", { settled: true }),
      shell("finished", { launchedBy: "launcher", unread: true, settled: true }),
    ]);
    expect(rows(settled)).toEqual(["launcher"]);
    expect(settled.items[0]).toMatchObject({ variant: "card", lift: "unseen" });
    expect(settled.settledCount).toBe(0);
  });

  it("keeps a queued settled thread on its own row instead of folding it into a settled launcher", () => {
    const layout = layoutOf(
      [
        shell("launcher", { settled: true }),
        shell("queued", { launchedBy: "launcher", settled: true }),
      ],
      { queuedThreadKeys: new Set([key("queued")]) },
    );
    expect(rows(layout).toSorted()).toEqual(["launcher", "queued"]);
    expect(layout.items.find((item) => item.thread.id === "queued")?.variant).toBe("card");
  });

  it("keeps live work out of a snoozed launcher and wakes for a folded snoozed thread", () => {
    const snoozedLauncher = layoutOf([
      shell("launcher", { snoozedUntil: "2026-06-03T00:00:00.000Z" }),
      shell("busy", { launchedBy: "launcher", running: true }),
    ]);
    expect(rows(snoozedLauncher)).toEqual(["busy"]);
    expect(snoozedLauncher.snoozedCount).toBe(1);
    expect(snoozedLauncher.launchMarkers).toEqual([]);
    const folded = layoutOf([
      shell("launcher"),
      shell("later", { launchedBy: "launcher", snoozedUntil: "2026-06-02T06:00:00.000Z" }),
    ]);
    expect(rows(folded)).toEqual(["launcher"]);
    expect(folded.nextSnoozeWakeAt).toBe("2026-06-02T06:00:00.000Z");
  });

  it("lists 25 children on expansion and reports the rest", () => {
    const threads = [shell("launcher"), ...Array.from({ length: 1344 }, (_, index) =>
      shell(`child-${index}`, { launchedBy: "launcher" }))];
    const expanded = layoutOf(threads, { launchGroups: expandedFor("launcher") });
    expect(expanded.items).toHaveLength(26);
    expect(expanded.launchMarkers?.at(-1)?.entry).toMatchObject({ kind: "launch-more", hidden: 1319 });
    const more = layoutOf(threads, { launchGroups: { ...expandedFor("launcher"), limits: new Map([[key("launcher"), 50]]) } });
    expect(more.items).toHaveLength(51);
    expect(more.launchMarkers?.at(-1)?.entry).toMatchObject({ kind: "launch-more", hidden: 1294 });
    expect(layoutOf(threads, { launchGroups: COLLAPSED }).items).toHaveLength(1);
    const deepChild = expanded.items.at(-1)!.thread.id;
    const outsideWindow = threads.find((entry) => entry.id !== "launcher" && !expanded.items.some((item) => item.thread.id === entry.id))!;
    const selected = layoutOf(threads, { selectedThreadKey: key(outsideWindow.id) });
    expect(selected.items).toHaveLength(27);
    expect(selected.items.some((item) => item.thread.id === outsideWindow.id)).toBe(true);
    expect(selected.items.some((item) => item.thread.id === deepChild)).toBe(true);
  });

  it("counts the launched threads the host holds back in the group and its more row", () => {
    const threads = [shell("launcher"), ...Array.from({ length: 10 }, (_, index) =>
      shell(`child-${index}`, { launchedBy: "launcher" }))];
    const launchUnsent = new Map([[key("launcher"), 1334]]);
    const collapsed = layoutOf(threads, { launchUnsent });
    expect(collapsed.items).toHaveLength(1);
    expect(collapsed.launchMarkers?.[0]?.entry).toMatchObject({ kind: "launch-group", label: "1344 threads", expanded: false });
    const expanded = layoutOf(threads, { launchGroups: expandedFor("launcher"), launchUnsent });
    expect(expanded.items).toHaveLength(11);
    expect(expanded.launchMarkers?.at(-1)?.entry).toMatchObject({ kind: "launch-more", hidden: 1334 });
    expect(layoutOf(threads, { launchGroups: expandedFor("launcher") }).launchMarkers?.some((marker) => marker.entry.kind === "launch-more")).toBe(false);
  });

  it("lists the loaded children and reveals the selected child", () => {
    const threads = [
      shell("launcher"),
      ...Array.from({ length: 7 }, (_, index) =>
        shell(`child-${index}`, {
          launchedBy: "launcher",
          createdAt: `2026-06-01T0${index}:00:00.000Z`,
        }),
      ),
    ];
    const limited = layoutOf(threads, { launchGroups: expandedFor("launcher") });
    expect(rows(limited)).toEqual([
      "launcher",
      "  child-6",
      "  child-5",
      "  child-4",
      "  child-3",
      "  child-2",
      "  child-1",
      "  child-0",
    ]);
    expect(limited.launchMarkers?.some((marker) => marker.entry.kind === "launch-more")).toBe(false);
    const selected = layoutOf(threads, { selectedThreadKey: key("child-0") });
    expect(rows(selected).at(-1)).toBe("  child-0");
    expect(selected.launchRevealKeys).toEqual([key("launcher")]);
    const collapsedWhileSelected = layoutOf(threads, {
      selectedThreadKey: key("child-0"),
      launchGroups: { ...COLLAPSED, routeCollapsed: new Set([key("launcher")]) },
    });
    expect(rows(collapsedWhileSelected)).toEqual(["launcher"]);
    expect(collapsedWhileSelected.launchRevealKeys).toEqual([]);
  });

  it("keeps a collapsed shelf showing the row that holds the selected folded thread", () => {
    const layout = layoutOf(
      [
        shell("launcher", { settled: true }),
        shell("done", { launchedBy: "launcher", settled: true }),
        shell("other", { settled: true }),
      ],
      { settledShelfExpanded: false, selectedThreadKey: key("done") },
    );
    expect(rows(layout)).toEqual(["launcher", "  done"]);
  });

  it("lists every match flat while searching", () => {
    const layout = layoutOf(
      [shell("launcher"), shell("launched work", { launchedBy: "launcher" })],
      { searchQuery: "launch" },
    );
    expect(rows(layout).toSorted()).toEqual(["launched work", "launcher"]);
    expect(layout.launchMarkers).toBeUndefined();
  });

  it("leaves folded and lifted rows out of reordering and the arrangement sheet", () => {
    const threads = [
      shell("plain"),
      shell("launcher", { settled: true }),
      shell("busy", { launchedBy: "launcher", running: true }),
    ];
    const placement = {
      threads,
      now: NOW,
      settlementEnvironmentIds: environments,
      snoozeEnvironmentIds: environments,
    };
    expect([...threadListV2ReorderExcludedKeys(placement)].toSorted()).toEqual([
      key("busy"),
      key("launcher"),
    ]);
    const sections = threadArrangementSections({
      ...placement,
      queuedThreadKeys: new Set(),
      pendingOrder: null,
      hiddenBotThreadKeys: new Set(),
      workingShelfEnabled: false,
      launchOwners: [],
    });
    expect(sections.active.map((thread) => String(thread.id))).toEqual(["plain"]);
    expect(sections.settled).toEqual([]);
  });

  it("keeps the subagent rows a list reads while a streaming turn rewrites their shells", () => {
    const owner = shell("owner");
    const helper = shell("helper", { subagentOf: "owner" });
    const first = projectLaunchSubagentRows([], [owner, helper]);
    expect(
      projectLaunchSubagentRows(first, [
        { ...owner, title: "new" },
        { ...helper, title: "x" },
      ]),
    ).toBe(first);
    const moved = projectLaunchSubagentRows(first, [
      owner,
      shell("helper", { subagentOf: "other" }),
    ]);
    expect(moved).not.toBe(first);
  });

  it("P2-2 & P2-6: caps synthesized dots and running+attention to summary.count, and excludes collapsed rollup-lifted launchers from manual reorder", () => {
    const plain = shell("plain");
    const launcher = shell("collapsed-lifted");
    const rollup = new Map([
      [
        key("collapsed-lifted"),
        {
          launcherKey: key("collapsed-lifted"),
          totalCards: 2,
          // Deliberately inflated rollup counts (3 running + 2 needsYou > 2 totalCards) to verify clamping!
          runningCards: 3,
          needsYouCards: 2,
          unreadCards: 0,
          liftRunningCards: 3,
          latestUpdatedAtMs: Date.parse(NOW),
        },
      ],
    ]);

    const layout = buildThreadListV2Items({
      threads: [plain, launcher],
      environmentId: null,
      searchQuery: "",
      now: NOW,
      settlementEnvironmentIds: environments,
      snoozeEnvironmentIds: environments,
      launcherRollup: rollup,
    });
    const marker = layout.launchMarkers?.find(
      (m) => m.entry.kind === "launch-group" && m.entry.parentKey === key("collapsed-lifted"),
    );
    expect(marker?.entry.kind).toBe("launch-group");
    if (marker?.entry.kind === "launch-group") {
      // Total count is 2 -> dots capped to 2, attention takes 2, running clamped to 0!
      expect(marker.entry.states).toEqual(["attention", "attention"]);
      expect(marker.entry.label).toBe("2 threads · 2 need you");
    }

    // P2-6: collapsed quiet launcher lifted via `launcherRollup` (direct or propagated subtree lift) is excluded from manual reorder!
    const excludedDirect = threadListV2ReorderExcludedKeys({
      threads: [plain, launcher],
      now: NOW,
      settlementEnvironmentIds: environments,
      snoozeEnvironmentIds: environments,
      launcherRollup: rollup,
    });
    expect(excludedDirect.has(key("collapsed-lifted"))).toBe(true);
    expect(excludedDirect.has(key("plain"))).toBe(false);

    const propagatedRollup = new Map([
      [
        key("collapsed-lifted"),
        {
          launcherKey: key("collapsed-lifted"),
          totalCards: 1,
          runningCards: 0,
          needsYouCards: 0,
          unreadCards: 0,
          liftRunningCards: 0,
          latestUpdatedAtMs: Date.parse(NOW),
          liftedAttention: true,
        },
      ],
    ]);
    const excludedSubtree = threadListV2ReorderExcludedKeys({
      threads: [plain, launcher],
      now: NOW,
      settlementEnvironmentIds: environments,
      snoozeEnvironmentIds: environments,
      launcherRollup: propagatedRollup,
    });
    expect(excludedSubtree.has(key("collapsed-lifted"))).toBe(true);
  });
});
