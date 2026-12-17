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

  it("starts every group on its fallback and writes nothing", () => {
    const h = harness();
    const launch = penServicesLaunch(h.deps);
    expect(PEN_SERVICE_GROUPS).toEqual(["pairing", "httpMedia", "sleep", "outbox"]);
    expect(launch.pairing).toEqual({ backend: "go", reason: "default", configured: false, latchedAtMs: null });
    expect(launch.httpMedia).toMatchObject({ backend: "go", reason: "default" });
    expect(launch.sleep).toMatchObject({ backend: "go", reason: "default" });
    expect(launch.outbox).toMatchObject({ backend: "disabled", reason: "default" });
    for (const group of PEN_SERVICE_GROUPS) {
      expect(beginPenServiceOperation(group)).toMatchObject({ backend: launch[group].backend, activationId: null });
    }
    expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBeNull();
    expect(penServicesCounters().pairing).toEqual({
      eligible: 0, actual: 0, fallback: 0, fallbackBy: NO_FALLBACK,
      success: 0, failure: 0, fatal: 0, stale: 0, storageFailures: 0,
    });
  });

  it("selects Rust per group only when configured, durable and present in the native binary", () => {
    const h = harness();
    penServicesLaunch(h.deps);
    expect(setPenServiceConfigured("pairing", "rust")).toBe(true);
    expect(setPenServiceConfigured("outbox", "rust")).toBe(true);
    h.native.Outbox = { version: () => 0 };
    const launch = relaunch(h);
    expect(launch.pairing).toMatchObject({ backend: "rust", reason: "configured", configured: true });
    expect(launch.httpMedia).toMatchObject({ backend: "go", reason: "default", configured: false });
    expect(launch.outbox).toMatchObject({ backend: "disabled", reason: "native-missing", configured: true });
    expect(stored(h.kv).groups.pairing).toEqual(RUST);
  });

  it.each([
    ["no module", (h: Harness) => { for (const key of Object.keys(h.native)) delete h.native[key]; }],
    ["no class", (h: Harness) => { delete h.native.Pairing; }],
    ["no version()", (h: Harness) => { h.native.Pairing = {}; }],
    ["a throwing version()", (h: Harness) => { h.native.Pairing = { version: () => { throw new Error("gone"); } }; }],
    ["a string version", (h: Harness) => { h.native.Pairing = { version: () => "1" }; }],
    ["a fractional version", (h: Harness) => { h.native.Pairing = { version: () => 1.5 }; }],
  ])("keeps a configured group on its fallback with %s and counts its demand", (_name, mutate) => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    mutate(h);
    expect(penServicesLaunch(h.deps).pairing).toMatchObject({ backend: "go", reason: "native-missing" });
    expect(beginPenServiceOperation("pairing").backend).toBe("go");
    expect(penServicesCounters().pairing).toMatchObject({
      eligible: 1, actual: 0, fallback: 1, fallbackBy: { ...NO_FALLBACK, "native-missing": 1 },
    });
  });

  it("fails closed without durable storage", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    const launch = penServicesLaunch({ ...h.deps, isDurable: () => false });
    expect(launch.pairing).toMatchObject({ backend: "go", reason: "non-durable" });
    expect(beginPenServiceOperation("pairing").backend).toBe("go");
    expect(stored(h.kv).groups.pairing).toEqual(RUST);
  });

  it.each(["{", "[]", "null", '"x"', '{"v":2,"groups":{}}', '{"v":1}', '{"v":1,"groups":[]}'])(
    "falls back for every group and never writes damaged or newer state: %s", (raw) => {
      const h = harness();
      h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, raw);
      const launch = penServicesLaunch(h.deps);
      for (const group of PEN_SERVICE_GROUPS) expect(launch[group].reason).toBe("damaged");
      const ticket = beginPenServiceOperation("pairing");
      expect(ticket.backend).toBe("go");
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
    seed(h.kv, { pairing: entry, httpMedia: RUST, voice: { future: true } });
    const launch = penServicesLaunch(h.deps);
    expect(launch.pairing).toMatchObject({ backend: "go", reason: "damaged" });
    expect(launch.httpMedia).toMatchObject({ backend: "rust", reason: "configured" });
    expect(beginPenServiceOperation("httpMedia").backend).toBe("rust");
    const after = stored(h.kv);
    expect(after.groups.pairing).toEqual(entry);
    expect(after.groups.voice).toEqual({ future: true });
    expect(after.groups.httpMedia).toMatchObject({ pending: true, activation: 1 });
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
    expect(penServicesLaunch(h.deps).pairing).toMatchObject({ backend: "go", reason: "default" });
  });

  it("refuses to activate Rust in the background and activates on the next foreground use", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    h.foreground = false;
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "go", activationId: null, reason: "background" });
    expect(stored(h.kv).groups.pairing).toEqual(RUST);
    h.foreground = true;
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "rust", activationId: 1, reason: "active" });
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: true, activation: 1 });
    expect(penServicesCounters().pairing).toMatchObject({
      eligible: 2, actual: 1, fallback: 1, fallbackBy: { ...NO_FALLBACK, background: 1 },
    });
  });

  it("serves the fallback when the activation marker cannot be written, then retries", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    withWriteFailures(h, 1);
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "go", reason: "storage" });
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "rust", activationId: 1 });
    expect(penServicesCounters().pairing).toMatchObject({ storageFailures: 1, fallbackBy: { ...NO_FALLBACK, storage: 1 } });
  });

  it("latches each group independently after repeated unconfirmed activations", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST, httpMedia: RUST });
    penServicesLaunch(h.deps);
    for (let launch = 0; launch < PEN_SERVICES_CRASH_LIMIT; launch++) {
      expect(beginPenServiceOperation("pairing").backend).toBe("rust");
      // The runtime dies: no health, background or reload signal reaches the switch.
      h.nowMs += 1_000;
      relaunch(h);
    }
    const launch = penServicesLaunch(h.deps);
    expect(launch.pairing).toMatchObject({ backend: "go", reason: "latched", latchedAtMs: h.nowMs, configured: true });
    expect(launch.httpMedia).toMatchObject({ backend: "rust", reason: "configured" });
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false, crashes: 2, latchedAtMs: h.nowMs });
    expect(beginPenServiceOperation("pairing").backend).toBe("go");
    expect(beginPenServiceOperation("httpMedia").backend).toBe("rust");
    expect(penServicesCounters().pairing).toMatchObject({ eligible: 1, fallbackBy: { ...NO_FALLBACK, latched: 1 } });
    for (let i = 0; i < 3; i++) expect(relaunch(h).pairing.reason).toBe("latched");
    expect(setPenServiceConfigured("pairing", "rust")).toBe(true);
    expect(relaunch(h).pairing.reason).toBe("latched");
  });

  it("retries a launch latch that storage refused", () => {
    const h = harness();
    seed(h.kv, { pairing: { ...RUST, pending: true, crashes: PEN_SERVICES_CRASH_LIMIT - 1 } });
    withWriteFailures(h, 1);
    expect(penServicesLaunch(h.deps).pairing).toMatchObject({ backend: "go", reason: "latched" });
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: true, latchedAtMs: null });
    beginPenServiceOperation("pairing");
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false, latchedAtMs: h.nowMs });
  });

  it("counts a configured group that rolled back entirely as eligible fallback demand", () => {
    const h = harness();
    seed(h.kv, {
      pairing: { ...RUST, latchedAtMs: 5 },
      httpMedia: { ...RUST, latchedAtMs: 5 },
      sleep: { ...RUST, latchedAtMs: 5 },
      outbox: { ...RUST, latchedAtMs: 5 },
    });
    penServicesLaunch(h.deps);
    for (const group of PEN_SERVICE_GROUPS) beginPenServiceOperation(group);
    for (const group of PEN_SERVICE_GROUPS) {
      expect(penServicesCounters()[group]).toMatchObject({ eligible: 1, actual: 0, fallback: 1 });
    }
  });

  it("clears the crash count only after the health window", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { pairing: { ...RUST, pending: true, activation: 4 } });
    expect(penServicesLaunch(h.deps).pairing.backend).toBe("rust");
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false, crashes: 1, activation: 4 });
    expect(beginPenServiceOperation("pairing").activationId).toBe(5);
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS - 1);
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: true, crashes: 1 });
    vi.advanceTimersByTime(1);
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false, crashes: 0, activation: 5 });
  });

  it("keeps other groups' writes when one group's health window clears", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { pairing: RUST, httpMedia: RUST });
    penServicesLaunch(h.deps);
    beginPenServiceOperation("pairing");
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS / 2);
    beginPenServiceOperation("httpMedia");
    expect(setPenServiceConfigured("sleep", "rust")).toBe(true);
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS / 2);
    const after = stored(h.kv).groups;
    expect(after.pairing).toMatchObject({ pending: false, activation: 1 });
    expect(after.httpMedia).toMatchObject({ pending: true, activation: 1 });
    expect(after.sleep).toMatchObject({ configured: "rust" });
  });

  it("retires activations on background (N1): late results are stale and IDs never repeat", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { pairing: RUST, sleep: RUST });
    penServicesLaunch(h.deps);
    const first = beginPenServiceOperation("pairing");
    const second = beginPenServiceOperation("pairing");
    const sleep = beginPenServiceOperation("sleep");
    expect(first.activationId).toBe(1);
    expect(second.activationId).toBe(1);
    expect(second.id).not.toBe(first.id);
    expect(settlePenServiceOperation(first, "ok")).toBe("processed");
    h.foreground = false;
    h.appState?.("background");
    // OS suspension is not a crash: the marker clears and no timer survives.
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false, crashes: 0, activation: 1 });
    expect(vi.getTimerCount()).toBe(0);
    expect(settlePenServiceOperation(second, "ok")).toBe("stale");
    expect(settlePenServiceOperation(sleep, "error")).toBe("stale");
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "go", reason: "background" });
    h.foreground = true;
    h.appState?.("active");
    const third = beginPenServiceOperation("pairing");
    expect(third.activationId).toBe(2);
    expect(settlePenServiceOperation(third, "error")).toBe("processed");
    expect(penServicesCounters().pairing).toMatchObject({
      eligible: 4, actual: 3, fallback: 1, success: 1, failure: 1, stale: 1,
    });
    expect(penServicesCounters().sleep).toMatchObject({ eligible: 1, actual: 1, stale: 1, failure: 0 });
  });

  it("never lets a retired activation's fatal result or timer touch the next activation", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    const old = beginPenServiceOperation("pairing");
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS - 10);
    h.appState?.("background");
    h.appState?.("active");
    const fresh = beginPenServiceOperation("pairing");
    expect(fresh.activationId).toBe(2);
    expect(settlePenServiceOperation(old, "fatal")).toBe("stale");
    vi.advanceTimersByTime(10);
    // Activation 2 is still pending: only its own window may clear it.
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: true, activation: 2, latchedAtMs: null });
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "rust", activationId: 2 });
    expect(penServicesCounters().pairing).toMatchObject({ fatal: 0, stale: 1 });
  });

  it("keeps the activation through a transient inactive state", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("pairing");
    h.foreground = false;
    h.appState?.("inactive");
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "rust", activationId: 1 });
    expect(settlePenServiceOperation(ticket, "ok")).toBe("processed");
  });

  it("settles each ticket at most once and rejects tickets it did not issue", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    const rust = beginPenServiceOperation("pairing");
    const go = beginPenServiceOperation("httpMedia");
    expect(Object.isFrozen(rust)).toBe(true);
    expect(settlePenServiceOperation({ ...rust }, "fatal")).toBe("duplicate");
    expect(settlePenServiceOperation(rust, "ok")).toBe("processed");
    expect(settlePenServiceOperation(rust, "ok")).toBe("duplicate");
    expect(settlePenServiceOperation(rust, "fatal")).toBe("duplicate");
    expect(settlePenServiceOperation(go, "ok")).toBe("processed");
    expect(settlePenServiceOperation(go, "ok")).toBe("duplicate");
    expect(beginPenServiceOperation("pairing").backend).toBe("rust");
    expect(penServicesCounters().pairing).toMatchObject({ actual: 2, success: 1, failure: 0, fatal: 0 });
    expect(penServicesCounters().httpMedia).toMatchObject({ eligible: 0, actual: 0, fallback: 0 });
  });

  it("latches a group on a fatal result of its current activation only", () => {
    const h = harness();
    seed(h.kv, { httpMedia: RUST, pairing: RUST });
    penServicesLaunch(h.deps);
    const media = beginPenServiceOperation("httpMedia");
    const sibling = beginPenServiceOperation("httpMedia");
    const pairing = beginPenServiceOperation("pairing");
    h.nowMs += 5;
    expect(settlePenServiceOperation(media, "fatal")).toBe("processed");
    expect(settlePenServiceOperation(sibling, "ok")).toBe("stale");
    expect(settlePenServiceOperation(pairing, "ok")).toBe("processed");
    expect(beginPenServiceOperation("httpMedia")).toMatchObject({ backend: "go", reason: "latched" });
    expect(stored(h.kv).groups.httpMedia).toMatchObject({ pending: false, latchedAtMs: h.nowMs });
    expect(penServicesCounters().httpMedia).toMatchObject({ fatal: 1, stale: 1, fallbackBy: { ...NO_FALLBACK, latched: 1 } });
    expect(relaunch(h).httpMedia).toMatchObject({ backend: "go", reason: "latched" });
  });

  it("enforces a fatal latch at once when storage refuses it and retries it before anything else", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("pairing");
    withWriteFailures(h, 2);
    expect(settlePenServiceOperation(ticket, "fatal")).toBe("processed");
    expect(beginPenServiceOperation("pairing").reason).toBe("latched");
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: true, latchedAtMs: null });
    expect(penServicesCounters().pairing.storageFailures).toBe(2);
    h.appState?.("active");
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false, latchedAtMs: h.nowMs });
    expect(relaunch(h).pairing.reason).toBe("latched");
  });

  it("retries a background marker clear on the next lifecycle event, guarded by its activation", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    beginPenServiceOperation("pairing");
    // Retirement tries the clear, then the same event retries it once more.
    withWriteFailures(h, 2);
    h.appState?.("background");
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: true, activation: 1 });
    h.appState?.("active");
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false, activation: 1 });
  });

  it("drops an owed clear once a newer activation owns the marker", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    beginPenServiceOperation("pairing");
    withWriteFailures(h, 1);
    h.appState?.("background");
    h.foreground = true;
    // The next activation's write lands first and supersedes the owed clear of activation 1.
    const fresh = beginPenServiceOperation("pairing");
    expect(fresh.activationId).toBe(2);
    h.appState?.("active");
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: true, activation: 2 });
  });

  it("refuses an exhausted activation counter instead of wrapping", () => {
    const h = harness();
    seed(h.kv, { pairing: { ...RUST, activation: Number.MAX_SAFE_INTEGER } });
    penServicesLaunch(h.deps);
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "go", reason: "exhausted" });
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false, activation: Number.MAX_SAFE_INTEGER });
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
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("pairing");
    for (let reload = 0; reload < PEN_SERVICES_CRASH_LIMIT + 1; reload++) {
      const retirement = retirePenServicesForReload();
      expect(retirement.durable).toBe(true);
      expect(vi.getTimerCount()).toBe(0);
      expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "go", reason: "reloading" });
      // The reload happens: a new runtime starts.
      expect(relaunch(h).pairing).toMatchObject({ backend: "rust", reason: "configured" });
      expect(beginPenServiceOperation("pairing").backend).toBe("rust");
    }
    expect(stored(h.kv).groups.pairing).toMatchObject({ crashes: 0, latchedAtMs: null });
    expect(settlePenServiceOperation(ticket, "ok")).toBe("stale");
  });

  it("restores admission when a reload does not happen", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    const before = beginPenServiceOperation("pairing");
    const retirement = retirePenServicesForReload();
    expect(settlePenServiceOperation(before, "ok")).toBe("stale");
    retirement.restore();
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "rust", activationId: 2 });
  });

  it.each([
    ["an unsaved marker clear", (h: Harness) => {
      beginPenServiceOperation("pairing");
      withWriteFailures(h, 2);
    }],
    ["an unpersisted fatal latch", (h: Harness) => {
      const ticket = beginPenServiceOperation("pairing");
      withWriteFailures(h, 2);
      settlePenServiceOperation(ticket, "fatal");
    }],
  ])("reports a reload retirement as not durable with %s", (_name, arrange) => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    arrange(h);
    const retirement = retirePenServicesForReload();
    expect(retirement.durable).toBe(false);
    retirement.restore();
    // Storage is back: the owed write lands on the next lifecycle event.
    h.appState?.("active");
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false });
    expect(retirePenServicesForReload().durable).toBe(true);
  });

  it("reports a reload retirement as durable when a later group's write carried the earlier failures", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST, httpMedia: RUST });
    penServicesLaunch(h.deps);
    beginPenServiceOperation("pairing");
    beginPenServiceOperation("httpMedia");
    // Pairing's clear and its retry fail; httpMedia's clear then lands and carries pairing's.
    withWriteFailures(h, 2);
    expect(retirePenServicesForReload().durable).toBe(true);
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false });
    expect(stored(h.kv).groups.httpMedia).toMatchObject({ pending: false });
  });

  it("applies a configuration change on the next launch only", () => {
    const h = harness();
    penServicesLaunch(h.deps);
    expect(setPenServiceConfigured("sleep", "rust")).toBe(true);
    expect(beginPenServiceOperation("sleep").backend).toBe("go");
    expect(relaunch(h).sleep.backend).toBe("rust");
    expect(setPenServiceConfigured("sleep", "fallback")).toBe(true);
    expect(beginPenServiceOperation("sleep").backend).toBe("rust");
    expect(relaunch(h).sleep).toMatchObject({ backend: "go", reason: "default" });
  });

  it("replaces unreadable state on an explicit configuration but never a newer version", () => {
    const h = harness();
    h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, "{");
    penServicesLaunch(h.deps);
    expect(setPenServiceConfigured("pairing", "rust")).toBe(true);
    expect(stored(h.kv)).toEqual({ v: 1, groups: { pairing: RUST } });
    seed(h.kv, { pairing: "broken", sleep: RUST });
    expect(setPenServiceConfigured("pairing", "rust")).toBe(true);
    expect(stored(h.kv).groups).toEqual({ pairing: RUST, sleep: RUST });
    const newer = '{"v":2,"groups":{}}';
    h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, newer);
    expect(setPenServiceConfigured("pairing", "rust")).toBe(false);
    expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBe(newer);
  });

  it("reports counter changes to subscribers and isolates a throwing subscriber", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    const thrown: unknown[] = [];
    penServicesLaunch({ ...h.deps, reportError: (error) => thrown.push(error) });
    const seen: Array<[string, number, number]> = [];
    const stopBad = subscribePenServicesCounters(() => { throw new Error("listener"); });
    const stop = subscribePenServicesCounters((group, counters) => seen.push([group, counters.actual, counters.success]));
    settlePenServiceOperation(beginPenServiceOperation("pairing"), "ok");
    stop();
    beginPenServiceOperation("pairing");
    stopBad();
    beginPenServiceOperation("pairing");
    expect(seen).toEqual([["pairing", 1, 0], ["pairing", 1, 1]]);
    expect(thrown).toHaveLength(3);
  });

  it.each(['{"v":2,"groups":{}}', JSON.stringify({ v: 1, groups: { sleep: { ...RUST, activation: 3 } } })])(
    "fails closed when the store cannot be read, whatever a second read would return: %s", (raw) => {
      const h = harness();
      h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, raw);
      const read = vi.spyOn(h.kv, "getStringSync");
      read.mockImplementationOnce(() => { throw new Error("io"); });
      expect(penServicesLaunch(h.deps).pairing).toMatchObject({ backend: "go", reason: "storage" });
      // Two failed reads in a row: the setter must neither guess a version nor replace the record.
      read.mockImplementationOnce(() => { throw new Error("io"); }).mockImplementationOnce(() => { throw new Error("io"); });
      expect(setPenServiceConfigured("pairing", "rust")).toBe(false);
      read.mockRestore();
      expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBe(raw);
    },
  );

  it("refuses to replace a record of unknown version or shape on configuration", () => {
    const h = harness();
    penServicesLaunch(h.deps);
    for (const raw of ['{"groups":{}}', '{"v":"1","groups":{}}']) {
      h.kv.setStringSync(PEN_SERVICES_STORAGE_KEY, raw);
      expect(setPenServiceConfigured("pairing", "rust")).toBe(false);
      expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBe(raw);
    }
  });

  it("keeps an owed fatal latch when a preference write lands first", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("pairing");
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS);
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false, crashes: 0 });
    // The fatal write and the setter's own flush fail; the setter's write succeeds and must carry the latch.
    withWriteFailures(h, 2);
    expect(settlePenServiceOperation(ticket, "fatal")).toBe("processed");
    expect(setPenServiceConfigured("pairing", "rust")).toBe(true);
    expect(stored(h.kv).groups.pairing).toMatchObject({ configured: "rust", latchedAtMs: h.nowMs });
    expect(relaunch(h).pairing).toMatchObject({ backend: "go", reason: "latched" });
  });

  it.each([
    // The setter first retries every owed write: that retry fails too, then its own write must carry the latch.
    ["a preference write for another group", 2, () => expect(setPenServiceConfigured("sleep", "rust")).toBe(true)],
    ["another group's activation", 1, () => expect(beginPenServiceOperation("httpMedia").backend).toBe("rust")],
  ] as const)("carries an owed fatal latch in %s", (_name, failures, otherWrite) => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { pairing: RUST, httpMedia: RUST });
    penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("pairing");
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS);
    withWriteFailures(h, failures);
    expect(settlePenServiceOperation(ticket, "fatal")).toBe("processed");
    otherWrite();
    expect(stored(h.kv).groups.pairing).toMatchObject({ latchedAtMs: h.nowMs, pending: false });
    expect(relaunch(h).pairing).toMatchObject({ backend: "go", reason: "latched" });
  });

  it("issues a Rust ticket with its activation even when a subscriber latches the group meanwhile", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch(h.deps);
    const first = beginPenServiceOperation("pairing");
    let fired = false;
    subscribePenServicesCounters(() => {
      if (fired) return;
      fired = true;
      settlePenServiceOperation(first, "fatal");
    });
    const second = beginPenServiceOperation("pairing");
    expect(fired).toBe(true);
    expect(second).toMatchObject({ backend: "rust", activationId: 1 });
    expect(settlePenServiceOperation(second, "ok")).toBe("stale");
    expect(beginPenServiceOperation("pairing")).toMatchObject({ backend: "go", reason: "latched" });
  });

  it("keeps a passed health window when retirement retries the clear", () => {
    vi.useFakeTimers();
    const h = harness();
    seed(h.kv, { pairing: { ...RUST, pending: true } });
    penServicesLaunch(h.deps);
    expect(stored(h.kv).groups.pairing).toMatchObject({ crashes: 1 });
    beginPenServiceOperation("pairing");
    withWriteFailures(h, 2);
    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS + 1_000);
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: true, crashes: 1 });
    h.appState?.("background");
    expect(stored(h.kv).groups.pairing).toMatchObject({ pending: false, crashes: 0 });
  });

  it("counts no demand while storage is not durable", () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    penServicesLaunch({ ...h.deps, isDurable: () => false });
    beginPenServiceOperation("pairing");
    expect(penServicesCounters().pairing).toMatchObject({ eligible: 0, actual: 0, fallback: 0 });
  });

  it("caps the crash count instead of storing an unsafe integer", () => {
    const h = harness();
    seed(h.kv, { pairing: { ...RUST, pending: true, crashes: Number.MAX_SAFE_INTEGER } });
    expect(penServicesLaunch(h.deps).pairing.reason).toBe("latched");
    expect(stored(h.kv).groups.pairing).toMatchObject({ crashes: Number.MAX_SAFE_INTEGER, pending: false });
    expect(relaunch(h).pairing.reason).toBe("latched");
  });

  it("decides once per JS runtime and survives module re-evaluation", async () => {
    const h = harness();
    seed(h.kv, { pairing: RUST });
    const first = penServicesLaunch(h.deps);
    const ticket = beginPenServiceOperation("pairing");
    vi.resetModules();
    const again = await import("./penServicesSwitch");
    expect(again.penServicesLaunch({ ...h.deps, isDurable: () => false })).toBe(first);
    expect(again.beginPenServiceOperation("pairing").activationId).toBe(1);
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
    seed(h.kv, { pairing: RUST });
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
    const first = beginPenServiceOperation("pairing");
    expect(isPenServiceActivationCurrent("pairing", first.activationId)).toBe(true);
    h.appState?.("background");
    expect(events).toEqual([{ kind: "retired", group: "pairing", activationId: first.activationId, reason: "background" }]);
    // No activation, nothing retired.
    h.appState?.("background");
    expect(events).toHaveLength(1);

    h.appState?.("active");
    const second = beginPenServiceOperation("pairing");
    settlePenServiceOperation(second, "fatal");
    expect(events.slice(1)).toEqual([
      { kind: "active" },
      { kind: "retired", group: "pairing", activationId: second.activationId, reason: "fatal" },
    ]);
    expect(isPenServiceActivationCurrent("pairing", second.activationId)).toBe(false);
  });

  it("tells a reload and its restore apart, and reports whether one is pending", () => {
    rustPairing();
    const events: PenServiceLifecycleEvent[] = [];
    subscribePenServiceLifecycle((event) => events.push(event));
    const ticket = beginPenServiceOperation("pairing");
    const retirement = retirePenServicesForReload();
    expect(isPenServicesReloading()).toBe(true);
    expect(events).toEqual([
      { kind: "reloading" },
      { kind: "retired", group: "pairing", activationId: ticket.activationId, reason: "reload" },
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
    beginPenServiceOperation("pairing");
    h.appState?.("background");
    expect(seen).toEqual(["retired"]);
    expect(reportError).toHaveBeenCalledOnce();
    expect(isPenServiceActivationCurrent("pairing", null)).toBe(false);
  });
});
