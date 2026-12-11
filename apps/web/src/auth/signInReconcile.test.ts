import { afterEach, describe, expect, it, vi } from "vitest";
import { createSignInReconcileCoordinator } from "./signInReconcile.ts";

afterEach(() => vi.useRealTimers());

describe("sign-in reconciliation", () => {
  it("coalesces focus and visibility for pending entries and detaches listeners", async () => {
    vi.useFakeTimers();
    const win = new EventTarget();
    const doc = Object.assign(new EventTarget(), { visibilityState: "visible" as const });
    const coordinator = createSignInReconcileCoordinator({ window: win, document: doc, setTimeout, clearTimeout });
    const pending = vi.fn();
    const idle = vi.fn();
    const remove = coordinator.register("provider", pending, () => true);
    const removeIdle = coordinator.register("mcpOAuth", idle, () => false);
    win.dispatchEvent(new Event("focus"));
    doc.dispatchEvent(new Event("visibilitychange"));
    await vi.advanceTimersByTimeAsync(150);
    expect(pending).toHaveBeenCalledTimes(1);
    expect(idle).not.toHaveBeenCalled();
    remove(); removeIdle();
    win.dispatchEvent(new Event("focus"));
    expect(vi.getTimerCount()).toBe(0);
  });

  it("forces a requested kind and runs only one follow-up during a flight", async () => {
    vi.useFakeTimers();
    const win = new EventTarget();
    const doc = Object.assign(new EventTarget(), { visibilityState: "visible" as const });
    const coordinator = createSignInReconcileCoordinator({ window: win, document: doc, setTimeout, clearTimeout });
    let finish!: () => void;
    const reconcile = vi.fn().mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
    const remove = coordinator.register("provider", reconcile, () => false);
    coordinator.request("provider");
    await vi.advanceTimersByTimeAsync(150);
    expect(reconcile).toHaveBeenCalledTimes(1);
    coordinator.request("provider"); coordinator.request("provider");
    await vi.advanceTimersByTimeAsync(150);
    expect(reconcile).toHaveBeenCalledTimes(1);
    finish(); await vi.advanceTimersByTimeAsync(0);
    expect(reconcile).toHaveBeenCalledTimes(2);
    remove();
  });
});
