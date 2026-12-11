import { EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  NavigationContext,
  type NavigationProp,
  type ParamListBase,
} from "@react-navigation/native";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

// The banner follows the server like web's useThreadWorkspaceStatus: on returning to the app,
// every half minute while the worktree needs attention, on each run, and on new thread items
// while it needs attention (goat#3692).
const mocks = vi.hoisted(() => ({
  status: { state: "missing" } as { state: string },
  shell: { latestRun: { runId: "run-1" }, itemCount: 3 },
  refresh: vi.fn(),
  appState: "active",
  appStateListeners: [] as Array<(state: string) => void>,
  focused: true,
  focusListeners: { focus: new Set<() => void>(), blur: new Set<() => void>() },
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => ({ _tag: "Success", value: mocks.status }),
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({
  squashAtomCommandFailure: () => new Error("failed"),
}));
vi.mock("react-native", () => ({
  View: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  AppState: {
    get currentState() {
      return mocks.appState;
    },
    addEventListener: (_event: string, listener: (state: string) => void) => {
      mocks.appStateListeners.push(listener);
      return {
        remove: () => {
          mocks.appStateListeners.splice(mocks.appStateListeners.indexOf(listener), 1);
        },
      };
    },
  },
}));
vi.mock("@react-navigation/native", async () => {
  const { createRequire } = await import("node:module");
  const { realpathSync } = await import("node:fs");
  const require = createRequire(import.meta.url);
  const nativeRequire = createRequire(
    realpathSync(require.resolve("@react-navigation/native/package.json")),
  );
  // The shipped focus hook, without the React Native view layer.
  const { NavigationContext, useFocusEffect }: typeof import("@react-navigation/native") =
    nativeRequire("@react-navigation/core");
  return { NavigationContext, useFocusEffect };
});
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children: React.ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: ({ label }: { label: string }) => <button>{label}</button>,
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { refresh: mocks.refresh } }));
vi.mock("../../state/entities", () => ({ useQuietThreadShell: () => mocks.shell }));
vi.mock("../../state/server", () => ({
  serverEnvironment: { threadWorkspaceStatus: () => "status-query", restoreThreadWorkspace: {} },
}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
import { LiveThreadWorkspaceBanner } from "./LiveThreadWorkspaceBanner";

const navigation = {
  isFocused: () => mocks.focused,
  addListener: (event: "focus" | "blur", listener: () => void) => {
    mocks.focusListeners[event].add(listener);
    return () => mocks.focusListeners[event].delete(listener);
  },
} as unknown as NavigationProp<ParamListBase>;

function setup(status: string) {
  mocks.status = { state: status };
  mocks.shell = { latestRun: { runId: "run-1" }, itemCount: 3 };
  mocks.refresh.mockReset();
  mocks.appState = "active";
  mocks.appStateListeners.length = 0;
  mocks.focused = true;
  mocks.focusListeners.focus.clear();
  mocks.focusListeners.blur.clear();
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = async () => {
    await act(async () =>
      root.render(
        <NavigationContext.Provider value={navigation}>
          <LiveThreadWorkspaceBanner
            environmentId={EnvironmentId.make("local")}
            threadId={ThreadId.make("thread")}
          />
        </NavigationContext.Provider>,
      ),
    );
  };
  return {
    render,
    appState: (state: string) =>
      act(() => {
        mocks.appState = state;
        for (const listener of mocks.appStateListeners.slice()) listener(state);
      }),
    focus: (next: boolean) =>
      act(() => {
        mocks.focused = next;
        for (const listener of mocks.focusListeners[next ? "focus" : "blur"]) listener();
      }),
    [Symbol.asyncDispose]: async () => {
      await act(async () => root.unmount());
    },
  };
}

it("refreshes a missing worktree's status when the app returns to the foreground", async () => {
  await using banner = setup("missing");
  await banner.render();
  expect(mocks.refresh).not.toHaveBeenCalled();
  banner.appState("background");
  banner.appState("active");
  expect(mocks.refresh).toHaveBeenCalledTimes(1);
  expect(mocks.refresh).toHaveBeenCalledWith("status-query");
});

it("refreshes every half minute only while the worktree needs attention", async () => {
  using _timers = { [Symbol.dispose]: () => vi.useRealTimers() };
  vi.useFakeTimers();
  {
    await using banner = setup("missing");
    await banner.render();
    act(() => vi.advanceTimersByTime(30_000));
    expect(mocks.refresh).toHaveBeenCalledTimes(1);
    act(() => vi.advanceTimersByTime(30_000));
    expect(mocks.refresh).toHaveBeenCalledTimes(2);
  }
  await using healthy = setup("present");
  await healthy.render();
  act(() => vi.advanceTimersByTime(90_000));
  expect(mocks.refresh).not.toHaveBeenCalled();
});

it("stops the half-minute timer while the app is backgrounded or the thread is off screen", async () => {
  using _timers = { [Symbol.dispose]: () => vi.useRealTimers() };
  vi.useFakeTimers();
  await using banner = setup("missing");
  await banner.render();
  banner.appState("background");
  expect(vi.getTimerCount()).toBe(0);
  act(() => vi.advanceTimersByTime(90_000));
  expect(mocks.refresh).not.toHaveBeenCalled();
  banner.appState("active");
  expect(mocks.refresh).toHaveBeenCalledTimes(1);
  act(() => vi.advanceTimersByTime(30_000));
  expect(mocks.refresh).toHaveBeenCalledTimes(2);

  banner.focus(false);
  expect(vi.getTimerCount()).toBe(0);
  act(() => vi.advanceTimersByTime(90_000));
  expect(mocks.refresh).toHaveBeenCalledTimes(2);
  banner.focus(true);
  act(() => vi.advanceTimersByTime(30_000));
  expect(mocks.refresh).toHaveBeenCalledTimes(3);
});

it("refreshes on a new run, even while the worktree is healthy", async () => {
  await using banner = setup("present");
  await banner.render();
  expect(mocks.refresh).not.toHaveBeenCalled();
  mocks.shell = { latestRun: { runId: "run-2" }, itemCount: 3 };
  await banner.render();
  expect(mocks.refresh).toHaveBeenCalledTimes(1);
});

it("refreshes on new thread items only while the worktree needs attention", async () => {
  await using banner = setup("missing");
  await banner.render();
  mocks.shell = { latestRun: { runId: "run-1" }, itemCount: 4 };
  await banner.render();
  expect(mocks.refresh).toHaveBeenCalledTimes(1);

  await using healthy = setup("present");
  await healthy.render();
  mocks.shell = { latestRun: { runId: "run-1" }, itemCount: 9 };
  await healthy.render();
  expect(mocks.refresh).not.toHaveBeenCalled();
});
