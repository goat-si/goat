import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { createMemoryKvBackend, resetHotShellStoreForTests } from "../persistence/hot-shell-store";
import {
  PEN_TRANSPORT_HEALTH_WINDOW_MS,
  PEN_TRANSPORT_STORAGE_KEY,
  freezePenTransportFallbackToGo,
  markPenTransportRustActivated,
  markPenTransportRustHealthy,
  notifyPenTransportAppBackgrounded,
  notifyPenTransportAppForegrounded,
  penTransportLaunch,
  resetPenTransportSwitchForTests,
} from "./penTransportSwitch";

describe("penTransportSwitch", () => {
  afterEach(() => {
    vi.useRealTimers();
    resetHotShellStoreForTests();
    resetPenTransportSwitchForTests();
  });

  it("selects Rust on a clean durable store without writing until a machine open", () => {
    const kv = createMemoryKvBackend();
    const state = penTransportLaunch({ kv, isDurable: () => true });
    expect(state.effectiveBackend).toBe("rust");
    expect(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)).toBeNull();
    expect(state.rolledBack).toBe(false);
  });

  it("fails safe to Go when durable storage is unavailable", () => {
    const kv = createMemoryKvBackend();
    kv.setStringSync(
      PEN_TRANSPORT_STORAGE_KEY,
      JSON.stringify({ v: 1, configured: "rust", pendingActivation: false, crashes: 0, rolledBackAtMs: null }),
    );
    const state = penTransportLaunch({ kv, isDurable: () => false });
    expect(state.active).toBe("go");
    expect(state.effectiveBackend).toBe("go");
    expect(state.fellBackToGo).toBe(true);
  });

  it.each(["go", "rust"])("upgrades a healthy legacy %s launch and persists Rust only at open", (configured) => {
    const kv = createMemoryKvBackend();
    const record = { v: 1, configured, pendingActivation: false, crashes: 0, rolledBackAtMs: null };
    kv.setStringSync(PEN_TRANSPORT_STORAGE_KEY, JSON.stringify(record));
    expect(penTransportLaunch({ kv, isDurable: () => true }).effectiveBackend).toBe("rust");
    expect(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)).toBe(JSON.stringify(record));
    expect(markPenTransportRustActivated()).toBe(true);
    expect(JSON.parse(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)!)).toEqual({
      ...record, configured: "rust", pendingActivation: true,
    });
  });

  it("keeps a prior crash rollback across repeated cold launches", () => {
    const kv = createMemoryKvBackend();
    kv.setStringSync(PEN_TRANSPORT_STORAGE_KEY, JSON.stringify({
      v: 1, configured: "go", pendingActivation: false, crashes: 0, rolledBackAtMs: 123,
    }));
    for (let i = 0; i < 3; i++) {
      expect(penTransportLaunch({ kv, isDurable: () => true }).effectiveBackend).toBe("go");
      expect(markPenTransportRustActivated()).toBe(false);
      resetPenTransportSwitchForTests();
    }
  });

  it.each(["{", "{}", '{"v":2}', '{"v":1,"configured":"rust","crashes":-1}'])(
    "keeps unknown or damaged launch state untouched: %s", (raw) => {
      const kv = createMemoryKvBackend();
      kv.setStringSync(PEN_TRANSPORT_STORAGE_KEY, raw);
      expect(penTransportLaunch({ kv, isDurable: () => true }).effectiveBackend).toBe("go");
      expect(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)).toBe(raw);
    },
  );

  it("avoids starting Rust if the first activation cannot be recorded", () => {
    const kv = createMemoryKvBackend();
    const write = vi.spyOn(kv, "setStringSync").mockImplementation(() => { throw new Error("full"); });
    expect(penTransportLaunch({ kv, isDurable: () => true }).effectiveBackend).toBe("rust");
    expect(markPenTransportRustActivated()).toBe(false);
    write.mockRestore();
    expect(penTransportLaunch().effectiveBackend).toBe("go");
    expect(markPenTransportRustActivated()).toBe(false);
  });

  it("pins a background Rust open across a failed promotion and retries its marker", () => {
    vi.useFakeTimers();
    const kv = createMemoryKvBackend();
    kv.setStringSync(PEN_TRANSPORT_STORAGE_KEY, JSON.stringify({
      v: 1, configured: "rust", pendingActivation: false, crashes: 0, rolledBackAtMs: null,
    }));
    penTransportLaunch({ kv, isDurable: () => true });
    expect(markPenTransportRustActivated(false)).toBe(true);
    const write = vi.spyOn(kv, "setStringSync").mockImplementationOnce(() => { throw new Error("busy"); });
    notifyPenTransportAppForegrounded();
    expect(penTransportLaunch().effectiveBackend).toBe("rust");
    expect(vi.getTimerCount()).toBe(0);
    notifyPenTransportAppForegrounded();
    expect(write).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(1);
    freezePenTransportFallbackToGo();
    expect(penTransportLaunch().effectiveBackend).toBe("rust");
    notifyPenTransportAppBackgrounded();
    expect(JSON.parse(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)!).pendingActivation).toBe(false);
  });

  it("automatically rolls back to Go after 2 unrecovered Rust activations", () => {
    vi.useFakeTimers();
    const kv = createMemoryKvBackend();
    let nowMs = 1_700_000_000_000;
    const deps = { kv, isDurable: () => true, now: () => nowMs };

    penTransportLaunch(deps);

    // Launch 1: Rust activates, then app crashes BEFORE 10s health window.
    resetPenTransportSwitchForTests();
    expect(penTransportLaunch(deps).active).toBe("rust");
    expect(markPenTransportRustActivated()).toBe(true);
    // Simulate crash (reset without clearing health).

    // Launch 2: 1st crash recorded, Rust still allowed to try once more.
    resetPenTransportSwitchForTests();
    const launch2 = penTransportLaunch(deps);
    expect(launch2.active).toBe("rust");
    expect(launch2.rolledBack).toBe(false);
    expect(markPenTransportRustActivated()).toBe(true);
    // Simulate 2nd crash BEFORE 10s health window!

    // Launch 3: 2nd crash triggers automatic rollback back to Go!
    nowMs += 5_000;
    resetPenTransportSwitchForTests();
    const launch3 = penTransportLaunch(deps);
    expect(launch3.active).toBe("go");
    expect(launch3.effectiveBackend).toBe("go");
    expect(launch3.rolledBack).toBe(true);
    expect(launch3.rolledBackAtMs).toBe(nowMs);
  });

  it("clears pendingActivation and resets crash count after surviving 10s health window", () => {
    vi.useFakeTimers();
    const kv = createMemoryKvBackend();
    const deps = { kv, isDurable: () => true };

    penTransportLaunch(deps);

    // Crash #1
    resetPenTransportSwitchForTests();
    penTransportLaunch(deps);
    expect(markPenTransportRustActivated()).toBe(true);

    // Launch 2: survives 10s -> resets crash counter to 0!
    resetPenTransportSwitchForTests();
    expect(penTransportLaunch(deps).active).toBe("rust");
    expect(markPenTransportRustActivated()).toBe(true);
    vi.advanceTimersByTime(PEN_TRANSPORT_HEALTH_WINDOW_MS);

    // Launch 3: crashes once -> should STILL stay on Rust (count is 1, not 2).
    resetPenTransportSwitchForTests();
    expect(penTransportLaunch(deps).active).toBe("rust");
    expect(markPenTransportRustActivated()).toBe(true);

    resetPenTransportSwitchForTests();
    const launch4 = penTransportLaunch(deps);
    expect(launch4.active).toBe("rust");
    expect(launch4.rolledBack).toBe(false);
  });

  it("retries a transient healthy-marker failure once without adding a background wake", () => {
    vi.useFakeTimers();
    const kv = createMemoryKvBackend();
    const deps = { kv, isDurable: () => true };
    penTransportLaunch(deps);
    expect(markPenTransportRustActivated()).toBe(true);
    const write = vi.spyOn(kv, "setStringSync").mockImplementationOnce(() => { throw new Error("busy"); });
    vi.advanceTimersByTime(PEN_TRANSPORT_HEALTH_WINDOW_MS);
    expect(vi.getTimerCount()).toBe(1);
    vi.runOnlyPendingTimers();
    expect(write).toHaveBeenCalledTimes(2);
    expect(JSON.parse(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)!).pendingActivation).toBe(false);
    expect(vi.getTimerCount()).toBe(0);
    resetPenTransportSwitchForTests();
    penTransportLaunch(deps);
    expect(markPenTransportRustActivated()).toBe(true);
    write.mockImplementation(() => { throw new Error("full"); });
    vi.advanceTimersByTime(PEN_TRANSPORT_HEALTH_WINDOW_MS);
    notifyPenTransportAppBackgrounded();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("does not burn crash budget on unlinked builds or idle launches without activation", () => {
    const kv = createMemoryKvBackend();
    const deps = { kv, isDurable: () => true };
    penTransportLaunch(deps);

    // 5 launches that either fall back (unlinked) or never dial Rust.
    for (let i = 0; i < 5; i++) {
      resetPenTransportSwitchForTests();
      const s = penTransportLaunch(deps);
      expect(s.active).toBe("rust");
      if (i % 2 === 0) {
        freezePenTransportFallbackToGo();
        expect(penTransportLaunch(deps).effectiveBackend).toBe("go");
        expect(markPenTransportRustActivated()).toBe(false);
      }
    }

    resetPenTransportSwitchForTests();
    const finalLaunch = penTransportLaunch(deps);
    expect(finalLaunch.active).toBe("rust");
    expect(finalLaunch.rolledBack).toBe(false);
  });

  it("charges background activations only when promoted to foreground, once", () => {
    vi.useFakeTimers();
    const kv = createMemoryKvBackend();
    const deps = { kv, isDurable: () => true };
    penTransportLaunch(deps);
    for (let i = 0; i < 3; i++) {
      resetPenTransportSwitchForTests();
      expect(penTransportLaunch(deps).active).toBe("rust");
      expect(markPenTransportRustActivated(false)).toBe(true);
      expect(vi.getTimerCount()).toBe(0);
    }
    notifyPenTransportAppForegrounded();
    notifyPenTransportAppForegrounded();
    expect(vi.getTimerCount()).toBe(1);
    resetPenTransportSwitchForTests();
    expect(penTransportLaunch(deps).active).toBe("rust");
    expect(markPenTransportRustActivated()).toBe(true);
    resetPenTransportSwitchForTests();
    expect(penTransportLaunch(deps).rolledBack).toBe(true);
  });

  it("clears a failed background health write on resume without waking the suspended app", () => {
    vi.useFakeTimers();
    const kv = createMemoryKvBackend();
    const deps = { kv, isDurable: () => true };
    penTransportLaunch(deps);
    expect(markPenTransportRustActivated()).toBe(true);
    const write = vi.spyOn(kv, "setStringSync").mockImplementationOnce(() => {
      throw new Error("storage locked");
    });
    notifyPenTransportAppBackgrounded();
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(PEN_TRANSPORT_HEALTH_WINDOW_MS * 2);
    expect(write).toHaveBeenCalledTimes(1);
    notifyPenTransportAppForegrounded();
    notifyPenTransportAppForegrounded();
    expect(write).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(0);
    expect(JSON.parse(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)!)).toMatchObject({
      pendingActivation: false,
      crashes: 0,
    });
  });

  it("promotes health cleanly on background transition after activation", () => {
    const kv = createMemoryKvBackend();
    const deps = { kv, isDurable: () => true };
    penTransportLaunch(deps);

    resetPenTransportSwitchForTests();
    penTransportLaunch(deps);
    expect(markPenTransportRustActivated()).toBe(true);
    notifyPenTransportAppBackgrounded();

    // Even if OS jetsams app in background, next launch does NOT count a crash.
    resetPenTransportSwitchForTests();
    expect(penTransportLaunch(deps).active).toBe("rust");
    // Explicit healthy call is idempotent.
    markPenTransportRustHealthy();
  });
});
