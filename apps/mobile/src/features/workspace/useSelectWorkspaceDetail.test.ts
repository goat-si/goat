import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  prepareGoatBotConversation: vi.fn(),
  startOpeningEnvironmentThread: vi.fn(),
  preloadConversationRouteScreen: vi.fn(),
}));

vi.mock("../../state/threads", () => ({
  prepareGoatBotConversation: mocks.prepareGoatBotConversation,
  startOpeningEnvironmentThread: mocks.startOpeningEnvironmentThread,
}));
vi.mock("../../deferred-route-screens", () => ({
  preloadConversationRouteScreen: mocks.preloadConversationRouteScreen,
}));
vi.mock("@goat2/client-runtime/connection", () => ({ setFocusedEstablishmentEnvironment: vi.fn() }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ dispatch: vi.fn() }) }));
vi.mock("../layout/adaptive-workspace-context", () => ({ useAdaptiveWorkspaceLayout: () => ({}) }));

import {
  resetConversationRoutePreloadsForTests,
  scheduleConversationRoutePreloads,
  startOpeningDetail,
} from "./useSelectWorkspaceDetail";

beforeEach(() => {
  vi.clearAllMocks();
  resetConversationRoutePreloadsForTests();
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
