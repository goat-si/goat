import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  prepareGoatBotConversation: vi.fn(),
  startOpeningEnvironmentThread: vi.fn(),
  preloadConversationRouteScreen: vi.fn(),
  homeEnvId: "env-a" as string | null,
  poolRoute: undefined as unknown,
  catalogReady: true,
  catalogEntries: new Set(["env-a", "env-b"]),
  refusedEnvs: new Set<string>(),
  resolvedDestEnv: null as string | null,
}));

vi.mock("../../state/goatBotHomeEnvironment", () => ({
  expectedPoolOwner: (o: unknown) => o,
}));
vi.mock("../../state/threads", () => ({
  isEnvironmentConnectionRefused: (envId: string) => mocks.refusedEnvs.has(envId),
  prepareGoatBotConversation: mocks.prepareGoatBotConversation,
  readPassiveGoatBotTargetContext: () => ({
    homeEnvironmentId: mocks.homeEnvId,
    poolRoute: mocks.poolRoute,
    catalog: {
      isReady: mocks.catalogReady,
      entries: new Map([...mocks.catalogEntries].map((id) => [id, true])),
    },
  }),
  resolvePassiveBotDestinationEnvironment: () => mocks.resolvedDestEnv,
  startOpeningEnvironmentThread: mocks.startOpeningEnvironmentThread,
}));
vi.mock("../../deferred-route-screens", () => ({
  preloadConversationRouteScreen: mocks.preloadConversationRouteScreen,
}));
vi.mock("@goat2/client-runtime/connection", () => ({ setFocusedEstablishmentEnvironment: vi.fn() }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ dispatch: vi.fn() }) }));
vi.mock("../layout/adaptive-workspace-context", () => ({ useAdaptiveWorkspaceLayout: () => ({}) }));

import {
  captureWorkspaceDetailTapSnapshot,
  isWorkspaceDetailTapStillValid,
  resetConversationRoutePreloadsForTests,
  scheduleConversationRoutePreloads,
  startOpeningDetail,
} from "./useSelectWorkspaceDetail";

beforeEach(() => {
  vi.clearAllMocks();
  mocks.homeEnvId = "env-a";
  mocks.poolRoute = undefined;
  mocks.catalogReady = true;
  mocks.catalogEntries = new Set(["env-a", "env-b"]);
  mocks.refusedEnvs = new Set();
  mocks.resolvedDestEnv = null;
  resetConversationRoutePreloadsForTests();
});

describe("delayed tap revalidation", () => {
  it("invalidates normal, explicit-roster, and cross-computer member taps when home/owner drifts or destination refuses before execution", () => {
    const tap = { name: "GoatBot", params: { botId: "scout" } } as never;
    mocks.resolvedDestEnv = "env-b";
    const snap = captureWorkspaceDetailTapSnapshot(tap);
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(true);

    // Cross-computer destination member B becomes refused before execution.
    mocks.refusedEnvs.add("env-b");
    expect(isWorkspaceDetailTapStillValid(tap, snap)).toBe(false);
    mocks.refusedEnvs.delete("env-b");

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
});
