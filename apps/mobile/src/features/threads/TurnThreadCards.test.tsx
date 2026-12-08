import { projectTurnItem } from "../../../../../packages/v1/client-runtime/src/goat2/threadProjection";
import type { OrchestrationV2TurnItem } from "@goat/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

import { buildThreadFeed } from "../../lib/threadActivity";
import { assistantMessage, projected, userMessage } from "../../lib/threadActivity.testkit";
import {
  collectFeedTurnThreadTargets,
  createTurnThreadTargetsCache,
  lookupMobileTurnThread,
  placeFeedTurnThread,
} from "./turnThreadCards.logic";

const mocks = vi.hoisted(() => ({
  shells: new Map<string, unknown>(),
  listeners: new Set<() => void>(),
  fleetSubscribes: 0,
  kept: null as unknown,
  holds: [] as unknown[][],
  released: 0,
  pushed: [] as unknown[],
  fleetListeners: new Set<() => void>(),
  snapshots: null as unknown,
  shellReads: 0,
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ dispatch: (action: unknown) => void mocks.pushed.push(action) }),
  StackActions: { push: (name: string, params: unknown) => ({ name, params }) },
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Pressable: (props: { accessibilityLabel?: string; children?: ReactNode; onPress: () => void }) => (
    <button aria-label={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
// A store the hook subscribes to, as the shell atoms are: a relayed card arriving re-renders its reader.
vi.mock("../../state/entities", async () => {
  const { useSyncExternalStore } = await import("react");
  return {
    useQuietThreadShell: (ref: { environmentId: string; threadId: string } | null) => {
      mocks.shellReads += 1;
      return useSyncExternalStore(
        (listener) => {
          mocks.listeners.add(listener);
          return () => void mocks.listeners.delete(listener);
        },
        () => (ref === null ? null : (mocks.shells.get(`${ref.environmentId}|${ref.threadId}`) ?? null)),
      );
    },
  };
});
vi.mock("../../state/queries", () => ({
  useTurnItemDetail: (target: unknown) =>
    target === null ? { data: undefined, isPending: false } : { data: { item: mocks.kept }, isPending: false },
}));
vi.mock("@goat/client-runtime/goat2/fleet-interest", () => ({
  getMobileFleetSnapshots: () => mocks.snapshots ?? SNAPSHOTS,
  subscribeMobileFleetSnapshots: (listener: () => void) => {
    mocks.fleetSubscribes += 1;
    mocks.fleetListeners.add(listener);
    return () => void mocks.fleetListeners.delete(listener);
  },
  holdMobileMachineInterest: (...args: unknown[]) => {
    mocks.holds.push(args);
    return () => void (mocks.released += 1);
  },
}));
const CC05_UUID = "ea3c9060-f863-4622-b886-8db4bf74a236";
const SNAPSHOTS = [
  {
    environmentId: "env-hub",
    localNodeId: "node-hub",
    machines: [
      { status: { machine: { nodeId: "node-hub", name: "mbp-hub" }, state: "online" } },
      { status: { machine: { nodeId: "peer-c3", name: "cc-03" }, state: "online" } },
      { status: { machine: { nodeId: CC05_UUID, name: "cc-05" }, state: "online" } },
    ],
  },
];

import { TurnThreadCards } from "./TurnThreadCards";
import { TurnThreadTargetsContext } from "./turnThreadCards.logic";

const AT = "2026-12-05T08:00:00.000Z";
const raw = (id: string, ordinal: number, body: Record<string, unknown>) =>
  projectTurnItem({
    id, threadId: "thread-1", runId: "run-1", providerThreadId: null, providerTurnId: null, nativeItemRef: null,
    parentItemId: null, ordinal, status: "completed", title: null, startedAt: AT, completedAt: AT, updatedAt: AT, ...body,
  } as never) as OrchestrationV2TurnItem;

// The turn as the phone reads it from the log (owner bug 2026-12-05): Antigravity on mbp-hub launched a thread on
// cc-03; the thread_created item names no machine and the launch call kept only its compact metadata.
function storedFeed() {
  return buildThreadFeed([
    projected(userMessage(), 0),
    projected({ ...raw("launch:corr-1", 1, { type: "thread_created", targetThreadId: "t-remote", targetRunId: null, targetProviderInstanceId: "codex", targetModel: "claude" }), title: "P0 Fix" } as OrchestrationV2TurnItem, 1),
    projected(raw("call-1", 2, { type: "dynamic_tool", toolName: "goat.goat_call", input: { path: "thread.launch" }, outputOmitted: true, outputMeta: { threadId: "t-remote" } }), 2),
    projected(assistantMessage(), 3),
  ]);
}

describe("mobile turn thread cards", () => {
  it("finds the launched thread and the call whose kept output places it in a stored turn", () => {
    const targets = collectFeedTurnThreadTargets(storedFeed()).get("run-1") ?? [];
    expect(targets.map(({ threadId, title, via, host, nodeId }) => ({ threadId, title, via, host, nodeId }))).toEqual([
      { threadId: "t-remote", title: "P0 Fix", via: "launch", host: null, nodeId: null },
    ]);
    expect(targets[0]?.result?.sourceItemId).toBe("call-1");
  });

  it("resolves places the way the host resolves a host argument", () => {
    const known = { localNodeId: "node-hub", machines: [{ nodeId: "peer-c3", name: "cc-03" }, { nodeId: "a", name: "Twin" }, { nodeId: "b", name: "twin" }] };
    expect(lookupMobileTurnThread({ threadId: "t", host: null, nodeId: "peer-c3" }, known, null)).toMatchObject({ threadId: "goat2-remote:peer-c3:t", machine: { name: "cc-03" } });
    expect(lookupMobileTurnThread({ threadId: "t", host: "CC-03", nodeId: null }, known, null)).toMatchObject({ threadId: "goat2-remote:peer-c3:t" });
    expect(lookupMobileTurnThread({ threadId: "t", host: "twin", nodeId: null }, known, null)).toMatchObject({ ambiguous: true, machine: null });
    expect(lookupMobileTurnThread({ threadId: "t", host: "gone", nodeId: null }, known, null)).toMatchObject({ unknownHost: "gone" });
    expect(lookupMobileTurnThread({ threadId: "t", host: null, nodeId: null }, known, null)).toMatchObject({ threadId: "t", machine: null });
    // In a thread relayed from cc-03, a child it started without a host is on cc-03.
    expect(lookupMobileTurnThread({ threadId: "t", host: null, nodeId: null }, known, "peer-c3")).toMatchObject({ threadId: "goat2-remote:peer-c3:t" });
    expect(lookupMobileTurnThread({ threadId: "t", host: null, nodeId: "node-hub" }, known, null)).toMatchObject({ threadId: "t", machine: null });
  });

  it("places a linked thread where the turn that started it says it runs", () => {
    const known = { localNodeId: "node-hub", machines: [{ nodeId: "peer-c3", name: "cc-03" }, { nodeId: "peer-c8", name: "cc-08" }] };
    const target = (threadId: string, host: string | null) => ({ threadId, title: null, via: "launch" as const, host, nodeId: null });
    const byRun = new Map([["run-1", [target("t", "cc-03"), target("u", "gone")]]]);
    expect(placeFeedTurnThread(byRun, "t", known, null)).toEqual({ kind: "placed", threadId: "goat2-remote:peer-c3:t" });
    expect(placeFeedTurnThread(byRun, "other", known, null)).toBeNull();
    // A machine this app does not know, a name two machines share, or two different machines: fail closed.
    expect(placeFeedTurnThread(byRun, "u", known, null)).toEqual({ kind: "unresolved" });
    const twins = { ...known, machines: [...known.machines, { nodeId: "a", name: "Twin" }, { nodeId: "b", name: "twin" }] };
    expect(placeFeedTurnThread(new Map([["run-1", [target("t", "twin")]]]), "t", twins, null)).toEqual({ kind: "unresolved" });
    const split = new Map([["run-1", [target("t", "cc-03")]], ["run-2", [target("t", "cc-08")]]]);
    expect(placeFeedTurnThread(split, "t", known, null)).toEqual({ kind: "unresolved" });
  });

  it("links the machine the kept output names, then shows and opens the relayed card", async () => {
    mocks.kept = raw("call-1", 2, {
      type: "dynamic_tool", toolName: "goat.goat_call", input: { path: "thread.launch" },
      output: { threadId: "t-remote", runId: "rr-1", host: "cc-03", peerNodeId: "peer-c3" },
    });
    const targets = collectFeedTurnThreadTargets(storedFeed());
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const view = () => (
      <TurnThreadTargetsContext value={targets}>
        <TurnThreadCards runId={"run-1" as never} environmentId={"env-hub" as never} threadId={"thread-1" as never} />
      </TurnThreadTargetsContext>
    );
    await act(async () => root.render(view()));
    expect(container.textContent).toContain("P0 Fix");
    expect(container.textContent).toContain("On cc-03 · can't reach it from here right now");
    expect(mocks.holds).toEqual([["env-hub", { nodeId: "peer-c3", name: "cc-03" }, "visible", { open: true }]]);

    // The hub relays cc-03's card once the link is up.
    await act(async () => {
      mocks.shells.set("env-hub|goat2-remote:peer-c3:t-remote", {
        title: "P0 Fix on cc-03", deletedAt: null, hasPendingApprovals: false, hasPendingUserInput: false,
        pendingSubagentRequest: null, runtime: { status: "running" }, latestRun: { status: "running" },
        pendingBackgroundTasks: [], source: { latestAnswerExcerpt: undefined },
      });
      for (const listener of mocks.listeners) listener();
    });
    expect(container.textContent).toContain("P0 Fix on cc-03");
    expect(container.textContent).toContain("Working");
    const link = container.querySelector<HTMLElement>("button");
    expect(link).not.toBeNull();
    await act(async () => link?.click());
    expect(mocks.pushed).toEqual([
      { name: "Thread", params: { environmentId: "env-hub", threadId: "goat2-remote:peer-c3:t-remote" } },
    ]);
    await act(async () => root.unmount());
    container.remove();
    expect(mocks.released).toBeGreaterThan(0);
  });

  it("resolves a peer's Pen 2 node id the fleet does not list through its host label (IMG_3258)", () => {
    const known = {
      localNodeId: "node-hub",
      machines: [{ nodeId: "node-hub", name: "mbp-hub" }, { nodeId: CC05_UUID, name: "cc-05" }, { nodeId: "a", name: "Twin" }, { nodeId: "b", name: "twin" }],
    };
    expect(lookupMobileTurnThread({ threadId: "thr_r", host: "cc-05", nodeId: "dkekf3ogccyrvukqhztjz2drwq" }, known, null)).toEqual({
      threadId: `goat2-remote:${CC05_UUID}:thr_r`,
      machine: { nodeId: CC05_UUID, name: "cc-05" },
      ambiguous: false,
      unknownHost: null,
    });
    // A name two machines share still names none of them.
    expect(lookupMobileTurnThread({ threadId: "thr_r", host: "twin", nodeId: "pen-twin" }, known, null)).toMatchObject({ ambiguous: true, machine: null });
    // No machine by that name: the node id stays the only lead.
    expect(lookupMobileTurnThread({ threadId: "thr_r", host: "gone", nodeId: "pen-gone" }, known, null)).toMatchObject({
      threadId: "goat2-remote:pen-gone:thr_r",
      machine: { nodeId: "pen-gone", name: "gone" },
    });
  });

  it("opens a thread launched on a peer the launch names by Pen 2 id and the fleet by device id (IMG_3258)", async () => {
    mocks.holds.length = 0;
    mocks.pushed.length = 0;
    mocks.kept = raw("call-1", 2, {
      type: "dynamic_tool", toolName: "goat.goat_call", input: { path: "thread.launch" },
      output: { threadId: "t-remote", runId: "rr-5", host: "cc-05", peerNodeId: "dkekf3ogccyrvukqhztjz2drwq" },
    });
    mocks.shells.set(`env-hub|goat2-remote:${CC05_UUID}:t-remote`, {
      title: "Lane on cc-05", deletedAt: null, hasPendingApprovals: false, hasPendingUserInput: false,
      pendingSubagentRequest: null, runtime: { status: "running" }, latestRun: { status: "running" },
      pendingBackgroundTasks: [], source: { latestAnswerExcerpt: undefined },
    });
    const targets = collectFeedTurnThreadTargets(storedFeed());
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () =>
      root.render(
        <TurnThreadTargetsContext value={targets}>
          <TurnThreadCards runId={"run-1" as never} environmentId={"env-hub" as never} threadId={"thread-1" as never} />
        </TurnThreadTargetsContext>,
      ),
    );
    expect(container.textContent).toContain("Lane on cc-05");
    expect(container.textContent).not.toContain("can't reach it from here right now");
    expect(mocks.holds).toEqual([["env-hub", { nodeId: CC05_UUID, name: "cc-05" }, "visible", { open: true }]]);
    await act(async () => container.querySelector<HTMLElement>("button")?.click());
    expect(mocks.pushed).toEqual([
      { name: "Thread", params: { environmentId: "env-hub", threadId: `goat2-remote:${CC05_UUID}:t-remote` } },
    ]);
    await act(async () => root.unmount());
    container.remove();
  });

  it("keeps TurnThreadTargets map identity stable across unrelated feed updates and skips fleet subscription when empty", async () => {
    const cache = createTurnThreadTargetsCache();
    const feed1 = storedFeed();
    const map1 = cache(feed1);
    const feed2 = [
      ...feed1,
      ...buildThreadFeed([projected(assistantMessage("2026-12-05T08:01:00.000Z"), 4)]),
    ];
    const map2 = cache(feed2);
    expect(map2).toBe(map1);

    mocks.fleetSubscribes = 0;
    const container = document.createElement("div");
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    try {
      await act(async () =>
        root.render(
          <TurnThreadTargetsContext value={map1}>
            <TurnThreadCards
              runId={"run-without-targets" as never}
              environmentId={"env-hub" as never}
              threadId={"thread-1" as never}
            />
          </TurnThreadTargetsContext>,
        ),
      );
      expect(mocks.fleetSubscribes).toBe(0);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("P2-11: normalizes whitespace-only host labels to null so blank-named machines are never matched", () => {
    const known = {
      localNodeId: "node-hub",
      machines: [
        { nodeId: "node-hub", name: "mbp-hub" },
        { nodeId: "peer-blank", name: "   " },
      ],
    };
    expect(lookupMobileTurnThread({ threadId: "t", host: "   ", nodeId: "pen-other" }, known, null)).toEqual({
      threadId: "goat2-remote:pen-other:t",
      machine: { nodeId: "pen-other", name: "pen-other" },
      ambiguous: false,
      unknownHost: null,
    });
    expect(lookupMobileTurnThread({ threadId: "t", host: "   ", nodeId: null }, known, null)).toEqual({
      threadId: "t",
      machine: null,
      ambiguous: false,
      unknownHost: "   ",
    });
  });

  it("does not re-render turn cards when the fleet republishes the same machines (counter-only fleet frames)", async () => {
    mocks.kept = null;
    const targets = collectFeedTurnThreadTargets(storedFeed());
    const container = document.createElement("div");
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    // The fleet publishes fresh snapshot objects on every frame (fleetInterest.ts publish), as a counterSeq bump does.
    const republish = (rename?: string) => {
      mocks.snapshots = SNAPSHOTS.map((snapshot) => ({
        ...snapshot,
        machines: snapshot.machines.map((machine) => ({
          ...machine,
          work: { running: 1, attention: 0, counters: { counterSeq: Math.random() } },
          status: {
            ...machine.status,
            machine: {
              ...machine.status.machine,
              name: rename !== undefined && machine.status.machine.nodeId === "peer-c3" ? rename : machine.status.machine.name,
            },
          },
        })),
      }));
      for (const listener of mocks.fleetListeners) listener();
    };
    try {
      await act(async () =>
        root.render(
          <TurnThreadTargetsContext value={targets}>
            <TurnThreadCards runId={"run-1" as never} environmentId={"env-hub" as never} threadId={"thread-1" as never} />
          </TurnThreadTargetsContext>,
        ),
      );
      const afterMount = mocks.shellReads;
      expect(afterMount).toBeGreaterThan(0);
      for (let frame = 0; frame < 20; frame += 1) await act(async () => republish());
      expect(mocks.shellReads).toBe(afterMount);
      // A machine that is really renamed still reaches the cards.
      await act(async () => republish("cc-03-renamed"));
      expect(mocks.shellReads).toBeGreaterThan(afterMount);
    } finally {
      await act(async () => root.unmount());
      mocks.snapshots = null;
    }
  });
});
