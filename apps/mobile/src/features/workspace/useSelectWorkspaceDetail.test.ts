import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  prepareGoatBotConversation: vi.fn(),
  startOpeningEnvironmentThread: vi.fn(),
  preloadConversationRouteScreen: vi.fn(),
  homeEnvId: "env-a" as string | null,
  poolRoute: undefined as unknown,
  poolRouteLive: true,
  catalogReady: true,
  catalogEntries: new Set(["env-a", "env-b", "env-c"]),
  refusedEnvs: new Set<string>(),
  resolvedTarget: { kind: "unresolved" } as
    | { readonly kind: "resolved"; readonly environmentId: string; readonly threadId: string | null }
    | { readonly kind: "unresolved" }
    | { readonly kind: "blocked" },
}));

vi.mock("../../state/threads", () => ({
  isEnvironmentConnectionRefused: (envId: string) => mocks.refusedEnvs.has(envId),
  prepareGoatBotConversation: mocks.prepareGoatBotConversation,
  readPassiveGoatBotTargetContext: () => ({
    homeEnvironmentId: mocks.homeEnvId,
    poolRoute: mocks.poolRoute,
    poolRouteLive: mocks.poolRouteLive,
    catalog: {
      isReady: mocks.catalogReady,
      entries: new Map([...mocks.catalogEntries].map((id) => [id, true])),
    },
  }),
  resolvePassiveBotTarget: () => mocks.resolvedTarget,
  startOpeningEnvironmentThread: mocks.startOpeningEnvironmentThread,
}));
// The real hold and detail warmups; only the module evaluation itself is replaced.
vi.mock("../../deferred-route-screens", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../deferred-route-screens")>()),
  preloadConversationRouteScreen: mocks.preloadConversationRouteScreen,
}));
vi.mock("react-native", () => ({ View: "View" }));
vi.mock("@goat2/client-runtime/connection", () => ({ setFocusedEstablishmentEnvironment: vi.fn() }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ dispatch: vi.fn() }) }));
vi.mock("../layout/adaptive-workspace-context", () => ({ useAdaptiveWorkspaceLayout: () => ({}) }));

import {
  captureWorkspaceDetailTapSnapshot,
  holdConversationRoutePreloads,
  isWorkspaceDetailTapStillValid,
  resetConversationRoutePreloadsForTests,
  scheduleConversationRoutePreloads,
  startOpeningDetail,
} from "./useSelectWorkspaceDetail";
import {
  holdRoutePreloads,
  resetDetailRoutePreloadsForTests,
  scheduleDetailRouteGroupPreload,
} from "../../deferred-route-screens";

beforeEach(() => {
  vi.clearAllMocks();
  mocks.homeEnvId = "env-a";
  mocks.poolRoute = undefined;
  mocks.poolRouteLive = true;
  mocks.catalogReady = true;
  mocks.catalogEntries = new Set(["env-a", "env-b", "env-c"]);
  mocks.refusedEnvs = new Set();
  mocks.resolvedTarget = { kind: "unresolved" };
  resetConversationRoutePreloadsForTests();
  resetDetailRoutePreloadsForTests();
});

describe("delayed tap revalidation", () => {
  it("rejects a new owner revision even when the computer and member id still match", () => {
    const tap = { name: "GoatBot", params: { botId: "scout" } } as const;
    const route = {
      sourceId: "env-a",
      environmentId: "env-a",
      owner: { clusterId: "cluster", nodeId: "node", generation: 1, rosterRevision: 1 },
    };
    mocks.poolRoute = route;
    const snapshot = captureWorkspaceDetailTapSnapshot(tap);
    expect(isWorkspaceDetailTapStillValid(tap, snapshot)).toBe(true);
    mocks.poolRoute = { ...route, owner: { ...route.owner, rosterRevision: 2 } };
    expect(isWorkspaceDetailTapStillValid(tap, snapshot)).toBe(false);
  });

  it("does not replay a blocked tap when the same bot id becomes available", () => {
    const tap = { name: "GoatBot", params: { botId: "scout" } } as const;
    mocks.resolvedTarget = { kind: "blocked" };
    const snapshot = captureWorkspaceDetailTapSnapshot(tap);
    mocks.resolvedTarget = { kind: "resolved", environmentId: "env-a", threadId: "new-scout" };
    expect(isWorkspaceDetailTapStillValid(tap, snapshot)).toBe(false);
  });

  it("allows opening main GOAT Bot while Pool/home is waiting or refused, but still aborts if state drifts or replays into a live target", () => {
    const mainTap = { name: "GoatBot", params: {} } as const;
    mocks.poolRoute = null;
    mocks.poolRouteLive = false;
    mocks.resolvedTarget = { kind: "blocked" };
    const waitingSnap = captureWorkspaceDetailTapSnapshot(mainTap);
    // Unchanged waiting/blocked state opens GoatBotScreen so its recovery/connecting UI can render.
    expect(isWorkspaceDetailTapStillValid(mainTap, waitingSnap)).toBe(true);
    // If a live target appears while deferred, do not replay the blocked tap into it.
    mocks.resolvedTarget = { kind: "resolved", environmentId: "env-a", threadId: "main-1" };
    expect(isWorkspaceDetailTapStillValid(mainTap, waitingSnap)).toBe(false);
    // Standalone refused home with unchanged blocked main target still opens GoatBotScreen recovery.
    mocks.poolRoute = undefined;
    mocks.poolRouteLive = true;
    mocks.refusedEnvs.add("env-a");
    mocks.resolvedTarget = { kind: "blocked" };
    const refusedSnap = captureWorkspaceDetailTapSnapshot(mainTap);
    expect(isWorkspaceDetailTapStillValid(mainTap, refusedSnap)).toBe(true);
    // Home drift while deferred still aborts even for main bot.
    mocks.homeEnvId = "env-b";
    expect(isWorkspaceDetailTapStillValid(mainTap, refusedSnap)).toBe(false);
  });

  it("invalidates normal, explicit-roster, and multi-chat taps on home/owner drift, B->C remap, thread remap, or destination refusal", () => {
    const tap = { name: "GoatBot", params: { botId: "scout" } } as never;
    mocks.resolvedTarget = { kind: "resolved", environmentId: "env-b", threadId: "scout-thread-1" };
    const snap = captureWorkspaceDetailTapSnapshot(tap);
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(true);

    // Cross-computer destination member B becomes refused before execution.
    mocks.refusedEnvs.add("env-b");
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(false);
    mocks.refusedEnvs.delete("env-b");

    // B -> C remap against the now-current roster projection aborts stale navigation.
    mocks.resolvedTarget = { kind: "resolved", environmentId: "env-c", threadId: "scout-thread-1" };
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(false);

    // Same computer B, sessionThreadId remap aborts stale navigation.
    mocks.resolvedTarget = { kind: "resolved", environmentId: "env-b", threadId: "scout-thread-2" };
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(false);

    // Bot removed/blocked before execution aborts stale navigation.
    mocks.resolvedTarget = { kind: "blocked" };
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(false);
    mocks.resolvedTarget = { kind: "resolved", environmentId: "env-b", threadId: "scout-thread-1" };

    // Multi-chat / task route on B captures B independently of lease eligibility and rejects B refusal.
    const multiChatTap = { name: "GoatBot", params: { botId: "scout", taskId: "task-1" } } as never;
    mocks.resolvedTarget = { kind: "resolved", environmentId: "env-b", threadId: null };
    const multiSnap = captureWorkspaceDetailTapSnapshot(multiChatTap);
    expect(isWorkspaceDetailTapStillValid(multiChatTap, multiSnap)).toBe(true);
    mocks.refusedEnvs.add("env-b");
    expect(isWorkspaceDetailTapStillValid(multiChatTap, multiSnap)).toBe(false);
    mocks.refusedEnvs.delete("env-b");
    mocks.resolvedTarget = { kind: "resolved", environmentId: "env-b", threadId: "scout-thread-1" };

    // Pool owner becomes non-live via host_status before delayed execution.
    mocks.poolRouteLive = false;
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(false);
    mocks.poolRouteLive = true;

    // Home environment drifts while deferred (affects both normal and explicit-roster taps).
    const explicitTap = { name: "GoatBot", params: { botId: "scout", rosterEnvironmentId: "env-a" } } as never;
    const explicitSnap = captureWorkspaceDetailTapSnapshot(explicitTap);
    mocks.homeEnvId = "env-b";
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(false);
    expect(isWorkspaceDetailTapStillValid(explicitTap, explicitSnap)).toBe(false);

    // Restored home but refused before delayed execution.
    mocks.homeEnvId = "env-a";
    mocks.refusedEnvs.add("env-a");
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(false);
  });

  it("invalidates Thread taps when environment is removed or refused before execution", () => {
    const tap = { name: "Thread", params: { environmentId: "env-a", threadId: "t-1" } } as never;
    const snap = captureWorkspaceDetailTapSnapshot(tap);
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(true);

    mocks.catalogEntries.delete("env-a");
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(false);
  });
});

describe("startOpeningDetail", () => {
  it("prepares the GOAT Bot conversation a selected bot row opens", () => {
    startOpeningDetail({ name: "GoatBot", params: { botId: "researcher" } } as never);
    expect(mocks.prepareGoatBotConversation).toHaveBeenCalledExactlyOnceWith({ botId: "researcher" });
    expect(mocks.startOpeningEnvironmentThread).not.toHaveBeenCalled();
  });

  it("still opens a selected thread through startOpeningEnvironmentThread", () => {
    startOpeningDetail({ name: "Thread", params: { environmentId: "home", threadId: "t-1" } } as never);
    expect(mocks.startOpeningEnvironmentThread).toHaveBeenCalledExactlyOnceWith(
      EnvironmentId.make("home"),
      ThreadId.make("t-1"),
    );
    expect(mocks.prepareGoatBotConversation).not.toHaveBeenCalled();
  });
});

describe("scheduleConversationRoutePreloads", () => {
  it("lets a waiting Bot Home yield idle jobs from the dock without delaying a tapped route", () => {
    const jobs: Array<() => void> = [];
    const idle = (run: () => void) => jobs.push(run);
    scheduleConversationRoutePreloads(idle);
    const release = holdConversationRoutePreloads();
    scheduleConversationRoutePreloads(idle, "GoatBot");
    for (const work of jobs.splice(0)) work();
    expect(mocks.preloadConversationRouteScreen).not.toHaveBeenCalled();
    expect(jobs).toHaveLength(0);
    startOpeningDetail({ name: "GoatBot", params: { botId: "scout" } });
    expect(mocks.prepareGoatBotConversation).toHaveBeenCalledExactlyOnceWith({ botId: "scout" });
    release();
    release();
    expect(jobs).toHaveLength(2);
    for (const work of jobs.splice(0)) work();
    expect(mocks.preloadConversationRouteScreen.mock.calls).toEqual([["GoatBot"], ["Thread"]]);
  });

  it("releases only the last visible hold and does not book duplicate pending jobs", () => {
    const jobs: Array<() => void> = [];
    const idle = (run: () => void) => jobs.push(run);
    const first = holdConversationRoutePreloads();
    const second = holdConversationRoutePreloads();
    scheduleConversationRoutePreloads(idle, "GoatBot");
    first();
    expect(jobs).toHaveLength(0);
    second();
    expect(jobs).toHaveLength(2);
    const transient = holdConversationRoutePreloads();
    jobs.shift()!();
    transient();
    expect(jobs).toHaveLength(2);
    for (const work of jobs) work();
    expect(mocks.preloadConversationRouteScreen.mock.calls).toEqual([["GoatBot"], ["Thread"]]);
  });

  it("runs the Thread and GOAT Bot route modules once, one idle job each", () => {
    const idle: Array<() => void> = [];
    const requestIdle = (run: () => void) => idle.push(run);
    scheduleConversationRoutePreloads(requestIdle);
    scheduleConversationRoutePreloads(requestIdle);
    expect(idle).toHaveLength(2);
    expect(mocks.preloadConversationRouteScreen).not.toHaveBeenCalled();
    for (const run of idle) run();
    expect(mocks.preloadConversationRouteScreen.mock.calls).toEqual([["Thread"], ["GoatBot"]]);
    scheduleConversationRoutePreloads(requestIdle);
    expect(idle).toHaveLength(2);
  });

  it("gives the first idle slot to the visible Bots tab, even if another screen scheduled both", () => {
    const jobs: Array<() => void> = [];
    const idle = (run: () => void) => jobs.push(run);
    scheduleConversationRoutePreloads(idle);
    scheduleConversationRoutePreloads(idle, "GoatBot");
    expect(jobs).toHaveLength(2);
    jobs.shift()!();
    expect(mocks.preloadConversationRouteScreen.mock.calls).toEqual([["GoatBot"]]);
    scheduleConversationRoutePreloads(idle, "GoatBot");
    expect(jobs).toHaveLength(1);
    jobs.shift()!();
    expect(mocks.preloadConversationRouteScreen.mock.calls).toEqual([["GoatBot"], ["Thread"]]);
  });

  it("leaves a module that fails to load to its route's first render", () => {
    mocks.preloadConversationRouteScreen.mockImplementationOnce(() => {
      throw new Error("module init failed");
    });
    const idle: Array<() => void> = [];
    scheduleConversationRoutePreloads((run: () => void) => idle.push(run));
    expect(() => idle.forEach((run) => run())).not.toThrow();
    expect(mocks.preloadConversationRouteScreen).toHaveBeenCalledTimes(2);
  });

  it("does nothing where the runtime has no idle callbacks", () => {
    scheduleConversationRoutePreloads(null);
    expect(mocks.preloadConversationRouteScreen).not.toHaveBeenCalled();
  });

  it("parks conversation and detail warmups together behind one hold, such as an opening chat's", () => {
    const jobs: Array<() => void> = [];
    const idle = (run: () => void) => jobs.push(run);
    const detail = vi.fn();
    const opening = holdRoutePreloads();
    scheduleConversationRoutePreloads(idle, "GoatBot");
    scheduleDetailRouteGroupPreload("goat-bot", idle, detail);
    for (const work of jobs.splice(0)) work();
    expect(mocks.preloadConversationRouteScreen).not.toHaveBeenCalled();
    expect(detail).not.toHaveBeenCalled();
    // A tap never waits for the hold.
    startOpeningDetail({ name: "GoatBot", params: { botId: "scout" } });
    expect(mocks.prepareGoatBotConversation).toHaveBeenCalledExactlyOnceWith({ botId: "scout" });
    // The Bots tab's roster hold and the chat's hold overlap; only the last release books work.
    const roster = holdConversationRoutePreloads();
    opening();
    expect(jobs).toHaveLength(0);
    roster();
    expect(jobs).toHaveLength(3);
    for (const work of jobs.splice(0)) work();
    expect(mocks.preloadConversationRouteScreen.mock.calls).toEqual([["GoatBot"], ["Thread"]]);
    expect(detail).toHaveBeenCalledExactlyOnceWith("goat-bot");
  });
});
