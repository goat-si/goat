import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const goLoader = vi.hoisted(() => vi.fn(() => Promise.reject(new Error("the GoatPen (Go) module must not load"))));
vi.mock("../native/lazyNativeModules", () => ({ loadPenNative: goLoader }));
vi.mock("expo", () => ({ requireOptionalNativeModule: () => null }));

import {
  MAX_SEALED_STATE_CHARS,
  makeEncryptedOfflineStore,
  type OfflineFiles,
} from "../persistence/encrypted-offline-store";
import { createMemoryKvBackend, type HotShellKvStore } from "../persistence/hot-shell-store";
import {
  PEN_SERVICES_HEALTH_WINDOW_MS,
  PEN_SERVICES_STORAGE_KEY,
  penServicesCounters,
  penServicesLaunch,
  resetPenServicesSwitchForTests,
  retirePenServicesForReload,
  subscribePenServicesCounters,
  type PenServicesNative,
} from "../lib/penServicesSwitch";
import { adoptEncryptedApprovalOutbox, offlineErrorCode, openEncryptedApprovalOutbox } from "./encrypted-approval-outbox";
import {
  PEN_OUTBOX_NATIVE_FUNCTIONS,
  type PenOutboxNativeClass,
  createPenOfflineOutboxFactory,
  resetPenOfflineOutboxForTests,
  toBase64Url,
} from "./penOfflineOutbox";

class Coded extends Error {
  constructor(readonly code: string) {
    super(`${code}: native refused`);
  }
}

interface Box {
  entries: Array<{ sequence: number; requestId: string; expiresMs: number; token?: string; until?: number }>;
  answered: Set<string>;
  next: number;
  epoch: number;
  revoked: string | null;
}

/** GoatPenRs.Outbox with the Rust registry's handle semantics (crates/goat2-client-ffi/src/pen_outbox_ffi.rs). */
function fakeOutboxClass(version: unknown = 1) {
  const open = new Map<number, Box>();
  const sealed = new Map<string, { dek: string; box: Box }>();
  const calls: string[] = [];
  let last = 0;
  const box = (handle: number) => {
    const found = open.get(handle);
    if (!found) throw new Coded("ERR_OFFLINE_HANDLE");
    return found;
  };
  const clone = (b: Box): Box => ({ ...b, entries: b.entries.map((e) => ({ ...e })), answered: new Set(b.answered) });
  const add = (b: Box) => {
    if (open.size >= 64) throw new Coded("ERR_OFFLINE_HANDLES_FULL");
    open.set(++last, b);
    return last;
  };
  const identityOk = (json: string) => {
    const id = JSON.parse(json) as { noiseKey?: unknown };
    if (typeof id.noiseKey !== "string" || id.noiseKey.length !== 43) throw new Coded("ERR_OFFLINE_INVALID");
  };
  const impl: PenOutboxNativeClass = {
    closeAll: () => {
      const n = open.size;
      open.clear();
      return n;
    },
    close: (h) => open.delete(h),
    create: (json) => {
      identityOk(JSON.stringify((JSON.parse(json) as { identity: unknown }).identity));
      return add({ entries: [], answered: new Set(), next: 1, epoch: 0, revoked: null });
    },
    restore: (s, dek, identity) => {
      identityOk(identity);
      const saved = sealed.get(s);
      if (!saved || saved.dek !== dek) throw new Coded("ERR_SEALED_KEY_LOST");
      return add(clone(saved.box));
    },
    recipientPublicKey: (h) => (box(h).revoked ? "" : "BPUB"),
    uplinkEpoch: (h) => box(h).epoch,
    tombstone: (h) => box(h).revoked ?? "",
    openDownlinkJson: (h, envelope) => {
      const b = box(h);
      if (envelope === "grant") {
        b.epoch += 1;
        return JSON.stringify({ kind: 2, requestId: "grant", sequence: b.epoch });
      }
      return JSON.stringify({ kind: 1, requestId: "msg", sequence: 9, payload: envelope });
    },
    commitDownlink: (h) => box(h) !== undefined,
    enqueueApproval: (h, requestId, payload, ttlMs, nowMs) => {
      const b = box(h);
      if (b.revoked) throw new Coded("ERR_OFFLINE_REVOKED");
      if (b.epoch === 0) throw new Coded("ERR_OFFLINE_NO_UPLINK_KEY");
      if (b.answered.has(requestId)) throw new Coded("ERR_OFFLINE_ALREADY_ANSWERED");
      expect(payload).toMatch(/^[A-Za-z0-9_-]*$/);
      b.answered.add(requestId);
      b.entries.push({ sequence: b.next, requestId, expiresMs: nowMs + ttlMs });
      return b.next++;
    },
    leaseJson: (h, max, leaseMs, nowMs) => {
      const token = `t${nowMs}`;
      const items = box(h)
        .entries.filter((e) => e.token === undefined || (e.until ?? 0) <= nowMs)
        .slice(0, max)
        .map((e) => {
          e.token = token;
          e.until = nowMs + leaseMs;
          return { sequence: e.sequence, requestId: e.requestId, envelope: `env${e.sequence}` };
        });
      return JSON.stringify({ token, items });
    },
    ack: (h, token, csv, nowMs) => {
      const b = box(h);
      const want = new Set(csv.split(",").map(Number));
      const before = b.entries.length;
      b.entries = b.entries.filter((e) => !(want.has(e.sequence) && e.token === token && (e.until ?? 0) > nowMs));
      if (before === b.entries.length && want.size > 0) throw new Coded("ERR_OFFLINE_UNKNOWN_LEASE");
      return before - b.entries.length;
    },
    release: (h, token) => box(h).entries.filter((e) => e.token === token).length,
    purge: (h, nowMs) => {
      const b = box(h);
      const before = b.entries.length;
      b.entries = b.entries.filter((e) => e.expiresMs > nowMs);
      return before - b.entries.length;
    },
    pendingCount: (h) => box(h).entries.length,
    exportSealedState: (h, dek) => {
      const b = box(h);
      if (b.revoked) throw new Coded("ERR_OFFLINE_REVOKED");
      const key = `sealed-${sealed.size}`;
      sealed.set(key, { dek, box: clone(b) });
      return key;
    },
    revoke: (h, reason, nowMs) => {
      const b = box(h);
      b.revoked ??= JSON.stringify({ reason, atMs: nowMs });
      b.entries = [];
      return b.revoked;
    },
  };
  const cls = { version: () => version } as Record<string, unknown>;
  for (const name of Object.keys(impl)) {
    cls[name] = (...args: unknown[]) => {
      calls.push(name);
      return (impl as unknown as Record<string, (...a: unknown[]) => unknown>)[name]!(...args);
    };
  }
  return {
    cls: cls as unknown as PenOutboxNativeClass & { version: () => unknown },
    calls,
    open,
    impl: impl as { -readonly [K in keyof PenOutboxNativeClass]: PenOutboxNativeClass[K] },
  };
}

interface Harness {
  readonly kv: HotShellKvStore;
  foreground: boolean;
  nowMs: number;
  appState: ((state: string) => void) | null;
  native: PenServicesNative;
}

const IDENTITY = { noiseKey: "A".repeat(43) };
const CREATE = { deviceId: "phone-a", hostNodeId: "host-1", hostSignPub: "B".repeat(43) };

function launch(configured: "rust" | "default", native: Record<string, unknown> | null) {
  const kv = createMemoryKvBackend();
  if (configured === "rust") {
    kv.setStringSync(
      PEN_SERVICES_STORAGE_KEY,
      JSON.stringify({ v: 1, groups: { outbox: { configured: "rust", pending: false, crashes: 0, latchedAtMs: null, activation: 0 } } }),
    );
  }
  const h: Harness = { kv, foreground: true, nowMs: 1_800_000_000_000, appState: null, native: (native ?? {}) as PenServicesNative };
  const state = penServicesLaunch({
    kv,
    isDurable: () => true,
    now: () => h.nowMs,
    isForeground: () => h.foreground,
    subscribeAppState: (listener) => {
      h.appState = listener;
      return { remove: () => { h.appState = null; } };
    },
    native: () => h.native,
  });
  return { h, state };
}

function storedOutbox(kv: HotShellKvStore) {
  return (JSON.parse(kv.getStringSync(PEN_SERVICES_STORAGE_KEY)!) as { groups: Record<string, Record<string, unknown>> }).groups.outbox!;
}

function offlineStore() {
  const files = new Map<string, string>();
  const keys = new Map<string, string>();
  const fileStore: OfflineFiles = {
    read: async (n) => files.get(n) ?? null,
    write: async (n, c) => void files.set(n, c),
    remove: async (n) => void files.delete(n),
  };
  const store = makeEncryptedOfflineStore({
    files: fileStore,
    keys: {
      getItem: async (k) => keys.get(k) ?? null,
      setItem: async (k, v) => void keys.set(k, v),
      removeItem: async (k) => void keys.delete(k),
    },
    randomBytes: async (n) => new Uint8Array(n).fill(7),
  });
  return { store, files, keys };
}

async function codeOf(promise: Promise<unknown>): Promise<string | null> {
  try {
    await promise;
    return "resolved";
  } catch (error) {
    return offlineErrorCode(error);
  }
}

describe("penOfflineOutbox", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    resetPenServicesSwitchForTests();
    resetPenOfflineOutboxForTests();
    goLoader.mockClear();
  });

  it("keeps the outbox off by default: no native outbox call and no Go", async () => {
    const fake = fakeOutboxClass();
    launch("default", { Outbox: fake.cls });
    const identity = vi.fn(() => IDENTITY);
    const factory = createPenOfflineOutboxFactory({ identity, native: () => fake.cls });
    const create = factory.create(CREATE);
    await expect(create).rejects.toMatchObject({ code: "ERR_OFFLINE_UNAVAILABLE", reason: "default" });
    expect(await codeOf(factory.restore("sealed", "ab".repeat(32)))).toBe("ERR_OFFLINE_UNAVAILABLE");
    expect(fake.calls).toEqual([]);
    expect(identity).not.toHaveBeenCalled();
    expect(goLoader).not.toHaveBeenCalled();
    expect(penServicesCounters().outbox).toMatchObject({ eligible: 0, actual: 0, fallback: 0 });
  });

  it("runs the encrypted approval outbox end to end on GoatPenRs.Outbox when configured rust", async () => {
    vi.useFakeTimers();
    const fake = fakeOutboxClass();
    const { h, state } = launch("rust", { Outbox: fake.cls });
    expect(state.outbox).toMatchObject({ backend: "rust", reason: "configured" });
    const { store } = offlineStore();
    const factory = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
    const now = () => h.nowMs;

    const handle = await factory.create(CREATE);
    expect(storedOutbox(h.kv)).toMatchObject({ pending: true, activation: 1 });
    expect(await handle.recipientPublicKey()).toBe("BPUB");
    expect(await handle.openDownlink("grant", h.nowMs)).toEqual({ kind: 2, requestId: "grant", sequence: 1 });
    expect(await handle.uplinkEpoch()).toBe(1);
    const message = await handle.openDownlink("cGF5bG9hZA", h.nowMs);
    expect(message).toEqual({ kind: 1, requestId: "msg", sequence: 9, payload: "cGF5bG9hZA" });
    await handle.commitDownlink(message.sequence);

    const outbox = await adoptEncryptedApprovalOutbox({ environmentId: "env", store, native: handle, now });
    expect(await outbox.answer({ requestId: "r-1", payload: new TextEncoder().encode("{}"), decidedAtMs: h.nowMs })).toEqual({ kind: "queued", sequence: 1 });
    expect(await outbox.answer({ requestId: "r-1", payload: new Uint8Array(1), decidedAtMs: h.nowMs })).toEqual({ kind: "already-answered" });
    expect(await outbox.deliver(async (items) => items.map((i) => i.sequence))).toBe(1);
    expect(await outbox.answer({ requestId: "r-2", payload: new Uint8Array(3), decidedAtMs: h.nowMs })).toEqual({ kind: "queued", sequence: 2 });

    const opened = await openEncryptedApprovalOutbox({ environmentId: "env", store, factory, now });
    if (opened.kind !== "open") throw new Error(opened.kind);
    expect(await opened.outbox.pendingCount()).toBe(1);
    await opened.outbox.failClosed("ws-4401");
    await outbox.dispose();

    vi.advanceTimersByTime(PEN_SERVICES_HEALTH_WINDOW_MS);
    expect(storedOutbox(h.kv)).toMatchObject({ pending: false, crashes: 0, latchedAtMs: null });
    const used = new Set(fake.calls);
    expect([...used].every((name) => (PEN_OUTBOX_NATIVE_FUNCTIONS as readonly string[]).includes(name))).toBe(true);
    expect(fake.calls.filter((c) => c === "closeAll")).toHaveLength(1);
    expect(fake.calls[0]).toBe("closeAll");
    expect(used).toContain("revoke");
    expect(fake.open.size).toBe(0);
    expect(goLoader).not.toHaveBeenCalled();
    const counters = penServicesCounters().outbox;
    expect(counters.actual).toBeGreaterThan(10);
    expect(counters).toMatchObject({ eligible: counters.actual, fallback: 0, fatal: 0, stale: 0 });
    expect(counters.success + counters.failure).toBe(counters.actual);
    expect(counters.failure).toBe(1); // the already-answered request
  });

  it("keeps the group off on a binary without GoatPenRs.Outbox v1 (an OTA update on an older build)", async () => {
    for (const native of [{ Outbox: fakeOutboxClass(0).cls }, { Outbox: { version: () => "1" } }, {}]) {
      resetPenServicesSwitchForTests();
      const fake = fakeOutboxClass();
      const { state } = launch("rust", native);
      expect(state.outbox).toMatchObject({ backend: "disabled", reason: "native-missing" });
      const factory = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
      await expect(factory.create(CREATE)).rejects.toMatchObject({ code: "ERR_OFFLINE_UNAVAILABLE", reason: "native-missing" });
      expect(fake.calls).toEqual([]);
      expect(penServicesCounters().outbox).toMatchObject({ eligible: 1, fallback: 1, fallbackBy: expect.objectContaining({ "native-missing": 1 }) });
    }
  });

  it("serves nothing in the background and resumes the same handle in the next foreground activation", async () => {
    const fake = fakeOutboxClass();
    const { h } = launch("rust", { Outbox: fake.cls });
    const factory = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
    const handle = await factory.create(CREATE);
    await handle.openDownlink("grant", h.nowMs);
    h.foreground = false;
    h.appState?.("background");
    const before = fake.calls.length;
    await expect(handle.pendingCount()).rejects.toMatchObject({ code: "ERR_OFFLINE_UNAVAILABLE", reason: "background" });
    expect(fake.calls.length).toBe(before);
    h.foreground = true;
    h.appState?.("active");
    expect(await handle.uplinkEpoch()).toBe(1);
    expect(storedOutbox(h.kv)).toMatchObject({ pending: true, activation: 2 });
  });

  it("drops a result whose activation retired between admit and dispatch, closing and poisoning the handle", async () => {
    const fake = fakeOutboxClass();
    const { h } = launch("rust", { Outbox: fake.cls });
    const factory = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
    const handle = await factory.create(CREATE);
    let armed = true;
    const unsubscribe = subscribePenServicesCounters(() => {
      if (!armed) return;
      armed = false;
      h.appState?.("background");
    });
    await expect(handle.openDownlink("grant", h.nowMs)).rejects.toMatchObject({ code: "ERR_OFFLINE_STALE" });
    unsubscribe();
    expect(fake.calls.slice(-2)).toEqual(["openDownlinkJson", "close"]);
    expect(fake.open.size).toBe(0);
    const before = fake.calls.length;
    await expect(handle.pendingCount()).rejects.toMatchObject({ code: "ERR_OFFLINE_STALE" });
    expect(fake.calls.length).toBe(before);
    expect(penServicesCounters().outbox.stale).toBe(1);
  });

  it("never turns a stale restore into a lost key, so the sealed state is not wiped", async () => {
    const fake = fakeOutboxClass();
    const { h } = launch("rust", { Outbox: fake.cls });
    const { store, files } = offlineStore();
    const factory = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
    const handle = await factory.create(CREATE);
    await adoptEncryptedApprovalOutbox({ environmentId: "env", store, native: handle, now: () => h.nowMs });
    await store.ensureDek("env");
    // the saved state no longer opens with the key (native would say ERR_SEALED_KEY_LOST)...
    fake.impl.restore = () => {
      throw new Coded("ERR_SEALED_KEY_LOST");
    };
    let armed = true;
    subscribePenServicesCounters(() => {
      if (!armed) return;
      armed = false;
      h.appState?.("background");
    });
    const open = openEncryptedApprovalOutbox({ environmentId: "env", store, factory, now: () => h.nowMs });
    // ...but the activation retired first: the answer is stale, rethrown, and nothing is wiped
    await expect(open).rejects.toMatchObject({ code: "ERR_OFFLINE_STALE" });
    expect([...files.keys()].some((name) => name.endsWith(".sealed"))).toBe(true);
    expect(await store.tombstone("env")).toBeNull();
  });

  it("latches the group on a Rust fault or a broken binary, never on a domain error", async () => {
    for (const fault of [new Coded("ERR_OFFLINE_INTERNAL"), new TypeError("not a function")]) {
      resetPenServicesSwitchForTests();
      resetPenOfflineOutboxForTests();
      const fake = fakeOutboxClass();
      const { h } = launch("rust", { Outbox: fake.cls });
      const factory = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
      const handle = await factory.create(CREATE);
      expect(await codeOf(handle.enqueueApproval("r", new Uint8Array(1), 1000, h.nowMs))).toBe("ERR_OFFLINE_NO_UPLINK_KEY");
      expect(storedOutbox(h.kv).latchedAtMs).toBeNull();
      fake.impl.pendingCount = () => {
        throw fault;
      };
      await expect(handle.pendingCount()).rejects.toBe(fault);
      expect(storedOutbox(h.kv).latchedAtMs).toBe(h.nowMs);
      expect(penServicesCounters().outbox).toMatchObject({ fatal: 1, failure: 1 });
      await expect(factory.create(CREATE)).rejects.toMatchObject({ code: "ERR_OFFLINE_UNAVAILABLE", reason: "latched" });
      // a latched group still drops keys: revoke closes the handle without calling Rust
      const before = fake.calls.filter((c) => c === "revoke").length;
      await expect(handle.revoke("ws-4401", h.nowMs)).rejects.toMatchObject({ code: "ERR_OFFLINE_UNAVAILABLE" });
      expect(fake.calls.filter((c) => c === "revoke").length).toBe(before);
      expect(fake.open.size).toBe(0);
    }
  });

  it("turns a failed identity read into ERR_OFFLINE_IDENTITY, which never wipes the saved state", async () => {
    const fake = fakeOutboxClass();
    const { h } = launch("rust", { Outbox: fake.cls });
    const { store, files } = offlineStore();
    const good = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
    await adoptEncryptedApprovalOutbox({ environmentId: "env", store, native: await good.create(CREATE), now: () => h.nowMs });
    const lostKeyLike = Object.assign(new Error("ERR_SEALED_KEY_LOST: keychain"), { code: "ERR_SEALED_KEY_LOST" });
    const factory = createPenOfflineOutboxFactory({ identity: () => Promise.reject(lostKeyLike), native: () => fake.cls });
    const before = fake.calls.length;
    await expect(
      openEncryptedApprovalOutbox({ environmentId: "env", store, factory, now: () => h.nowMs }),
    ).rejects.toMatchObject({ code: "ERR_OFFLINE_IDENTITY" });
    expect(fake.calls.slice(before)).toEqual(["close"]); // only the superseded wrapper's handle
    expect([...files.keys()].some((name) => name.endsWith(".sealed"))).toBe(true);
    expect(await store.tombstone("env")).toBeNull();
    expect(penServicesCounters().outbox.fatal).toBe(0);
  });

  it("dispatches nothing native when the activation retires or the group latches while the identity is read", async () => {
    for (const retirement of ["background", "reload", "latch"] as const) {
      resetPenServicesSwitchForTests();
      resetPenOfflineOutboxForTests();
      const fake = fakeOutboxClass();
      const { h } = launch("rust", { Outbox: fake.cls });
      const warm = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
      const handle = await warm.create(CREATE);
      const identity = Promise.withResolvers<typeof IDENTITY>();
      const factory = createPenOfflineOutboxFactory({ identity: () => identity.promise, native: () => fake.cls });
      const before = fake.calls.length;
      const creating = factory.create(CREATE);
      await Promise.resolve();
      if (retirement === "background") {
        h.foreground = false;
        h.appState?.("background");
      } else if (retirement === "reload") {
        retirePenServicesForReload();
      } else {
        fake.impl.pendingCount = () => {
          throw new Coded("ERR_OFFLINE_INTERNAL");
        };
        await handle.pendingCount().catch(() => undefined);
      }
      const settledBefore = fake.calls.length;
      identity.resolve(IDENTITY);
      await expect(creating).rejects.toMatchObject({ code: "ERR_OFFLINE_UNAVAILABLE" });
      expect(fake.calls.length).toBe(settledBefore);
      expect(fake.calls.slice(before).filter((c) => c === "create" || c === "closeAll")).toEqual([]);
    }
  });

  it("calls closeAll once per JS runtime, before the first Rust create or restore", async () => {
    const fake = fakeOutboxClass();
    launch("rust", { Outbox: fake.cls });
    const leaked = fake.impl.create(JSON.stringify({ identity: IDENTITY })); // left by an earlier runtime
    const a = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
    const b = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
    await a.create(CREATE);
    await b.create(CREATE);
    expect(fake.calls).toEqual(["closeAll", "create", "create"]);
    expect(fake.open.has(leaked)).toBe(false);
  });

  it("closes handles so 65 open and dispose cycles stay under the 64-outbox cap", async () => {
    const fake = fakeOutboxClass();
    launch("rust", { Outbox: fake.cls });
    const factory = createPenOfflineOutboxFactory({ identity: () => IDENTITY, native: () => fake.cls });
    for (let i = 0; i < 65; i += 1) {
      const handle = await factory.create(CREATE);
      await handle.close();
      await handle.close();
    }
    expect(fake.open.size).toBe(0);
    await expect((await factory.create(CREATE)).pendingCount()).resolves.toBe(0);
  });

  it("passes payloads as unpadded base64url", () => {
    expect(toBase64Url(new TextEncoder().encode("hi"))).toBe("aGk");
    expect(toBase64Url(new Uint8Array([0xfb, 0xff, 0xfe]))).toBe("-__-");
    expect(toBase64Url(new Uint8Array(0))).toBe("");
  });

  it("caps the saved state where Rust caps it (a full queue of maximum approvals fits)", () => {
    // crates/goat2-client-ffi/src/pen_outbox_ffi.rs the_sealed_cap_matches_the_store
    expect(MAX_SEALED_STATE_CHARS).toBe(36_031_184);
  });

  it("calls only functions that GoatPenRs.Outbox registers on iOS and Android", () => {
    const read = (rel: string) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
    const names = (source: string) => new Set([...source.matchAll(/StaticFunction\("(\w+)"\)/g)].map((m) => m[1]));
    const swift = names(read("../../modules/goat-pen-rs/ios/GoatPenRs+Outbox.swift"));
    const kotlin = names(read("../../modules/goat-pen-rs/android/src/main/java/expo/modules/goatpenrs/GoatPenRsOutbox.kt"));
    const expected = new Set(["version", ...PEN_OUTBOX_NATIVE_FUNCTIONS]);
    expect(swift).toEqual(expected);
    expect(kotlin).toEqual(expected);
    expect(read("../../modules/goat-pen-rs/ios/GoatPenRs+Outbox.swift")).toMatch(/jsName: "Outbox", rustVersion: 1,/);
    expect(read("../../modules/goat-pen-rs/android/src/main/java/expo/modules/goatpenrs/GoatPenRsOutbox.kt")).toMatch(/jsName = "Outbox", rustVersion = 1\)/);
  });
});
