// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

const {
  poolManagerConfigs,
  mockGetDiffRenderOptions,
  mockSetRenderOptions,
  mockTerminate,
  appearanceListeners,
  settingsListeners,
} = vi.hoisted(() => ({
  poolManagerConfigs: [] as Array<{ poolSize?: number; totalASTLRUCacheSize?: number }>,
  mockGetDiffRenderOptions: vi.fn(() => ({ theme: "goat-light" })),
  mockSetRenderOptions: vi.fn(async (_options: unknown) => undefined),
  mockTerminate: vi.fn(),
  appearanceListeners: new Set<() => void>(),
  settingsListeners: new Set<() => void>(),
}));

vi.mock("@pierre/diffs/worker/worker.js?worker", () => ({
  default: class FakeWorker {
    terminate() {}
  },
}));

vi.mock("@pierre/diffs/worker", () => ({
  WorkerPoolManager: class FakeWorkerPoolManager {
    constructor(poolOptions: { poolSize?: number; totalASTLRUCacheSize?: number }) {
      poolManagerConfigs.push(poolOptions);
    }
    getDiffRenderOptions() {
      return mockGetDiffRenderOptions();
    }
    setRenderOptions(options: unknown) {
      return mockSetRenderOptions(options);
    }
    isInitialized() {
      return true;
    }
    isWorkingPool() {
      return true;
    }
    initialize() {
      return Promise.resolve();
    }
    terminate() {
      mockTerminate();
    }
  },
}));

vi.mock("../hooks/useTheme", () => ({
  getRenderedAppearance: () => "light",
  subscribeRenderedAppearance: (listener: () => void) => {
    appearanceListeners.add(listener);
    return () => appearanceListeners.delete(listener);
  },
}));

vi.mock("../hooks/useSettings", () => ({
  subscribeClientSettings: (listener: () => void) => {
    settingsListeners.add(listener);
    return () => settingsListeners.delete(listener);
  },
}));

import {
  DiffWorkerPoolProvider,
  resolveDiffWorkerPoolSize,
} from "./DiffWorkerPoolProvider";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  poolManagerConfigs.length = 0;
  mockGetDiffRenderOptions.mockClear();
  mockSetRenderOptions.mockClear();
  mockTerminate.mockClear();
  vi.restoreAllMocks();
});

describe("DiffWorkerPoolProvider", () => {
  it("caps the WASM diff worker pool at 3 workers even on high-core machines", () => {
    expect(resolveDiffWorkerPoolSize(2)).toBe(2);
    expect(resolveDiffWorkerPoolSize(4)).toBe(2);
    expect(resolveDiffWorkerPoolSize(6)).toBe(3);
    expect(resolveDiffWorkerPoolSize(16)).toBe(3);
    expect(resolveDiffWorkerPoolSize(32)).toBe(3);
  });

  it("caps AST cache, avoids unrelated settings subscriptions, and avoids redundant double-renders on subsequent mounts", async () => {
    const firstRenderCount = vi.fn();
    const secondRenderCount = vi.fn();

    function FirstProbe() {
      firstRenderCount();
      return createElement("span", null, "first");
    }
    function SecondProbe() {
      secondRenderCount();
      return createElement("span", null, "second");
    }

    const hostA = document.createElement("div");
    const hostB = document.createElement("div");
    const rootA = createRoot(hostA);
    const rootB = createRoot(hostB);

    await act(async () => {
      rootA.render(createElement(DiffWorkerPoolProvider, null, createElement(FirstProbe)));
    });
    expect(poolManagerConfigs).toHaveLength(1);
    expect(poolManagerConfigs[0]?.poolSize).toBeLessThanOrEqual(3);
    expect(poolManagerConfigs[0]?.totalASTLRUCacheSize).toBeLessThanOrEqual(120);

    // Unrelated client settings changes must not subscribe or wake the diff worker pool.
    expect(settingsListeners.size).toBe(0);
    for (const listener of settingsListeners) listener();
    expect(mockGetDiffRenderOptions).not.toHaveBeenCalled();

    // Flush the microtask after initial pool creation; mounting a second provider while the pool
    // already exists must not trigger a synchronous double-render.
    await Promise.resolve();
    await act(async () => {
      rootB.render(createElement(DiffWorkerPoolProvider, null, createElement(SecondProbe)));
    });
    expect(secondRenderCount).toHaveBeenCalledTimes(1);

    await act(async () => {
      rootA.unmount();
      rootB.unmount();
    });
  });
});
