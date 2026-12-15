import * as NodeModule from "node:module";
import { describe, expect, it } from "vite-plus/test";
import {
  selectWorkspaceDetail,
  setNativelyPoppingWorkspaceRoute,
  workspaceDetailLinkAction,
  workspaceDetailRouter,
  type WorkspaceDetail,
} from "./workspace-detail-selection";

const require = NodeModule.createRequire(import.meta.url);
const requireFromNative = NodeModule.createRequire(
  require.resolve("@react-navigation/native/package.json"),
);
const requireFromCore = NodeModule.createRequire(
  requireFromNative.resolve("@react-navigation/core/package.json"),
);
const { StackActions, StackRouter } = requireFromCore("@react-navigation/routers") as {
  readonly StackActions: typeof import("@react-navigation/native").StackActions;
  readonly StackRouter: typeof import("@react-navigation/native").StackRouter;
};

const base = StackRouter({});
const router = { ...base, ...workspaceDetailRouter(base) };
const options = {
  routeNames: [
    "Home",
    "GoatBot",
    "Thread",
    "ThreadFiles",
    "PullRequest",
    "PullRequestReviewers",
    "Settings",
    "SettingsAppearance",
    "GitOverview",
  ],
  routeParamList: {},
  routeGetIdList: {},
};
type State = ReturnType<typeof base.getInitialState>;
type RouterAction = Parameters<typeof base.getStateForAction>[1];

const threadA = { name: "Thread", params: { environmentId: "env", threadId: "a" } } as const;
const threadB = { name: "Thread", params: { environmentId: "env", threadId: "b" } } as const;
const pullRequest = {
  name: "PullRequest",
  params: { environmentId: "env", projectId: "p", repository: "o/r", number: 1, host: "h" },
} as const;

function apply(state: State, action: Parameters<typeof base.getStateForAction>[1]) {
  const next = router.getStateForAction(state, action, options);
  if (!next) throw new Error(`Router rejected ${action.type}`);
  // React Navigation rehydrates every state a router returns, as a stale RESET needs.
  return base.getRehydratedState(next as State, options);
}

function select(
  state: State,
  detail: WorkspaceDetail,
  sheet?: Parameters<typeof selectWorkspaceDetail>[1],
) {
  return apply(state, selectWorkspaceDetail(detail, sheet) as unknown as RouterAction);
}

function push(state: State, name: string, params?: object) {
  return apply(state, StackActions.push(name, params));
}

const home = () => base.getInitialState(options);
const page = (state: State) => ({
  names: state.routes.map((route) => route.name),
  index: state.index,
});

describe("selectWorkspaceDetail", () => {
  it("selects a bot task and can replace it with a coding thread", () => {
    const bot = select(home(), { name: "GoatBot", params: { taskId: "task-1" } });
    expect(page(bot)).toEqual({ names: ["Home", "GoatBot"], index: 1 });
    expect(bot.routes[1]?.params).toEqual({ taskId: "task-1" });
    const coding = select(bot, threadA);
    expect(page(coding)).toEqual({ names: ["Home", "Thread"], index: 1 });
    expect(coding.routes[1]?.params).toEqual(threadA.params);
  });

  it("swaps the open thread in place instead of pushing another", () => {
    const first = select(home(), threadA);
    const second = select(first, threadB);
    expect(page(second)).toEqual({ names: ["Home", "Thread"], index: 1 });
    expect(second.routes[1]?.key).toBe(first.routes[1]?.key);
    expect(second.routes[1]?.params).toEqual(threadB.params);
  });

  it.each([
    ["a page drilled into from the thread", (state: State) => push(state, "ThreadFiles")],
    ["a linked thread", (state: State) => push(state, "Thread", threadB.params)],
    ["a pull request opened from the thread", (state: State) => push(state, "PullRequest")],
    ["a sheet", (state: State) => push(state, "GitOverview")],
  ])("leaves only the selection when %s is on top", (_, drillIn) => {
    const thread = select(home(), threadA);
    const selected = select(drillIn(thread), threadA);
    expect(page(selected)).toEqual({ names: ["Home", "Thread"], index: 1 });
    expect(selected.routes[1]?.key).toBe(thread.routes[1]?.key);
  });

  it("replaces another tab's page and Settings with the selection", () => {
    const settings = push(push(select(home(), threadA), "Settings"), "SettingsAppearance");
    const selected = select(settings, pullRequest);
    expect(page(selected)).toEqual({ names: ["Home", "PullRequest"], index: 1 });
    expect(selected.routes[0]?.key).toBe(settings.routes[0]?.key);
  });

  it("puts Home under a cold-linked page and a sheet over the selection", () => {
    const cold = apply(home(), { type: "RESET", payload: { index: 0, routes: [pullRequest] } });
    const selected = select(cold, pullRequest, {
      name: "PullRequestReviewers",
      params: pullRequest.params,
    });
    expect(page(selected)).toEqual({
      names: ["Home", "PullRequest", "PullRequestReviewers"],
      index: 2,
    });
  });

  it("returns the exact same state on a popping-free re-selection of the already-open detail", () => {
    const bot = select(home(), { name: "GoatBot", params: { botId: "scout", rosterEnvironmentId: "env-1" } });
    const again = router.getStateForAction(
      bot,
      selectWorkspaceDetail({ name: "GoatBot", params: { botId: "scout", rosterEnvironmentId: "env-1" } }) as unknown as RouterAction,
      options,
    );
    expect(again).toBe(bot);
  });

  it("distinguishes GoatBot routes by rosterEnvironmentId when multiple exist on the stack", () => {
    const first = select(home(), { name: "GoatBot", params: { botId: "scout", rosterEnvironmentId: "env-1" } });
    const pushed = push(first, "GoatBot", { botId: "scout", rosterEnvironmentId: "env-2" });
    const pickedSecond = select(pushed, { name: "GoatBot", params: { botId: "scout", rosterEnvironmentId: "env-2" } });
    expect(pickedSecond.routes[1]?.key).toBe(pushed.routes[2]?.key);
  });

  it("never reuses the page native Back is popping", () => {
    const thread = select(home(), threadA);
    setNativelyPoppingWorkspaceRoute(thread.routes[1]!.key);
    try {
      const selected = select(thread, threadA);
      expect(page(selected)).toEqual({ names: ["Home", "Thread"], index: 1 });
      expect(selected.routes[1]?.key).not.toBe(thread.routes[1]?.key);
    } finally {
      setNativelyPoppingWorkspaceRoute(null);
    }
  });
});

describe("workspaceDetailLinkAction", () => {
  it("selects a linked thread, pull request, or GOAT Bot conversation with source=link, and leaves other links alone", () => {
    expect(workspaceDetailLinkAction({ routes: [{ name: "Home" }, threadA] })).toEqual({
      ...selectWorkspaceDetail(threadA, undefined, "link"),
      payload: { detail: threadA, sheet: undefined, source: "link" },
    });
    expect(workspaceDetailLinkAction({ routes: [pullRequest] })).toEqual({
      ...selectWorkspaceDetail(pullRequest, undefined, "link"),
      payload: { detail: pullRequest, sheet: undefined, source: "link" },
    });
    expect(workspaceDetailLinkAction({ routes: [{ name: "Home" }, { name: "GoatBot", params: {} }] })).toEqual({
      ...selectWorkspaceDetail({ name: "GoatBot", params: {} }, undefined, "link"),
      payload: { detail: { name: "GoatBot", params: {} }, sheet: undefined, source: "link" },
    });
    expect(
      workspaceDetailLinkAction({ routes: [{ name: "Home" }, { name: "GoatBot", params: { botId: "scout" } }] }),
    ).toEqual({
      ...selectWorkspaceDetail({ name: "GoatBot", params: { botId: "scout" } }, undefined, "link"),
      payload: { detail: { name: "GoatBot", params: { botId: "scout" } }, sheet: undefined, source: "link" },
    });
    expect(
      workspaceDetailLinkAction({ routes: [{ name: "GoatBot", params: { taskId: "task-1" } }] }),
    ).toEqual({
      ...selectWorkspaceDetail({ name: "GoatBot", params: { taskId: "task-1" } }, undefined, "link"),
      payload: { detail: { name: "GoatBot", params: { taskId: "task-1" } }, sheet: undefined, source: "link" },
    });
    expect(
      workspaceDetailLinkAction({
        routes: [{ name: "Home" }, { name: "Settings" }, { name: "SettingsAppearance" }],
      }),
    ).toBeUndefined();
  });
});
