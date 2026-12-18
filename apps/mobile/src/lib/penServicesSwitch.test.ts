import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { createMemoryKvBackend, resetHotShellStoreForTests, type HotShellKvStore } from "../persistence/hot-shell-store";
import {
  PEN_SERVICES_CRASH_LIMIT,
  PEN_SERVICES_HEALTH_WINDOW_MS,
  PEN_SERVICES_STORAGE_KEY,
  PEN_SERVICE_GROUPS,
  beginPenServiceOperation,
  penServicesCounters,
  penServicesLaunch,
  resetPenServicesSwitchForTests,
  retirePenServicesForReload,
  setPenServiceConfigured,
  settlePenServiceOperation,
  subscribePenServicesCounters,
  isPenServiceActivationCurrent,
  isPenServicesReloading,
  subscribePenServiceLifecycle,
  type PenServiceGroup,
  type PenServiceLifecycleEvent,
  type PenServicesDependencies,
  type PenServicesNative,
} from "./penServicesSwitch";

const DEFAULT_ENTRY = { configured: "fallback", pending: false, crashes: 0, latchedAtMs: null, activation: 0 };
const RUST = { ...DEFAULT_ENTRY, configured: "rust" };
const NO_FALLBACK = { latched: 0, "native-missing": 0, storage: 0, background: 0, reloading: 0, exhausted: 0 };

interface Harness {
  readonly kv: HotShellKvStore;
  foreground: boolean;
  nowMs: number;
  appState: ((state: string) => void) | null;
  readonly native: Record<string, { version?: () => unknown } | undefined>;
  readonly deps: Partial<PenServicesDependencies>;
}

function harness(kv: HotShellKvStore = createMemoryKvBackend()): Harness {
  const h = {
    kv,
    foreground: true,
    nowMs: 1_700_000_000_000,
    appState: null,
    native: {
      Pairing: { version: () => 1 },
      HttpMedia: { version: () => 1 },
      Sleep: { version: () => 1 },
      Outbox: { version: () => 1 },
    },
  } as Omit<Harness, "deps"> as Harness;
  (h as { deps: Harness["deps"] }).deps = {
    kv,
    isDurable: () => true,
    now: () => h.nowMs,
    isForeground: () => h.foreground,
    subscribeAppState: (listener) => {
      h.appState = listener;
      return { remove: () => { h.appState = null; } };
    },
    native: () => h.native as PenServicesNative,
  };
  return h;
}

function stored(kv: HotShellKvStore): { v: number; groups: Record<string, Record<string, unknown>> } {
  return JSON.parse(kv.getStringSync(PEN_SERVICES_STORAGE_KEY)!);
}

function seed(kv: HotShellKvStore, groups: Record<string, unknown>): void {
  kv.setStringSync(PEN_SERVICES_STORAGE_KEY, JSON.stringify({ v: 1, groups }));
}

function relaunch(h: Harness) {
  resetPenServicesSwitchForTests();
  return penServicesLaunch(h.deps);
}

/** Fail the next `times` writes, then write through. */
function withWriteFailures(h: Harness, times: number) {
  const real = h.kv.setStringSync.bind(h.kv);
  let left = times;
  return vi.spyOn(h.kv, "setStringSync").mockImplementation((key, value) => {
    if (left > 0) {
      left -= 1;
      throw new Error("busy");
    }
    real(key, value);
  });
}

describe("penServicesSwitch", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    resetHotShellStoreForTests();
    resetPenServicesSwitchForTests();
  });

  it("runs the required groups on Rust and the outbox on its fallback, writing nothing (L3-A)", () => {
    const h = harness();
    const launch = penServicesLaunch(h.deps);
    expect(PEN_SERVICE_GROUPS).toEqual(["pairing", "httpMedia", "sleep", "outbox"]);
    for (const group of ["pairing", "httpMedia", "sleep"] as const) {
      expect(launch[group]).toEqual({ backend: "rust", reason: "required", configured: true, latchedAtMs: null });
      expect(beginPenServiceOperation(group)).toMatchObject({ backend: "rust", activationId: 1, reason: "active" });
    }
    expect(launch.outbox).toEqual({ backend: "disabled", reason: "default", configured: false, latchedAtMs: null });
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "disabled", activationId: null });
    // A required group keeps no marker, crash count or latch: nothing is written.
    expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBeNull();
    expect(penServicesCounters().outbox).toEqual({
      eligible: 0, actual: 0, fallback: 0, fallbackBy: NO_FALLBACK,
      success: 0, failure: 0, fatal: 0, stale: 0, storageFailures: 0,
    });
    expect(penServicesCounters().pairing).toMatchObject({ eligible: 1, actual: 1, fallback: 0 });
  });

  it("selects Rust for the outbox only when configured, durable and present in the native binary", () => {
    const h = harness();
    penServicesLaunch(h.deps);
    expect(setPenServiceConfigured("pairing", "rust")).toBe(false);
    expect(setPenServiceConfigured("outbox", "rust")).toBe(true);
    expect(relaunch(h).outbox).toMatchObject({ backend: "rust", reason: "configured", configured: true });
    h.native.Outbox = { version: () => 0 };
    expect(relaunch(h).outbox).toMatchObject({ backend: "disabled", reason: "native-missing", configured: true });
    expect(stored(h.kv).groups).toEqual({ outbox: RUST });
  });

  it.each([
    ["no module", (h: Harness) => { for (const key of Object.keys(h.native)) delete h.native[key]; }],
    ["no class", (h: Harness) => { delete h.native.Pairing; delete h.native.Outbox; }],
    ["no version()", (h: Harness) => { h.native.Pairing = {}; h.native.Outbox = {}; }],
    ["a throwing version()", (h: Harness) => {
      for (const key of ["Pairing", "Outbox"]) h.native[key] = { version: () => { throw new Error("gone"); } };
    }],
    ["a string version", (h: Harness) => { h.native.Pairing = { version: () => "1" }; h.native.Outbox = { version: () => "1" }; }],
    ["a fractional version", (h: Harness) => { h.native.Pairing = { version: () => 1.5 }; h.native.Outbox = { version: () => 1.5 }; }],
  ])("serves nothing (fail closed) for a group whose binary has %s, and counts its demand", (_name, mutate) => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    mutate(h);
    const launch = penServicesLaunch(h.deps);
    for (const group of ["pairing", "outbox"] as const) {
      expect(launch[group]).toMatchObject({ backend: "disabled", reason: "native-missing" });
      expect(beginPenServiceOperation(group)).toMatchObject({ backend: "disabled", reason: "native-missing" });
      expect(penServicesCounters()[group]).toMatchObject({
        eligible: 1, actual: 0, fallback: 1, fallbackBy: { ...NO_FALLBACK, "native-missing": 1 },
      });
    }
  });

  it("fails closed without durable storage", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    const launch = penServicesLaunch({ ...h.deps, isDurable: () => false });
    expect(launch.outbox).toMatchObject({ backend: "disabled", reason: "non-durable" });
    expect(beginPenServiceOperation("outbox").backend).toBe("disabled");
    // A required group needs no storage.
    expect(launch.pairing).toMatchObject({ backend: "rust", reason: "required" });
    expect(stored(h.kv).groups.outbox).toEqual(RUST);
  });

  it.each(["{", "[]", "null", '"x"', '{"v":2,"groups":{}}', '{"v":1}', '{"v":1,"groups":[]}'])(
    "keeps the outbox off, runs the required groups and never writes damaged or newer state: %s", (raw) => {
      const h = harness();
      h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, raw);
      const launch = penServicesLaunch(h.deps);
      expect(launch.outbox.reason).toBe("damaged");
      for (const group of ["pairing", "httpMedia", "sleep"] as const) expect(launch[group].reason).toBe("required");
      const ticket = beginPenServiceOperation("outbox");
      expect(ticket.backend).toBe("disabled");
      expect(settlePenServiceOperation(beginPenServiceOperation("pairing"), "fatal")).toBe("processed");
      expect(settlePenServiceOperation(ticket, "fatal")).toBe("processed");
      h.appState?.("background");
      h.appState?.("active");
      expect(retirePenServicesForReload().durable).toBe(true);
      expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBe(raw);
    },
  );

  it.each([
    { ...RUST, crashes: -1 },
    { ...RUST, crashes: 2 ** 53 },
    { ...RUST, pending: "no" },
    { ...RUST, configured: "maybe" },
    { ...RUST, activation: 1.5 },
    { ...RUST, activation: -1 },
    { ...RUST, latchedAtMs: "x" },
    [RUST],
    "rust",
  ])("isolates a malformed group entry to its own group: %j", (entry) => {
    const h = harness();
    seed(h.kv, { outbox: entry, httpMedia: RUST, voice: { future: true } });
    const launch = penServicesLaunch(h.deps);
    expect(launch.outbox).toMatchObject({ backend: "disabled", reason: "damaged" });
    expect(launch.httpMedia).toMatchObject({ backend: "rust", reason: "required" });
    expect(beginPenServiceOperation("httpMedia").backend).toBe("rust");
    const after = stored(h.kv);
    expect(after.groups.outbox).toEqual(entry);
    expect(after.groups.voice).toEqual({ future: true });
    // A required group's old entry is kept as it was: Rust activations no longer write markers.
    expect(after.groups.httpMedia).toEqual(RUST);
  });

  it.each(["voice", "__proto__", "constructor", "toString", "hasOwnProperty"])(
    "returns a disabled ticket for the unknown group %s without touching state", (name) => {
      const h = harness();
      penServicesLaunch(h.deps);
      const ticket = beginPenServiceOperation(name as PenServiceGroup);
      expect(ticket).toMatchObject({ backend: "disabled", activationId: null, reason: "unknown-group" });
      expect(settlePenServiceOperation(ticket, "fatal")).toBe("processed");
      expect(setPenServiceConfigured(name as PenServiceGroup, "rust")).toBe(false);
      expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBeNull();
      expect(Object.keys(penServicesCounters())).toEqual([...PEN_SERVICE_GROUPS]);
    },
  );

  it("ignores an inherited entry name in the stored record", () => {
    const h = harness();
    h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, '{"v":1,"groups":{"__proto__":{"configured":"rust"}}}');
    expect(penServicesLaunch(h.deps).outbox).toMatchObject({ backend: "disabled", reason: "default" });
  });

  it("refuses to activate Rust in the background and activates on the next foreground use", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    h.foreground = false;
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "disabled", activationId: null, reason: "background" });
    expect(stored(h.kv).groups.outbox).toEqual(RUST);
    h.foreground = true;
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "rust", activationId: 1, reason: "active" });
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: true, activation: 1 });
    expect(penServicesCounters().outbox).toMatchObject({
      eligible: 2, actual: 1, fallback: 1, fallbackBy: { ...NO_FALLBACK, background: 1 },
    });
  });

  it("serves the fallback when the activation marker cannot be written, then retries", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    withWriteFailures(h, 1);
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "disabled", reason: "storage" });
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "rust", activationId: 1 });
    expect(penServicesCounters().outbox).toMatchObject({ storageFailures: 1, fallbackBy: { ...NO_FALLBACK, storage: 1 } });
  });

  it("latches the outbox after repeated unconfirmed activations and never a required group", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST, httpMedia: { ...RUST, latchedAtMs: 3 } });
    penServicesLaunch(h.deps);
    for (let launch = 0; launch < PEN_SERVICES_CRASH_LIMIT; launch++) {
      expect(beginPenServiceOperation("outbox").backend).toBe("rust");
      expect(beginPenServiceOperation("httpMedia").backend).toBe("rust");
      // The runtime dies: no health, background or reload signal reaches the switch.
      h.nowMs += 1_000;
      relaunch(h);
    }
    const launch = penServicesLaunch(h.deps);
    expect(launch.outbox).toMatchObject({ backend: "disabled", reason: "latched", latchedAtMs: h.nowMs, configured: true });
    expect(launch.httpMedia).toMatchObject({ backend: "rust", reason: "required", latchedAtMs: null });
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, crashes: 2, latchedAtMs: h.nowMs });
    expect(stored(h.kv).groups.httpMedia).toEqual({ ...RUST, latchedAtMs: 3 });
    expect(beginPenServiceOperation("outbox").backend).toBe("disabled");
    expect(beginPenServiceOperation("httpMedia").backend).toBe("rust");
    expect(penServicesCounters().outbox).toMatchObject({ eligible: 1, fallbackBy: { ...NO_FALLBACK, latched: 1 } });
    for (let i = 0; i < 3; i++) expect(relaunch(h).outbox.reason).toBe("latched");
    expect(setPenServiceConfigured("outbox", "rust")).toBe(true);
    expect(relaunch(h).outbox.reason).toBe("latched");
  });

  it("retries a launch latch that storage refused", () => {
    const h = harness();
    seed(h.kv, { outbox: { ...RUST, pending: true, crashes: PEN_SERVICES_CRASH_LIMIT - 1 } });
    withWriteFailures(h, 1);
    expect(penServicesLaunch(h.deps).outbox).toMatchObject({ backend: "disabled", reason: "latched" });
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: true, latchedAtMs: null });
    beginPenServiceOperation("outbox");
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, latchedAtMs: h.nowMs });
  });

  it("counts a latched outbox as eligible fallback demand and ignores latches older builds left on required groups", () => {
    const h = harness();
    seed(h.kv, {
      pairing: { ...RUST, latchedAtMs: 5 },
      httpMedia: { ...RUST, latchedAtMs: 5 },
      sleep: { ...RUST, latchedAtMs: 5 },
      outbox: { ...RUST, latchedAtMs: 5 },
    });
    penServicesLaunch(h.deps);
    for (const group of PEN_SERVICE_GROUPS) beginPenServiceOperation(group);
    expect(penServicesCounters().outbox).toMatchObject({ eligible: 1, actual: 0, fallback: 1 });
    for (const group of ["pairing", "httpMedia", "sleep"] as const) {
      expect(penServicesCounters()[group]).toMatchObject({ eligible: 1, actual: 1, fallback: 0 });
    }
  });

  it("clears the crash count only after the health window", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { outbox: { ...RUST, pending: true, activation: 4 } });
    expect(penServicesLaunch(h.deps).outbox.backend).toBe("rust");
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, crashes: 1, activation: 4 });
    expect(beginPenServiceOperation("outbox").activationId).toBe(5);
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS - 1);
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: true, crashes: 1 });
    vi.advanceTimersByTime(1);
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, crashes: 0, activation: 5 });
  });

  it("keeps the required groups' old entries untouched when the outbox writes", () => {
    vi.useFakeTimers();
    const h = harness();
    const old = { ...RUST, pending: true, activation: 7 };
    seed(h.kv, { outbox: RUST, httpMedia: old });
    penServicesLaunch(h.deps);
    beginPenServiceOperation("outbox");
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS / 2);
    beginPenServiceOperation("httpMedia");
    expect(setPenServiceConfigured("sleep", "rust")).toBe(false);
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS / 2);
    const after = stored(h.kv).groups;
    expect(after.outbox).toMatchObject({ pending: false, activation: 1 });
    expect(after.httpMedia).toEqual(old);
    expect(after.sleep).toBeUndefined();
  });

  it("retires activations on background (N1): late results are stale and IDs never repeat", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { outbox: RUST, sleep: RUST });
    penServicesLaunch(h.deps);
    const first = beginPenServiceOperation("outbox");
    const second = beginPenServiceOperation("outbox");
    const sleep = beginPenServiceOperation("sleep");
    expect(first.activationId).toBe(1);
    expect(second.activationId).toBe(1);
    expect(second.id).not.toBe(first.id);
    expect(settlePenServiceOperation(first, "ok")).toBe("processed");
    h.foreground = false;
    h.appState?.("background");
    // OS suspension is not a crash: the marker clears and no timer survives.
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, crashes: 0, activation: 1 });
    expect(vi.getTimerCount()).toBe(0);
    expect(settlePenServiceOperation(second, "ok")).toBe("stale");
    expect(settlePenServiceOperation(sleep, "error")).toBe("stale");
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "disabled", reason: "background" });
    h.foreground = true;
    h.appState?.("active");
    const third = beginPenServiceOperation("outbox");
    expect(third.activationId).toBe(2);
    expect(settlePenServiceOperation(third, "error")).toBe("processed");
    expect(penServicesCounters().outbox).toMatchObject({
      eligible: 4, actual: 3, fallback: 1, success: 1, failure: 1, stale: 1,
    });
    expect(penServicesCounters().sleep).toMatchObject({ eligible: 1, actual: 1, stale: 1, failure: 0 });
  });

  it("never lets a retired activation's fatal result or timer touch the next activation", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    const old = beginPenServiceOperation("outbox");
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS - 10);
    h.appState?.("background");
    h.appState?.("active");
    const fresh = beginPenServiceOperation("outbox");
    expect(fresh.activationId).toBe(2);
    expect(settlePenServiceOperation(old, "fatal")).toBe("stale");
    vi.advanceTimersByTime(10);
    // Activation 2 is still pending: only its own window may clear it.
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: true, activation: 2, latchedAtMs: null });
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "rust", activationId: 2 });
    expect(penServicesCounters().outbox).toMatchObject({ fatal: 0, stale: 1 });
  });

  it("keeps the activation through a transient inactive state", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("outbox");
    h.foreground = false;
    h.appState?.("inactive");
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "rust", activationId: 1 });
    expect(settlePenServiceOperation(ticket, "ok")).toBe("processed");
  });

  it("settles each ticket at most once and rejects tickets it did not issue", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    const rust = beginPenServiceOperation("outbox");
    h.native.HttpMedia = undefined;
    const go = beginPenServiceOperation("sleep");
    h.foreground = false;
    const off = beginPenServiceOperation("pairing");
    h.foreground = true;
    expect(Object.isFrozen(rust)).toBe(true);
    expect(settlePenServiceOperation({ ...rust }, "fatal")).toBe("duplicate");
    expect(settlePenServiceOperation(rust, "ok")).toBe("processed");
    expect(settlePenServiceOperation(rust, "ok")).toBe("duplicate");
    expect(settlePenServiceOperation(rust, "fatal")).toBe("duplicate");
    expect(settlePenServiceOperation(go, "ok")).toBe("processed");
    expect(settlePenServiceOperation(go, "ok")).toBe("duplicate");
    // A required group runs in the background too.
    expect(off).toMatchObject({ backend: "rust", activationId: 1 });
    expect(settlePenServiceOperation(off, "ok")).toBe("processed");
    expect(beginPenServiceOperation("outbox").backend).toBe("rust");
    expect(penServicesCounters().outbox).toMatchObject({ actual: 2, success: 1, failure: 0, fatal: 0 });
    expect(penServicesCounters().sleep).toMatchObject({ eligible: 1, actual: 1, success: 1 });
  });

  it("latches the outbox on a fatal result of its current activation only", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    const outbox = beginPenServiceOperation("outbox");
    const sibling = beginPenServiceOperation("outbox");
    const media = beginPenServiceOperation("httpMedia");
    h.nowMs += 5;
    expect(settlePenServiceOperation(outbox, "fatal")).toBe("processed");
    expect(settlePenServiceOperation(sibling, "ok")).toBe("stale");
    expect(settlePenServiceOperation(media, "ok")).toBe("processed");
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "disabled", reason: "latched" });
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, latchedAtMs: h.nowMs });
    expect(penServicesCounters().outbox).toMatchObject({ fatal: 1, stale: 1, fallbackBy: { ...NO_FALLBACK, latched: 1 } });
    expect(relaunch(h).outbox).toMatchObject({ backend: "disabled", reason: "latched" });
  });

  it("retires a required group's activation on a fatal result without latching it (no fallback to latch to)", () => {
    const h = harness();
    penServicesLaunch(h.deps);
    const events: PenServiceLifecycleEvent[] = [];
    subscribePenServiceLifecycle((event) => events.push(event));
    const media = beginPenServiceOperation("httpMedia");
    const sibling = beginPenServiceOperation("httpMedia");
    expect(settlePenServiceOperation(media, "fatal")).toBe("processed");
    expect(events).toEqual([{ kind: "retired", group: "httpMedia", activationId: 1, reason: "fatal" }]);
    expect(isPenServiceActivationCurrent("httpMedia", 1)).toBe(false);
    expect(settlePenServiceOperation(sibling, "ok")).toBe("stale");
    expect(beginPenServiceOperation("httpMedia")).toMatchObject({ backend: "rust", activationId: 2, reason: "active" });
    expect(penServicesCounters().httpMedia).toMatchObject({ fatal: 1, stale: 1, fallback: 0 });
    expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBeNull();
    expect(relaunch(h).httpMedia).toMatchObject({ backend: "rust", reason: "required" });
  });

  it("refuses a required group during a reload and serves it again after a restore", () => {
    const h = harness();
    penServicesLaunch(h.deps);
    const before = beginPenServiceOperation("sleep");
    const { restore } = retirePenServicesForReload();
    expect(settlePenServiceOperation(before, "ok")).toBe("stale");
    expect(beginPenServiceOperation("sleep")).toMatchObject({ backend: "disabled", reason: "reloading" });
    expect(penServicesCounters().sleep).toMatchObject({ fallbackBy: { ...NO_FALLBACK, reloading: 1 } });
    restore();
    expect(beginPenServiceOperation("sleep")).toMatchObject({ backend: "rust", activationId: 2 });
  });

  it("retires a required group's activation on background and starts a new one in the background", () => {
    const h = harness();
    penServicesLaunch(h.deps);
    const first = beginPenServiceOperation("pairing");
    h.foreground = false;
    h.appState?.("background");
    expect(settlePenServiceOperation(first, "ok")).toBe("stale");
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "rust", activationId: 2 });
    expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBeNull();
  });

  it("enforces a fatal latch at once when storage refuses it and retries it before anything else", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("outbox");
    withWriteFailures(h, 2);
    expect(settlePenServiceOperation(ticket, "fatal")).toBe("processed");
    expect(beginPenServiceOperation("outbox").reason).toBe("latched");
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: true, latchedAtMs: null });
    expect(penServicesCounters().outbox.storageFailures).toBe(2);
    h.appState?.("active");
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, latchedAtMs: h.nowMs });
    expect(relaunch(h).outbox.reason).toBe("latched");
  });

  it("retries a background marker clear on the next lifecycle event, guarded by its activation", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    beginPenServiceOperation("outbox");
    // Retirement tries the clear, then the same event retries it once more.
    withWriteFailures(h, 2);
    h.appState?.("background");
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: true, activation: 1 });
    h.appState?.("active");
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, activation: 1 });
  });

  it("drops an owed clear once a newer activation owns the marker", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    beginPenServiceOperation("outbox");
    withWriteFailures(h, 1);
    h.appState?.("background");
    h.foreground = true;
    // The next activation's write lands first and supersedes the owed clear of activation 1.
    const fresh = beginPenServiceOperation("outbox");
    expect(fresh.activationId).toBe(2);
    h.appState?.("active");
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: true, activation: 2 });
  });

  it("refuses an exhausted activation counter instead of wrapping", () => {
    const h = harness();
    seed(h.kv, { outbox: { ...RUST, activation: Number.MAX_SAFE_INTEGER } });
    penServicesLaunch(h.deps);
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "disabled", reason: "exhausted" });
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, activation: Number.MAX_SAFE_INTEGER });
  });

  it("continues activation IDs across launches and never below an earlier issue", () => {
    const h = harness();
    seed(h.kv, { outbox: { ...RUST, activation: 41 } });
    penServicesLaunch(h.deps);
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "rust", activationId: 42 });
    h.appState?.("background");
    seed(h.kv, { outbox: { ...RUST, activation: 7 } });
    h.appState?.("active");
    expect(beginPenServiceOperation("outbox").activationId).toBe(43);
    h.appState?.("background");
    expect(relaunch(h).outbox.backend).toBe("rust");
    expect(beginPenServiceOperation("outbox").activationId).toBe(44);
  });

  it("retires before an intentional reload so the reload costs no crash budget", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("outbox");
    for (let reload = 0; reload < PEN_SERVICES_CRASH_LIMIT + 1; reload++) {
      const retirement = retirePenServicesForReload();
      expect(retirement.durable).toBe(true);
      expect(vi.getTimerCount()).toBe(0);
      expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "disabled", reason: "reloading" });
      // The reload happens: a new runtime starts.
      expect(relaunch(h).outbox).toMatchObject({ backend: "rust", reason: "configured" });
      expect(beginPenServiceOperation("outbox").backend).toBe("rust");
    }
    expect(stored(h.kv).groups.outbox).toMatchObject({ crashes: 0, latchedAtMs: null });
    expect(settlePenServiceOperation(ticket, "ok")).toBe("stale");
  });

  it("restores admission when a reload does not happen", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    const before = beginPenServiceOperation("outbox");
    const retirement = retirePenServicesForReload();
    expect(settlePenServiceOperation(before, "ok")).toBe("stale");
    retirement.restore();
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "rust", activationId: 2 });
  });

  it.each([
    ["an unsaved marker clear", (h: Harness) => {
      beginPenServiceOperation("outbox");
      withWriteFailures(h, 2);
    }],
    ["an unpersisted fatal latch", (h: Harness) => {
      const ticket = beginPenServiceOperation("outbox");
      withWriteFailures(h, 2);
      settlePenServiceOperation(ticket, "fatal");
    }],
  ])("reports a reload retirement as not durable with %s", (_name, arrange) => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    arrange(h);
    const retirement = retirePenServicesForReload();
    expect(retirement.durable).toBe(false);
    retirement.restore();
    // Storage is back: the owed write lands on the next lifecycle event.
    h.appState?.("active");
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false });
    expect(retirePenServicesForReload().durable).toBe(true);
  });

  it("reports a reload retirement as not durable while the outbox marker clear is still owed", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    beginPenServiceOperation("outbox");
    beginPenServiceOperation("httpMedia");
    // The outbox clear and its retry fail; the required groups owe nothing.
    withWriteFailures(h, 2);
    expect(retirePenServicesForReload().durable).toBe(false);
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: true });
  });

  it("applies a configuration change on the next launch only", () => {
    const h = harness();
    penServicesLaunch(h.deps);
    expect(setPenServiceConfigured("outbox", "rust")).toBe(true);
    expect(beginPenServiceOperation("outbox").backend).toBe("disabled");
    expect(relaunch(h).outbox.backend).toBe("rust");
    expect(setPenServiceConfigured("outbox", "fallback")).toBe(true);
    expect(beginPenServiceOperation("outbox").backend).toBe("rust");
    expect(relaunch(h).outbox).toMatchObject({ backend: "disabled", reason: "default" });
  });

  it("replaces unreadable state on an explicit configuration but never a newer version", () => {
    const h = harness();
    h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, "{");
    penServicesLaunch(h.deps);
    expect(setPenServiceConfigured("outbox", "rust")).toBe(true);
    expect(stored(h.kv)).toEqual({ v: 1, groups: { outbox: RUST } });
    seed(h.kv, { outbox: "broken", sleep: RUST });
    expect(setPenServiceConfigured("outbox", "rust")).toBe(true);
    expect(stored(h.kv).groups).toEqual({ outbox: RUST, sleep: RUST });
    const newer = '{"v":2,"groups":{}}';
    h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, newer);
    expect(setPenServiceConfigured("outbox", "rust")).toBe(false);
    expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBe(newer);
  });

  it("reports counter changes to subscribers and isolates a throwing subscriber", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    const thrown: unknown[] = [];
    penServicesLaunch({ ...h.deps, reportError: (error) => thrown.push(error) });
    const seen: Array<[string, number, number]> = [];
    const stopBad = subscribePenServicesCounters(() => { throw new Error("listener"); });
    const stop = subscribePenServicesCounters((group, counters) => seen.push([group, counters.actual, counters.success]));
    settlePenServiceOperation(beginPenServiceOperation("outbox"), "ok");
    stop();
    beginPenServiceOperation("outbox");
    stopBad();
    beginPenServiceOperation("outbox");
    expect(seen).toEqual([["outbox", 1, 0], ["outbox", 1, 1]]);
    expect(thrown).toHaveLength(3);
  });

  it.each(['{"v":2,"groups":{}}', JSON.stringify({ v: 1, groups: { sleep: { ...RUST, activation: 3 } } })])(
    "fails closed when the store cannot be read, whatever a second read would return: %s", (raw) => {
      const h = harness();
      h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, raw);
      const read = vi.spyOn(h.kv, "getStringSync");
      read.mockImplementationOnce(() => { throw new Error("io"); });
      expect(penServicesLaunch(h.deps).outbox).toMatchObject({ backend: "disabled", reason: "storage" });
      // Two failed reads in a row: the setter must neither guess a version nor replace the record.
      read.mockImplementationOnce(() => { throw new Error("io"); }).mockImplementationOnce(() => { throw new Error("io"); });
      expect(setPenServiceConfigured("outbox", "rust")).toBe(false);
      read.mockRestore();
      expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBe(raw);
    },
  );

  it("refuses to replace a record of unknown version or shape on configuration", () => {
    const h = harness();
    penServicesLaunch(h.deps);
    for (const raw of ['{"groups":{}}', '{"v":"1","groups":{}}']) {
      h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, raw);
      expect(setPenServiceConfigured("outbox", "rust")).toBe(false);
      expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBe(raw);
    }
  });

  it("keeps an owed fatal latch when a preference write lands first", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("outbox");
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS);
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, crashes: 0 });
    // The fatal write and the setter's own flush fail; the setter's write succeeds and must carry the latch.
    withWriteFailures(h, 2);
    expect(settlePenServiceOperation(ticket, "fatal")).toBe("processed");
    expect(setPenServiceConfigured("outbox", "rust")).toBe(true);
    expect(stored(h.kv).groups.outbox).toMatchObject({ configured: "rust", latchedAtMs: h.nowMs });
    expect(relaunch(h).outbox).toMatchObject({ backend: "disabled", reason: "latched" });
  });

  it("carries an owed fatal latch in a required group's begin, which writes nothing", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("outbox");
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS);
    withWriteFailures(h, 1);
    expect(settlePenServiceOperation(ticket, "fatal")).toBe("processed");
    expect(beginPenServiceOperation("httpMedia").backend).toBe("rust");
    // Still owed (nothing wrote), and enforced in memory; the next outbox begin flushes it.
    expect(stored(h.kv).groups.outbox).toMatchObject({ latchedAtMs: null });
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "disabled", reason: "latched" });
    expect(stored(h.kv).groups.outbox).toMatchObject({ latchedAtMs: h.nowMs, pending: false });
    expect(relaunch(h).outbox).toMatchObject({ backend: "disabled", reason: "latched" });
  });

  it("issues a Rust ticket with its activation even when a subscriber latches the group meanwhile", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    const first = beginPenServiceOperation("outbox");
    let fired = false;
    subscribePenServicesCounters(() => {
      if (fired) return;
      fired = true;
      settlePenServiceOperation(first, "fatal");
    });
    const second = beginPenServiceOperation("outbox");
    expect(fired).toBe(true);
    expect(second).toMatchObject({ backend: "rust", activationId: 1 });
    expect(settlePenServiceOperation(second, "ok")).toBe("stale");
    expect(beginPenServiceOperation("outbox")).toMatchObject({ backend: "disabled", reason: "latched" });
  });

  it("keeps a passed health window when retirement retries the clear", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { outbox: { ...RUST, pending: true } });
    penServicesLaunch(h.deps);
    expect(stored(h.kv).groups.outbox).toMatchObject({ crashes: 1 });
    beginPenServiceOperation("outbox");
    withWriteFailures(h, 2);
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS + 1_000);
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: true, crashes: 1 });
    h.appState?.("background");
    expect(stored(h.kv).groups.outbox).toMatchObject({ pending: false, crashes: 0 });
  });

  it("counts no demand while storage is not durable", () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch({ ...h.deps, isDurable: () => false });
    beginPenServiceOperation("outbox");
    expect(penServicesCounters().outbox).toMatchObject({ eligible: 0, actual: 0, fallback: 0 });
  });

  it("caps the crash count instead of storing an unsafe integer", () => {
    const h = harness();
    seed(h.kv, { outbox: { ...RUST, pending: true, crashes: Number.MAX_SAFE_INTEGER } });
    expect(penServicesLaunch(h.deps).outbox.reason).toBe("latched");
    expect(stored(h.kv).groups.outbox).toMatchObject({ crashes: Number.MAX_SAFE_INTEGER, pending: false });
    expect(relaunch(h).outbox.reason).toBe("latched");
  });

  it("decides once per JS runtime and survives module re-evaluation", async () => {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    const first = penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("outbox");
    vi.resetModules();
    const again = await import("./penServicesSwitch");
    expect(again.penServicesLaunch({ ...h.deps, isDurable: () => false })).toBe(first);
    expect(again.beginPenServiceOperation("outbox").activationId).toBe(1);
    expect(again.settlePenServiceOperation(ticket, "ok")).toBe("processed");
  });
});

describe("penServicesSwitch lifecycle (L2-A-wire)", () => {
  afterEach(() => {
    resetPenServicesSwitchForTests();
    vi.restoreAllMocks();
  });

  function rustPairing(): Harness {
    const h = harness();
    seed(h.kv, { outbox: RUST });
    penServicesLaunch(h.deps);
    return h;
  }

  it("names every retirement of a current activation with its reason, after the state changed", () => {
    const h = rustPairing();
    const events: PenServiceLifecycleEvent[] = [];
    subscribePenServiceLifecycle((event) => {
      events.push(event);
      // Called after the change: the retired activation is no longer current.
      if (event.kind === "retired") expect(isPenServiceActivationCurrent(event.group, event.activationId)).toBe(false);
    });
    const first = beginPenServiceOperation("outbox");
    expect(isPenServiceActivationCurrent("outbox", first.activationId)).toBe(true);
    h.appState?.("background");
    expect(events).toEqual([{ kind: "retired", group: "outbox", activationId: first.activationId, reason: "background" }]);
    // No activation, nothing retired.
    h.appState?.("background");
    expect(events).toHaveLength(1);

    h.appState?.("active");
    const second = beginPenServiceOperation("outbox");
    settlePenServiceOperation(second, "fatal");
    expect(events.slice(1)).toEqual([
      { kind: "active" },
      { kind: "retired", group: "outbox", activationId: second.activationId, reason: "fatal" },
    ]);
    expect(isPenServiceActivationCurrent("outbox", second.activationId)).toBe(false);
  });

  it("tells a reload and its restore apart, and reports whether one is pending", () => {
    rustPairing();
    const events: PenServiceLifecycleEvent[] = [];
    subscribePenServiceLifecycle((event) => events.push(event));
    const ticket = beginPenServiceOperation("outbox");
    const retirement = retirePenServicesForReload();
    expect(isPenServicesReloading()).toBe(true);
    expect(events).toEqual([
      { kind: "reloading" },
      { kind: "retired", group: "outbox", activationId: ticket.activationId, reason: "reload" },
    ]);
    retirement.restore();
    retirement.restore();
    expect(isPenServicesReloading()).toBe(false);
    expect(events.slice(2)).toEqual([{ kind: "restored" }]);
  });

  it("never calls a removed lifecycle listener and reports a throwing one without stopping the others", () => {
    const h = rustPairing();
    const reportError = vi.fn();
    resetPenServicesSwitchForTests();
    penServicesLaunch({ ...h.deps, reportError });
    const seen: string[] = [];
    subscribePenServiceLifecycle(() => { throw new Error("listener"); });
    const remove = subscribePenServiceLifecycle(() => seen.push("removed"));
    subscribePenServiceLifecycle((event) => seen.push(event.kind));
    remove();
    beginPenServiceOperation("outbox");
    h.appState?.("background");
    expect(seen).toEqual(["retired"]);
    expect(reportError).toHaveBeenCalledOnce();
    expect(isPenServiceActivationCurrent("outbox", null)).toBe(false);
  });
});
