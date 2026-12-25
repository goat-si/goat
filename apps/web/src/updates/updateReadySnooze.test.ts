import { afterEach, describe, expect, it, vi } from "vitest";
import { updateReadySnooze } from "./updateReadySnooze.ts";

describe("update ready snooze", () => {
  afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });
  it("retries a failed initial desktop read", async () => {
    vi.useFakeTimers();
    vi.resetModules();
    const get = vi.fn().mockRejectedValueOnce(new Error("temporarily unavailable")).mockResolvedValue(null);
    vi.stubGlobal("window", { goat2Desktop: { getUpdateReadySnooze: get, onUpdateReadySnooze: () => () => {} } });
    const { updateReadySnooze: store } = await import("./updateReadySnooze.ts");
    const off = store.subscribe(() => {});
    await vi.advanceTimersByTimeAsync(5000);
    expect(get).toHaveBeenCalledTimes(2);
    expect(store.getSnapshot()).toBeNull();
    off();
  });
  it("waits for desktop snooze state and does not overwrite a newer broadcast with an older reply", async () => {
    vi.resetModules();
    let resolveGet!: (value: null) => void;
    let broadcast!: (value: { version: string; untilMs: number } | null) => void;
    vi.stubGlobal("window", { goat2Desktop: { getUpdateReadySnooze: () => new Promise((resolve) => { resolveGet = resolve; }), onUpdateReadySnooze: (listener: typeof broadcast) => { broadcast = listener; return () => {}; } } });
    const { updateReadySnooze: store } = await import("./updateReadySnooze.ts");
    const off = store.subscribe(() => {});
    expect(store.getSnapshot()).toBeUndefined();
    broadcast({ version: "2", untilMs: 10000 });
    resolveGet(null);
    await Promise.resolve();
    expect(store.getSnapshot()?.version).toBe("2");
    off();
  });
  it("snoozes locally and notifies all subscribers again on expiry", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(1000);
    vi.stubGlobal("window", {});
    const first = vi.fn();
    const second = vi.fn();
    const offFirst = updateReadySnooze.subscribe(first);
    const offSecond = updateReadySnooze.subscribe(second);
    await updateReadySnooze.snooze("1");
    expect(updateReadySnooze.getSnapshot()).toEqual({ version: "1", untilMs: 86_401_000 });
    expect(first).toHaveBeenCalledTimes(1);
    expect(second).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(86_400_000);
    expect(updateReadySnooze.getSnapshot()).toBeNull();
    expect(first).toHaveBeenCalledTimes(2);
    expect(second).toHaveBeenCalledTimes(2);
    offFirst(); offSecond();
  });
});
