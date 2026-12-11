// @vitest-environment jsdom
import "./goatBotScreenTestHarness";
import type { EnvironmentId } from "@goat2/contracts";
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));
vi.mock("expo-haptics", () => ({
  impactAsync: async () => {},
  ImpactFeedbackStyle: { Light: "light" },
}));

// The machine check and the conversation catch-up a pull makes, answered by each test.
const pull = vi.hoisted(() => ({
  check: null as null | ((environmentId: string) => Promise<string>),
  catchUp: null as null | ((environmentId: string, threadId: string) => Promise<string>),
}));
vi.mock("../../state/environment-pull-refresh-deps", () => ({
  pullRefreshDeps: {
    viewedId: () => null,
    demandIds: async () => null,
    checkNow: (environmentId: EnvironmentId) => pull.check!(environmentId),
    catchUp: (environmentId: EnvironmentId, threadId: string) => pull.catchUp!(environmentId, threadId),
  },
}));

import { bot, list, render, screenSession, setupComposer } from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

const spinner = (container: HTMLElement) => container.querySelector('[role="progressbar"]');
const pullDown = () => act(async () => (list.props?.onRefresh as () => void)());

beforeEach(() => {
  setupComposer();
  screenSession.rows = [bot];
  screenSession.taskChips = new Map();
  screenSession.environmentId = "env-studio";
  screenSession.threadId = "t-main";
});

afterEach(() => {
  vi.useRealTimers();
  pull.check = null;
  pull.catchUp = null;
});

it("shows the spinner until the machine answered and the conversation caught up", async () => {
  const check = deferred<string>();
  const catchUp = deferred<string>();
  const caughtUp: Array<[string, string]> = [];
  pull.check = () => check.promise;
  pull.catchUp = (environmentId, threadId) => {
    caughtUp.push([environmentId, threadId]);
    return catchUp.promise;
  };
  const view = await render(<GoatBotScreen visible />);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  try {
    expect(list.props?.onRefresh).toBeTypeOf("function");
    expect(spinner(view.container)).toBeNull();

    await pullDown();
    expect(spinner(view.container)?.textContent).toBe("Refreshing");

    await act(async () => {
      check.resolve("live");
      await vi.advanceTimersByTimeAsync(1_000);
    });
    // The machine answered, but the conversation has not caught up yet.
    expect(caughtUp).toEqual([["env-studio", "t-main"]]);
    expect(spinner(view.container)).not.toBeNull();

    await act(async () => {
      catchUp.resolve("synchronized");
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(spinner(view.container)).toBeNull();
    // The messages stay on screen throughout.
    expect(view.container.querySelector(`[data-row="${bot.id}"]`)).not.toBeNull();
  } finally {
    await view.unmount();
  }
});

it("ends the pull without a catch-up when the machine does not answer", async () => {
  const catchUp = vi.fn(async () => "synchronized");
  pull.check = async () => "failed";
  pull.catchUp = catchUp;
  const view = await render(<GoatBotScreen visible />);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  try {
    await pullDown();
    expect(spinner(view.container)).not.toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(spinner(view.container)).toBeNull();
    expect(catchUp).not.toHaveBeenCalled();
  } finally {
    await view.unmount();
  }
});

it("offers no pull before the chat has a conversation", async () => {
  screenSession.threadId = null;
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(list.props?.onRefresh).toBeUndefined();
    expect(list.props?.refreshing).toBeUndefined();
  } finally {
    await view.unmount();
  }
});

it("offers no pull while the conversation's history is still loading", async () => {
  screenSession.historyLoading = true;
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(list.props?.onRefresh).toBeUndefined();
  } finally {
    await view.unmount();
    screenSession.historyLoading = false;
  }
});

