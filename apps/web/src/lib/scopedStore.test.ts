import { describe, expect, it, vi } from "vitest";
import { createScopedStore } from "./scopedStore.ts";

interface DemoSnapshot {
  readonly status: "idle" | "ready";
  readonly value: number;
}

const INITIAL: DemoSnapshot = { status: "idle", value: 0 };

describe("createScopedStore", () => {
  it("returns stable subscribe and snapshot references per key and preserves ref across StrictMode remount", () => {
    const store = createScopedStore<DemoSnapshot, { readonly id: string }>({
      initialSnapshot: INITIAL,
    });
    const onStop = vi.fn();
    const onSubscribe = vi.fn(() => onStop);

    const sub1 = store.getStableSubscribe("k1", { id: "a" }, onSubscribe);
    const sub2 = store.getStableSubscribe("k1", { id: "a" }, onSubscribe);
    expect(sub1).toBe(sub2);

    const snap1 = store.getStableSnapshot("k1");
    const snap2 = store.getStableSnapshot("k1");
    expect(snap1).toBe(snap2);
    expect(snap1()).toBe(INITIAL);

    const listener = vi.fn();
    const unsub1 = sub1(listener);
    expect(onSubscribe).toHaveBeenCalledTimes(1);
    const entry = store.entries.get("k1");
    expect(entry?.meta).toEqual({ id: "a" });
    const controller = new AbortController();
    if (entry) entry.controller = controller;

    store.emit(entry!, { status: "ready", value: 42 });
    expect(listener).toHaveBeenCalledTimes(1);
    expect(snap1()).toEqual({ status: "ready", value: 42 });

    // Cleanup aborts controller, removes entry, and releases cache.
    unsub1();
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(controller.signal.aborted).toBe(true);
    expect(store.entries.has("k1")).toBe(false);
    expect(snap1()).toBe(INITIAL);

    // StrictMode remount invokes the exact same subscribe ref and re-pins it in cache.
    const unsub2 = sub1(listener);
    expect(store.getStableSubscribe("k1", { id: "a" }, onSubscribe)).toBe(sub1);
    expect(store.entries.has("k1")).toBe(true);
    unsub2();
  });

  it("prunes inactive cached keys once maxCachedKeys is reached", () => {
    const store = createScopedStore<DemoSnapshot>({
      initialSnapshot: INITIAL,
      maxCachedKeys: 2,
    });

    const subA = store.getStableSubscribe("a", undefined, () => undefined);
    const snapA = store.getStableSnapshot("a");
    store.getStableSubscribe("b", undefined, () => undefined);
    store.getStableSnapshot("b");

    // Neither "a" nor "b" is active, so adding "c" prunes them and returns a fresh ref later.
    store.getStableSubscribe("c", undefined, () => undefined);
    store.getStableSnapshot("c");
    expect(store.getStableSubscribe("a", undefined, () => undefined)).not.toBe(subA);
    expect(store.getStableSnapshot("a")).not.toBe(snapA);
  });
});
