import { describe, expect, it, vi } from "vitest";
import { createStaticActionsStore } from "./reactiveStore.ts";
import { createMediaStudioStore, type MediaStudioApi } from "./mediaStudioStore.ts";

describe("createStaticActionsStore (H-21)", () => {
  it("keeps actions strictly frozen, separate from reactive state, and referentially invariant across updates", () => {
    const store = createStaticActionsStore(
      { count: 0, label: "idle" },
      ({ get, set, batch }) => ({
        inc: (by = 1) => set((s) => ({ ...s, count: s.count + by })),
        setLabel: (label: string) => set((s) => (s.label === label ? s : { ...s, label })),
        bumpBoth: (label: string) =>
          batch(() => {
            set((s) => ({ ...s, count: s.count + 1 }));
            set((s) => ({ ...s, label }));
          }),
        readCount: () => get().count,
      }),
    );

    const actionsRef = store.actions;
    expect(Object.isFrozen(actionsRef)).toBe(true);
    expect("inc" in store.getSnapshot()).toBe(false);

    const wakes = vi.fn();
    const unsub = store.subscribe(wakes);

    store.actions.inc(2);
    expect(store.getSnapshot()).toEqual({ count: 2, label: "idle" });
    expect(store.actions).toBe(actionsRef);
    expect(wakes).toHaveBeenCalledTimes(1);

    // No-op update must not wake listeners
    store.actions.setLabel("idle");
    expect(wakes).toHaveBeenCalledTimes(1);

    // Batched update coalesces into a single wake
    store.actions.bumpBoth("active");
    expect(store.getSnapshot()).toEqual({ count: 3, label: "active" });
    expect(wakes).toHaveBeenCalledTimes(2);
    expect(store.actions).toBe(actionsRef);
    expect(store.actions.readCount()).toBe(3);

    unsub();
    store.actions.inc(1);
    expect(wakes).toHaveBeenCalledTimes(2);
  });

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

describe("MediaStudioStore H-21 static actions", () => {
  it("exposes a frozen static actions object separate from MediaStudioState", () => {
    const api: MediaStudioApi = {
      list: async () => ({ items: [], total: 0 }),
      update: async () => { throw new Error("unused"); },
      remove: async () => {},
      generate: async () => ({ libraryItemId: "item-1" } as never),
    };
    const store = createMediaStudioStore(api, {
      createAbort: () => ({ signal: { aborted: false }, abort: () => {} }),
    });
    const actionsRef = store.actions;
    expect(Object.isFrozen(actionsRef)).toBe(true);
    expect("refresh" in store.getState()).toBe(false);

    store.actions.setFilter("images");
    expect(store.getState().filter).toBe("images");
    expect(store.actions).toBe(actionsRef);
    store.actions.dispose();
  });
});
