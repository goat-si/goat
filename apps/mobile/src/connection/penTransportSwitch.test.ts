import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { createMemoryKvBackend, resetHotShellStoreForTests, type HotShellKvStore } from "../persistence/hot-shell-store";
import {
  PEN_TRANSPORT_CRASH_LIMIT,
  PEN_TRANSPORT_STORAGE_KEY,
  armPenHintInit,
  notifyPenTransportAppBackgrounded,
  notifyPenTransportAppForegrounded,
  penTransportLaunch,
  resetPenTransportSwitchForTests,
} from "./penTransportSwitch";

const FRESH = { v: 1, configured: "rust", pendingActivation: false, crashes: 0, rolledBackAtMs: null };
const record = (kv: HotShellKvStore) => JSON.parse(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)!) as Record<string, unknown>;
const seed = (kv: HotShellKvStore, value: unknown) => kv.setStringSync(PEN_TRANSPORT_STORAGE_KEY, JSON.stringify(value));
function relaunch(kv: HotShellKvStore, now = 1_000) {
  resetPenTransportSwitchForTests();
  return penTransportLaunch({ kv, isDurable: () => true, now: () => now });
}

/** Mobile Pen L3-A: machine sockets always run on Rust; the record only guards the direct-hint file load. */
describe("penTransportSwitch", () => {
  afterEach(() => {
    resetHotShellStoreForTests();
    resetPenTransportSwitchForTests();
  });

  it("runs Rust and may claim the hint file on a clean store, writing nothing until a claim", () => {
    const kv = createMemoryKvBackend();
    expect(penTransportLaunch({ kv, isDurable: () => true })).toEqual({
      backend: "rust", hintFile: true, hintFileReason: "claim", latchedAtMs: null,
    });
    expect(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)).toBeNull();
  });

  it.each([
    ["a legacy Go preference", { ...FRESH, configured: "go" }],
    ["an older build's socket marker", { ...FRESH, pendingActivation: true, crashes: 1 }],
  ])("runs Rust and claims the file after %s, which is no hint crash", (_name, value) => {
    const kv = createMemoryKvBackend();
    seed(kv, value);
    expect(penTransportLaunch({ kv, isDurable: () => true })).toMatchObject({ backend: "rust", hintFile: true });
    // Nothing counted: the record stays until the next claim rewrites it without the old marker.
    expect(record(kv)).toEqual(value);
    expect(typeof armPenHintInit()).toBe("function");
    expect(record(kv)).toEqual({ ...FRESH, hintInitPending: true });
  });

  it("claims without a marker when durable storage is unavailable", () => {
    const kv = createMemoryKvBackend();
    expect(penTransportLaunch({ kv, isDurable: () => false })).toMatchObject({
      backend: "rust", hintFile: true, hintFileReason: "non-durable", nonDurable: true,
    });
    expect(armPenHintInit()).toBe("non-durable");
    expect(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)).toBeNull();
  });

  it.each(["{", "[]", JSON.stringify({ v: 2 }), JSON.stringify({ ...FRESH, crashes: -1 })])(
    "keeps the file unclaimed and the record untouched when it cannot read the record: %s",
    (raw) => {
      const kv = createMemoryKvBackend();
      kv.setStringSync(PEN_TRANSPORT_STORAGE_KEY, raw);
      expect(penTransportLaunch({ kv, isDurable: () => true })).toMatchObject({
        backend: "rust", hintFile: false, hintFileReason: "damaged",
      });
      expect(armPenHintInit()).toBe("failed");
      expect(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)).toBe(raw);
    },
  );

  it("keeps the file unclaimed when storage throws", () => {
    const kv = createMemoryKvBackend();
    expect(penTransportLaunch({ kv, isDurable: () => { throw new Error("busy"); } })).toMatchObject({
      backend: "rust", hintFile: false, hintFileReason: "storage",
    });
  });

  it("clears the marker and ends the crash streak once the load completed", () => {
    const kv = createMemoryKvBackend();
    seed(kv, { ...FRESH, hintInitPending: true });
    expect(relaunch(kv)).toMatchObject({ hintFile: true });
    expect(record(kv)).toEqual({ ...FRESH, crashes: 1 });
    const loaded = armPenHintInit();
    expect(record(kv)).toEqual({ ...FRESH, hintInitPending: true, crashes: 1 });
    if (typeof loaded !== "function") throw new Error("expected a disarm");
    loaded();
    expect(record(kv)).toEqual(FRESH);
  });

  it("latches the hint file off after two interrupted loads: memory-only hints, never Go", () => {
    const kv = createMemoryKvBackend();
    for (let launch = 0; launch < PEN_TRANSPORT_CRASH_LIMIT; launch++) {
      expect(relaunch(kv)).toMatchObject({ backend: "rust", hintFile: true });
      expect(typeof armPenHintInit()).toBe("function");
      // The runtime dies before the load completes.
    }
    const latched = relaunch(kv, 4_242);
    expect(latched).toEqual({ backend: "rust", hintFile: false, hintFileReason: "latched", latchedAtMs: 4_242 });
    // configured "go" keeps the latch readable by an older build after a downgrade.
    expect(record(kv)).toMatchObject({ configured: "go", rolledBackAtMs: 4_242, pendingActivation: false });
    expect(armPenHintInit()).toBe("failed");
    for (let i = 0; i < 3; i++) expect(relaunch(kv)).toMatchObject({ hintFile: false, hintFileReason: "latched" });
  });

  it("honors a latch an older build recorded", () => {
    const kv = createMemoryKvBackend();
    seed(kv, { ...FRESH, configured: "go", rolledBackAtMs: 123 });
    expect(relaunch(kv)).toEqual({ backend: "rust", hintFile: false, hintFileReason: "latched", latchedAtMs: 123 });
  });

  it("refuses the claim when the marker cannot be written, so a crash cannot go uncounted", () => {
    const kv = createMemoryKvBackend();
    penTransportLaunch({ kv, isDurable: () => true });
    vi.spyOn(kv, "setStringSync").mockImplementation(() => { throw new Error("busy"); });
    expect(armPenHintInit()).toBe("failed");
  });

  it("retries a refused marker clear on the next lifecycle edge", () => {
    const kv = createMemoryKvBackend();
    penTransportLaunch({ kv, isDurable: () => true });
    const loaded = armPenHintInit();
    if (typeof loaded !== "function") throw new Error("expected a disarm");
    const refuse = vi.spyOn(kv, "setStringSync").mockImplementation(() => { throw new Error("busy"); });
    loaded();
    expect(record(kv)).toMatchObject({ hintInitPending: true });
    refuse.mockRestore();
    notifyPenTransportAppBackgrounded();
    expect(record(kv)).toEqual(FRESH);
    notifyPenTransportAppForegrounded();
    expect(record(kv)).toEqual(FRESH);
  });
});
