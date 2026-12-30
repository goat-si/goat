import { describe, expect, it, vi } from "vitest";
import { createStaticActionsStore } from "./reactiveStore.ts";

describe("createStaticActionsStore (H-21)", () => {
  it("handles nested batch() exception safety and suppresses net no-op batches", () => {
    const store = createStaticActionsStore(
      { value: 1 },
      ({ set, batch }) => ({
        netNoop: () =>
          batch(() => {
            const initial = store.getSnapshot();
            set({ value: 2 });
            set(initial);
          }),
        throwInNested: () =>
          batch(() => {
            set({ value: 10 });
            batch(() => {
              set({ value: 20 });
              throw new Error("boom");
            });
          }),
        setVal: (value: number) => set({ value }),
      }),
    );

    const wakes = vi.fn();
    store.subscribe(wakes);

    store.actions.netNoop();
    expect(wakes).toHaveBeenCalledTimes(0);

    expect(() => store.actions.throwInNested()).toThrow("boom");
    // State changed before throw, so outer batch still flushes once and resets batchDepth.
    expect(store.getSnapshot().value).toBe(20);
    expect(wakes).toHaveBeenCalledTimes(1);

    // Subsequent writes still wake normally (batchDepth was restored in finally).
    store.actions.setVal(21);
    expect(wakes).toHaveBeenCalledTimes(2);
  });
});
