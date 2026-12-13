import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { noteIdleReclaimCandidate } from "./idleMemoryReclaim.ts";
import {
  PERCEIVED_PERF_HOOK_DELAY_MS,
  PERCEIVED_PERF_HOOK_IDS,
  composePrewarmProps,
  createPrewarmIntentController,
  createPrewarmRegistry,
  getPerceivedPerfPrewarmStats,
  resetPerceivedPerfPrewarmForTests,
  runPerceivedPerfPrewarm,
} from "./perceivedPerfPrewarm.ts";

describe("perceivedPerfPrewarm", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    resetPerceivedPerfPrewarmForTests();
  });

  afterEach(() => {
    resetPerceivedPerfPrewarmForTests();
    vi.useRealTimers();
  });

  it("declares all 6 perceived-performance prewarm hooks with positive delays", () => {
    expect(PERCEIVED_PERF_HOOK_IDS).toEqual([
      "folded-turn",
      "rail-destination",
      "sidebar-thread",
      "right-panel-tab",
      "settings-section",
      "composer-palette",
    ]);
    for (const id of PERCEIVED_PERF_HOOK_IDS) {
      expect(PERCEIVED_PERF_HOOK_DELAY_MS[id]).toBeGreaterThan(0);
    }
  });

  it("deduplicates in-flight and completed prewarms and retries after failure", async () => {
    const registry = createPrewarmRegistry({ connection: () => ({ effectiveType: "4g" }) });
    const deferred = Promise.withResolvers<void>();
    const task = vi.fn(() => deferred.promise);

    const first = registry.prewarm("rail-destination", "usage", task);
    const second = registry.prewarm("rail-destination", "usage", task);
    expect(task).toHaveBeenCalledTimes(1);
    expect(second).toBe(first);

    deferred.resolve();
    await first;

    // Completed entry is cached and deduplicated.
    await registry.prewarm("rail-destination", "usage", task);
    expect(task).toHaveBeenCalledTimes(1);
    expect(registry.stats()["rail-destination"]).toMatchObject({ triggered: 1, deduped: 2 });

    // A failing task is never pinned in the completed cache and retries cleanly.
    const failing = vi
      .fn<() => Promise<void>>()
      .mockRejectedValueOnce(new Error("chunk failed"))
      .mockResolvedValueOnce(undefined);
    await expect(registry.prewarm("settings-section", "/settings/general", failing)).rejects.toThrow("chunk failed");
    await expect(registry.prewarm("settings-section", "/settings/general", failing)).resolves.toBeUndefined();
    expect(failing).toHaveBeenCalledTimes(2);
  });

  it("refuses speculative prewarms on Save-Data, cellular, and 3g or slower networks", async () => {
    const slowRegistry = createPrewarmRegistry({ connection: () => ({ saveData: true }) });
    const cellularRegistry = createPrewarmRegistry({ connection: () => ({ type: "cellular" }) });
    const threeGRegistry = createPrewarmRegistry({ connection: () => ({ effectiveType: "3g" }) });
    const loader = vi.fn(async () => undefined);

    await slowRegistry.prewarm("right-panel-tab", "preview:1", loader);
    await cellularRegistry.prewarm("sidebar-thread", "t-1", loader);
    await threeGRegistry.prewarm("composer-palette", "palette", loader);

    expect(loader).not.toHaveBeenCalled();
    expect(slowRegistry.stats()["right-panel-tab"].skippedByNetwork).toBe(1);
    expect(cellularRegistry.stats()["sidebar-thread"].skippedByNetwork).toBe(1);
    expect(threeGRegistry.stats()["composer-palette"].skippedByNetwork).toBe(1);
  });

  it("evicts completed entries at the LRU cap and reclaims them on idle memory pressure", async () => {
    const loader = vi.fn(async () => undefined);
    await runPerceivedPerfPrewarm("sidebar-thread", "t-1", loader);
    await runPerceivedPerfPrewarm("sidebar-thread", "t-1", loader);
    expect(loader).toHaveBeenCalledTimes(1);

    noteIdleReclaimCandidate("window-hidden");
    expect(getPerceivedPerfPrewarmStats()["sidebar-thread"].reclaimed).toBeGreaterThanOrEqual(1);

    await runPerceivedPerfPrewarm("sidebar-thread", "t-1", loader);
    expect(loader).toHaveBeenCalledTimes(2);

    const small = createPrewarmRegistry({ maxCompletedEntries: 2, connection: () => ({ effectiveType: "4g" }) });
    const count = vi.fn(async () => undefined);
    await small.prewarm("settings-section", "a", count);
    await small.prewarm("settings-section", "b", count);
    await small.prewarm("settings-section", "c", count);
    // "a" was evicted by LRU cap of 2.
    await small.prewarm("settings-section", "a", count);
    expect(count).toHaveBeenCalledTimes(4);
  });

  it("createPrewarmIntentController keeps at most one pending timer across a list and cancels on leave/down/unmount", () => {
    const fired: string[] = [];
    const controller = createPrewarmIntentController("rail-destination", (key) => fired.push(key), {
      delayMs: 90,
      connection: () => ({ effectiveType: "4g" }),
    });

    const a = controller.propsFor("decisions");
    const b = controller.propsFor("usage");
    const fakeEl = { matches: () => false } as unknown as Element;

    a.onPointerEnter({ pointerType: "mouse", currentTarget: fakeEl } as never);
    vi.advanceTimersByTime(50);
    // Moving to B cancels A and starts B cleanly.
    b.onPointerEnter({ pointerType: "mouse", currentTarget: fakeEl } as never);
    vi.advanceTimersByTime(50);
    expect(fired).toEqual([]);
    vi.advanceTimersByTime(45);
    expect(fired).toEqual(["usage"]);

    // Touch never starts a speculative hover timer.
    a.onPointerEnter({ pointerType: "touch", currentTarget: fakeEl } as never);
    vi.advanceTimersByTime(200);
    expect(fired).toEqual(["usage"]);

    // Pointer down cancels before firing.
    a.onPointerEnter({ pointerType: "mouse", currentTarget: fakeEl } as never);
    a.onPointerDown();
    vi.advanceTimersByTime(200);
    expect(fired).toEqual(["usage"]);
  });

  it("composePrewarmProps chains pointer/focus handlers without clobbering existing listeners", () => {
    const order: string[] = [];
    const merged = composePrewarmProps(
      {
        onPointerEnter: () => order.push("existing-enter"),
        onPointerDown: () => order.push("existing-down"),
      },
      {
        onPointerEnter: () => order.push("prewarm-enter"),
        onPointerLeave: () => order.push("prewarm-leave"),
        onPointerDown: () => order.push("prewarm-down"),
        onFocus: () => order.push("prewarm-focus"),
        onBlur: () => order.push("prewarm-blur"),
      },
    );

    merged.onPointerEnter?.({} as never);
    merged.onPointerDown?.({} as never);
    expect(order).toEqual(["existing-enter", "prewarm-enter", "existing-down", "prewarm-down"]);
  });
});
