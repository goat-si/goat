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
  setPenTransportPreference,
  subscribePenTransportSwitch,
} from "./penTransportSwitch";

describe("penTransportSwitch", () => {
  afterEach(() => {
    vi.useRealTimers();
    resetHotShellStoreForTests();
    resetPenTransportSwitchForTests();
  });

  it("defaults to Go on a clean durable store", () => {
    const kv = createMemoryKvBackend();
    const state = penTransportLaunch({ kv, isDurable: () => true });
    expect(state.active).toBe("go");
    expect(state.effectiveBackend).toBe("go");
    expect(state.configured).toBe("go");
    expect(state.rolledBack).toBe(false);
    expect(state.restartRequired).toBe(false);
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

  it("freezes active backend per launch and marks restartRequired when toggled", () => {
    const kv = createMemoryKvBackend();
    const initial = penTransportLaunch({ kv, isDurable: () => true });
    expect(initial.active).toBe("go");

    const observed: string[] = [];
    const unsub = subscribePenTransportSwitch((s) => observed.push(`${s.configured}:${s.restartRequired}`));
    const afterToggle = setPenTransportPreference("rust");
    unsub();

    expect(afterToggle.active).toBe("go");
    expect(afterToggle.effectiveBackend).toBe("go");
    expect(afterToggle.configured).toBe("rust");
    expect(afterToggle.restartRequired).toBe(true);
    expect(observed).toEqual(["rust:true"]);

    // Next launch activates Rust.
    resetPenTransportSwitchForTests();
    const nextLaunch = penTransportLaunch({ kv, isDurable: () => true });
    expect(nextLaunch.active).toBe("rust");
    expect(nextLaunch.effectiveBackend).toBe("rust");
    expect(nextLaunch.restartRequired).toBe(false);
  });

  it("automatically rolls back to Go after 2 unrecovered Rust activations", () => {
    vi.useFakeTimers();
    const kv = createMemoryKvBackend();
    let nowMs = 1_700_000_000_000;
    const deps = { kv, isDurable: () => true, now: () => nowMs };

    // Opt in to Rust.
    penTransportLaunch(deps);
    setPenTransportPreference("rust");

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
    expect(launch3.configured).toBe("go");
    expect(launch3.rolledBack).toBe(true);
    expect(launch3.rolledBackAtMs).toBe(nowMs);
  });

  it("clears pendingActivation and resets crash count after surviving 10s health window", () => {
    vi.useFakeTimers();
    const kv = createMemoryKvBackend();
    const deps = { kv, isDurable: () => true };

    penTransportLaunch(deps);
    setPenTransportPreference("rust");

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

  it("does not burn crash budget on unlinked builds or idle launches without activation", () => {
    const kv = createMemoryKvBackend();
    const deps = { kv, isDurable: () => true };
    penTransportLaunch(deps);
    setPenTransportPreference("rust");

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
    setPenTransportPreference("rust");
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

  it("promotes health cleanly on background transition after activation", () => {
    const kv = createMemoryKvBackend();
    const deps = { kv, isDurable: () => true };
    penTransportLaunch(deps);
    setPenTransportPreference("rust");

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
