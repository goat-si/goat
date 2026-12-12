// @vitest-environment jsdom
import type { EnvironmentCheckOutcome } from "@goat2/client-runtime/state/connections";
import { EnvironmentId } from "@goat2/contracts";
import { act, StrictMode, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const haptics = vi.hoisted(() => ({ impactAsync: vi.fn(async () => {}) }));
vi.mock("expo-haptics", () => ({
  impactAsync: haptics.impactAsync,
  ImpactFeedbackStyle: { Light: "light" },
}));

import {
  combineCheckOutcomes,
  runHomePullRefresh,
  runThreadPullRefresh,
  usePullRefresh,
  type PullRefreshBinding,
  type PullRefreshDeps,
  type PullRefreshOutcome,
} from "./use-environment-pull-refresh";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const env = (name: string) => EnvironmentId.make(name);

function fakeDeps(overrides: Partial<PullRefreshDeps> = {}) {
  const checked: EnvironmentId[] = [];
  const caughtUp: Array<[EnvironmentId, string]> = [];
  const deps: PullRefreshDeps = {
    viewedId: () => env("viewed"),
    demandIds: async () => new Set([env("home"), env("viewed")]),
    checkNow: async (id) => {
      checked.push(id);
      return "live";
    },
    catchUp: async (id, threadId) => {
      caughtUp.push([id, threadId]);
      return "synchronized";
    },
    ...overrides,
  };
  return { deps, checked, caughtUp };
}

describe("home pull", () => {
  it("checks the viewed machine and the machines in demand, each once", async () => {
    const { deps, checked } = fakeDeps();
    const outcome = await runHomePullRefresh(deps, new AbortController().signal);
    expect(outcome).toBe("live");
    expect(checked).toEqual([env("viewed"), env("home")]);
  });

  it("reports the worst outcome across machines", async () => {
    const outcomes: Record<string, EnvironmentCheckOutcome> = { viewed: "live", home: "failed" };
    const { deps } = fakeDeps({ checkNow: async (id) => outcomes[id]! });
    expect(await runHomePullRefresh(deps, new AbortController().signal)).toBe("failed");
    expect(combineCheckOutcomes(["skipped", "reconnected", "live"])).toBe("reconnected");
    expect(combineCheckOutcomes(["skipped"])).toBe("skipped");
    expect(combineCheckOutcomes([])).toBe("unavailable");
  });

  it("has nothing to check without a viewed machine or demand", async () => {
    const { deps, checked } = fakeDeps({ viewedId: () => null, demandIds: async () => null });
    expect(await runHomePullRefresh(deps, new AbortController().signal)).toBe("unavailable");
    expect(checked).toEqual([]);
  });
});

describe("chat pull", () => {
  it("catches the thread up only after its machine answered", async () => {
    const { deps, caughtUp } = fakeDeps({ checkNow: async () => "reconnected" });
    expect(await runThreadPullRefresh(deps, env("m"), "thread-1", new AbortController().signal))
      .toBe("synchronized");
    expect(caughtUp).toEqual([[env("m"), "thread-1"]]);
  });

  it("ends with the check outcome when the machine did not answer", async () => {
    for (const check of ["failed", "timeout", "skipped"] as const) {
      const { deps, caughtUp } = fakeDeps({ checkNow: async () => check });
      expect(await runThreadPullRefresh(deps, env("m"), "t", new AbortController().signal))
        .toBe(check);
      expect(caughtUp).toEqual([]);
    }
  });

  it("treats a rejected check or catch-up as failed", async () => {
    const rejected = fakeDeps({ checkNow: () => Promise.reject(new Error("x")) });
    expect(await runThreadPullRefresh(rejected.deps, env("m"), "t", new AbortController().signal))
      .toBe("failed");
    const catchUpRejects = fakeDeps({ catchUp: () => Promise.reject(new Error("y")) });
    expect(
      await runThreadPullRefresh(catchUpRejects.deps, env("m"), "t", new AbortController().signal),
    ).toBe("failed");
  });
});

describe("usePullRefresh", () => {
  let host: HTMLDivElement;
  beforeEach(() => {
    vi.useFakeTimers();
    haptics.impactAsync.mockClear();
    host = document.createElement("div");
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  function renderHook(run: ((signal: AbortSignal) => Promise<PullRefreshOutcome>) | null) {
    const seen: Array<PullRefreshBinding | null> = [];
    function Probe() {
      const binding = usePullRefresh(run);
      useEffect(() => {
        seen.push(binding);
      });
      return null;
    }
    const root = createRoot(host);
    act(() => root.render(<StrictMode><Probe /></StrictMode>));
    return { root, latest: () => seen.at(-1) ?? null };
  }

  it("shows refreshing while a pull runs, joins repeat pulls and gives one haptic", async () => {
    let finish!: (outcome: PullRefreshOutcome) => void;
    const run = vi.fn(() => new Promise<PullRefreshOutcome>((resolve) => (finish = resolve)));
    const { root, latest } = renderHook(run);
    expect(latest()?.refreshing).toBe(false);
    act(() => latest()!.onRefresh());
    act(() => latest()!.onRefresh());
    expect(latest()?.refreshing).toBe(true);
    expect(run).toHaveBeenCalledTimes(1);
    await act(async () => {
      finish("live");
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(latest()?.refreshing).toBe(false);
    // The haptic module loads on first use (lazyNativeModules.ts), so the tap lands after that load.
    await act(async () => {
      await vi.dynamicImportSettled();
    });
    expect(haptics.impactAsync).toHaveBeenCalledTimes(1);
    expect(haptics.impactAsync).toHaveBeenCalledWith("light");
    act(() => root.unmount());
  });

  it("offers no refresh control when there is nothing to refresh", () => {
    const { root, latest } = renderHook(null);
    expect(latest()).toBeNull();
    act(() => root.unmount());
  });

  it("cancels the running check when the screen goes away", async () => {
    let signal: AbortSignal | null = null;
    const { root, latest } = renderHook((s) => {
      signal = s;
      return new Promise<PullRefreshOutcome>(() => {});
    });
    act(() => latest()!.onRefresh());
    act(() => root.unmount());
    expect(signal!.aborted).toBe(true);
  });
});

