import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { createMemoryKvBackend, type HotShellKvStore } from "../persistence/hot-shell-store";
import {
  PEN_SERVICES_STORAGE_KEY,
  penServicesCounters,
  penServicesLaunch,
  resetPenServicesSwitchForTests,
  type PenServicesNative,
} from "../lib/penServicesSwitch";

// L2-C-wire: the sleep calls go through the services switch's sleep group, on GoatPenRs.Sleep only since mobile Pen
// L3-A (GoatPen is never called: `goCalls` stays empty). The switch is the real one over an in-memory store.

type Fn = (...args: never[]) => unknown;
const goCalls: string[] = [];
const go: Record<string, Fn> = {};
for (const name of [
  "createSleepIngress", "restoreSleepIngress", "restoreSleepIngressState", "sleepIngressAckVersion",
  "exportSleepIngressState", "setSleepIngressLeaseDuration", "releaseSleepIngressLease", "addSleepIngressTrustedSender",
  "setSleepIngressRequireAuth", "enqueueSleepIngressEnvelope", "openSleepIngressEnvelope", "drainSleepIngress",
  "pullSleepIngressFromRelay", "ackSleepIngressRelay", "postSealedSleepEnvelope", "sealSleepEnvelope",
  "sealSleepEnvelopeSigned", "stopSleepIngress",
]) {
  go[name] = (...args: unknown[]) => {
    goCalls.push(name);
    if (name === "createSleepIngress") return Promise.resolve({ handleId: "go-" + goCalls.length, publicKey: "gp", privateKey: "gk" });
    if (name.startsWith("restore")) return Promise.resolve({ handleId: "go-" + goCalls.length, publicKey: "gp" });
    if (name === "sleepIngressAckVersion") return Promise.resolve(2);
    if (name === "drainSleepIngress") return Promise.resolve({ items: [], rejectedCount: 0, lastError: "" });
    if (name === "pullSleepIngressFromRelay") return Promise.resolve({ items: [], rejectedIds: [], rejectedCount: 0, lastError: "", nextCursor: "", hasMore: false, ackedCount: 0, ackError: "" });
    if (name === "postSealedSleepEnvelope") return Promise.resolve({ envelopeId: "", statusCode: 204, queuedAtMs: 1 });
    void args;
    return Promise.resolve("go");
  };
}
vi.mock("@goat/mobile-pen-native", () => go);

interface Deferred<T> { promise: Promise<T>; resolve: (v: T) => void; reject: (e: unknown) => void }
function deferred<T>(): Deferred<T> {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

/** GoatPenRs.Sleep with the state the N1 undo calls act on: a queue with enqueue sequences and drain reservations. */
class FakeRustSleep {
  version = () => 1;
  readonly calls: Array<[string, unknown[]]> = [];
  /** When set, the next call of that name waits for the test before it runs. */
  readonly gates = new Map<string, Deferred<void>>();
  /** When set, the next call of that name runs at once (its effect is in place) and its result waits for the test. */
  readonly afterGates = new Map<string, Deferred<void>>();
  readonly failures = new Map<string, unknown>();
  private nextId = 0;
  private nextSeq = 0;
  private nextToken = 0;
  readonly queues = new Map<string, Array<[number, string]>>();
  readonly reserved = new Map<number, Array<[number, string]>>();

  private async call<T>(name: string, args: unknown[], body: () => T): Promise<T> {
    this.calls.push([name, args]);
    const gate = this.gates.get(name);
    if (gate) {
      this.gates.delete(name);
      await gate.promise;
    }
    const failure = this.failures.get(name);
    if (failure !== undefined) {
      this.failures.delete(name);
      throw failure;
    }
    const result = body();
    const after = this.afterGates.get(name);
    if (after) {
      this.afterGates.delete(name);
      await after.promise;
    }
    return result;
  }
  names(): string[] { return this.calls.map(([n]) => n); }
  create = (...a: unknown[]) => this.call("create", a, () => { const id = "rs-" + ++this.nextId; this.queues.set(id, []); return { handleId: id, publicKey: "rp", privateKey: "rk" }; });
  restore = (...a: unknown[]) => this.call("restore", a, () => { const id = "rs-" + ++this.nextId; this.queues.set(id, []); return { handleId: id, publicKey: "rp" }; });
  exportState = (...a: unknown[]) => this.call("exportState", a, () => "state");
  setLeaseDuration = (...a: unknown[]) => this.call("setLeaseDuration", a, () => undefined);
  releaseLease = (...a: unknown[]) => this.call("releaseLease", a, () => undefined);
  releaseDelivery = (...a: unknown[]) => this.call("releaseDelivery", a, () => 1);
  pinSender = (...a: unknown[]) => this.call("pinSender", a, () => undefined);
  setRequireAuth = (...a: unknown[]) => this.call("setRequireAuth", a, () => undefined);
  enqueue = (h: string, env: string) => this.call("enqueue", [h, env], () => { const seq = ++this.nextSeq; this.queues.get(h)!.push([seq, env]); return seq; });
  withdraw = (h: string, seq: number) => this.call("withdraw", [h, seq], () => { const q = this.queues.get(h)!; const i = q.findIndex(([s]) => s === seq); if (i < 0) return false; q.splice(i, 1); return true; });
  open = (...a: unknown[]) => this.call("open", a, () => "payload");
  drain = (h: string) => this.call("drain", [h], () => { const q = this.queues.get(h)!; const token = ++this.nextToken; this.reserved.set(token, q.splice(0)); return { token, json: JSON.stringify({ items: this.reserved.get(token)!.map(([, e]) => e), rejectedCount: 0, lastError: "" }) }; });
  settleDrain = (h: string, token: number, commit: boolean) => this.call("settleDrain", [h, token, commit], () => { const items = this.reserved.get(token); if (!items) return false; this.reserved.delete(token); if (!commit) { const q = this.queues.get(h)!; q.push(...items); q.sort((a, b) => a[0] - b[0]); } return true; });
  pull = (...a: unknown[]) => this.call("pull", a, () => ({ delivery: 7, json: JSON.stringify({ items: [{ id: "e1", payload: "p", senderPub: "s", envelopeDigest: "d" }], rejectedIds: [], rejectedCount: 0, lastError: "", nextCursor: "", hasMore: false, ackedCount: 0, ackError: "" }) }));
  ack = (...a: unknown[]) => this.call("ack", a, () => 1);
  post = (...a: unknown[]) => this.call("post", a, () => JSON.stringify({ envelopeId: "env", statusCode: 201, queuedAtMs: 5 }));
  seal = (...a: unknown[]) => this.call("seal", a, () => "sealed");
  sealSigned = (...a: unknown[]) => this.call("sealSigned", a, () => "sealed2");
  stop = (...a: unknown[]) => this.call("stop", a, () => true);
}

let rust: FakeRustSleep | null = null;
let rustClass: Record<string, unknown> | null = null;
vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) => (name === "GoatPenRs" ? { Sleep: rustClass ?? rust ?? undefined } : null),
}));

const sleepApi = await import("./penSleepIngress");

const RELAY = { noiseKey: "nk", baseUrl: " https://relay.test ", accountId: "acct", deviceId: "dev" };

interface Harness { kv: HotShellKvStore; foreground: boolean; appState: ((s: string) => void) | null }

function launch(h: Harness, version: number | null = 1): void {
  resetPenServicesSwitchForTests();
  penServicesLaunch({
    kv: h.kv,
    isDurable: () => true,
    now: () => 1_700_000_000_000,
    setTimer: () => 0 as unknown as ReturnType<typeof setTimeout>,
    clearTimer: () => undefined,
    isForeground: () => h.foreground,
    subscribeAppState: (listener) => {
      h.appState = listener;
      return { remove: () => undefined };
    },
    native: () => (version === null ? {} : { Sleep: { version: () => version } }) as PenServicesNative,
    reportError: (e) => { throw e; },
  });
}

function seedSleep(kv: HotShellKvStore, entry: Record<string, unknown>): void {
  kv.setStringSync(PEN_SERVICES_STORAGE_KEY, JSON.stringify({ v: 1, groups: { sleep: { configured: "rust", pending: false, crashes: 0, latchedAtMs: null, activation: 0, ...entry } } }));
}

function rustHarness(): Harness {
  const h: Harness = { kv: createMemoryKvBackend(), foreground: true, appState: null };
  seedSleep(h.kv, {});
  launch(h);
  return h;
}

async function everyCall(handleId: string): Promise<void> {
  await sleepApi.addSleepIngressTrustedSender(handleId, "pub", "nodeid");
  await sleepApi.setSleepIngressRequireAuth(handleId, true);
  await sleepApi.setSleepIngressLeaseDuration(handleId, 1_000);
  await sleepApi.enqueueSleepIngressEnvelope(handleId, "env");
  await sleepApi.openSleepIngressEnvelope(handleId, "env");
  await sleepApi.drainSleepIngress(handleId);
  await sleepApi.pullSleepIngressFromRelay({ handleId, ...RELAY, cursor: "c", limit: 8 });
  await sleepApi.ackSleepIngressRelay({ handleId, ...RELAY, ackIds: ["d"] });
  await sleepApi.releaseSleepIngressLease(handleId, "d");
  await sleepApi.exportSleepIngressState(handleId);
  await sleepApi.postSealedSleepEnvelope({ ...RELAY, envelope: "env" });
  await sleepApi.sealSleepEnvelope("rp", "pt");
  await sleepApi.sealSleepEnvelopeSigned("rp", "nk", "pt");
  await sleepApi.sleepIngressAckVersion();
  await sleepApi.stopSleepIngress(handleId);
}

async function rejection(p: Promise<unknown>): Promise<{ code?: string; reason?: string }> {
  return p.then(() => { throw new Error("expected a rejection"); }, (e: { code?: string; reason?: string }) => e);
}

describe("penSleepIngress routing", () => {
  beforeEach(() => {
    goCalls.length = 0;
    rust = new FakeRustSleep();
    rustClass = null;
    sleepApi.resetPenSleepIngressForTests();
  });
  afterEach(() => {
    resetPenServicesSwitchForTests();
  });

  it("serves Rust by default and writes nothing to the switch's record", async () => {
    const h: Harness = { kv: createMemoryKvBackend(), foreground: true, appState: null };
    launch(h);
    const created = await sleepApi.createSleepIngress();
    await sleepApi.restoreSleepIngressState("state");
    await everyCall(created.handleId);
    expect(rust!.names()).toContain("pinSender");
    expect(goCalls).toEqual([]);
    expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBeNull();
  });

  it("serves a Rust handle entirely on GoatPenRs.Sleep with no GoatPen call", async () => {
    rustHarness();
    const created = await sleepApi.createSleepIngress(32, 4096);
    expect(created).toEqual({ handleId: "rs-1", publicKey: "rp", privateKey: "rk" });
    const pulled = await (async () => {
      await sleepApi.addSleepIngressTrustedSender(created.handleId, "pub", "nodeid");
      return sleepApi.pullSleepIngressFromRelay({ handleId: created.handleId, ...RELAY, limit: 8 });
    })();
    expect(pulled.items[0]).toMatchObject({ id: "e1", envelopeDigest: "d", handleId: "rs-1" });
    await everyCall(created.handleId);
    expect(goCalls).toEqual([]);
    const names = rust!.names();
    for (const name of ["create", "pinSender", "setRequireAuth", "setLeaseDuration", "enqueue", "open", "drain", "settleDrain", "pull", "ack", "releaseLease", "exportState", "post", "seal", "sealSigned", "stop"]) {
      expect(names).toContain(name);
    }
    expect(rust!.calls.find(([n]) => n === "pinSender")![1]).toEqual(["rs-1", "nodeid", "pub"]);
    expect(rust!.calls.find(([n]) => n === "pull")![1][0]).toMatchObject({ baseUrl: "https://relay.test", cursor: "", limit: 8, autoAck: false, timeoutMs: 15_000 });
    expect(rust!.calls.find(([n]) => n === "ack")![1][0]).toMatchObject({ handleId: "rs-1", ackIdsCsv: "d" });
    // A processed drain commits its reservation before returning the items.
    expect(rust!.calls.filter(([n]) => n === "settleDrain").map(([, a]) => a[2])).toEqual([true]);
    const c = penServicesCounters().sleep;
    expect(c.actual).toBe(c.eligible);
    expect(c.success).toBe(c.actual);
    expect(c.fallback).toBe(0);
  });

  it("fails closed when the binary's GoatPenRs.Sleep is older than this JS (version 0) or missing", async () => {
    for (const version of [0, null]) {
      sleepApi.resetPenSleepIngressForTests();
      const h: Harness = { kv: createMemoryKvBackend(), foreground: true, appState: null };
      launch(h, version);
      expect(penServicesLaunch().sleep).toMatchObject({ backend: "disabled", reason: "native-missing" });
      expect(await rejection(sleepApi.createSleepIngress())).toMatchObject({
        code: sleepApi.PEN_SLEEP_RUST_UNAVAILABLE, reason: "native-missing",
      });
      expect(await rejection(sleepApi.sealSleepEnvelope("rp", "pt"))).toMatchObject({ code: sleepApi.PEN_SLEEP_RUST_UNAVAILABLE });
      expect(await rejection(sleepApi.openSleepIngressEnvelope("rs-9", "env"))).toMatchObject({ reason: "unknown-handle" });
    }
    expect(rust!.calls).toEqual([]);
    expect(goCalls).toEqual([]);
  });

  it("rolls back a drain whose result went stale and delivers it after the next foreground", async () => {
    const h = rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    await sleepApi.enqueueSleepIngressEnvelope(handleId, "a");
    const gate = deferred<void>();
    rust!.gates.set("drain", gate);
    const draining = sleepApi.drainSleepIngress(handleId);
    await vi.waitFor(() => expect(rust!.names()).toContain("drain"));
    h.foreground = false;
    h.appState!("background");
    gate.resolve();
    expect(await rejection(draining)).toMatchObject({ code: sleepApi.PEN_SLEEP_STALE });
    expect(rust!.calls.filter(([n]) => n === "settleDrain").map(([, a]) => a[2])).toEqual([false]);
    // The rolled-back item is delivered by the next drain, in the background too (a new Rust activation).
    expect((await sleepApi.drainSleepIngress(handleId)).items).toEqual(["a"]);
    expect(goCalls).toEqual([]);
    expect(penServicesCounters().sleep.stale).toBe(1);
  });

  it("undoes exactly the stale call: an enqueue is withdrawn, a pull's delivery released, a new handle stopped", async () => {
    const h = rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    const retireDuring = async (name: string, call: () => Promise<unknown>) => {
      const gate = deferred<void>();
      rust!.gates.set(name, gate);
      const dispatched = rust!.names().filter((n) => n === name).length;
      const pending = call();
      await vi.waitFor(() => expect(rust!.names().filter((n) => n === name).length).toBe(dispatched + 1));
      h.foreground = false;
      h.appState!("background");
      gate.resolve();
      expect(await rejection(pending)).toMatchObject({ code: sleepApi.PEN_SLEEP_STALE });
      h.foreground = true;
      h.appState!("active");
    };
    await retireDuring("enqueue", () => sleepApi.enqueueSleepIngressEnvelope(handleId, "x"));
    expect(rust!.calls.filter(([n]) => n === "withdraw").map(([, a]) => a)).toEqual([[handleId, 1]]);
    expect(rust!.queues.get(handleId)).toEqual([]);
    await retireDuring("pull", () => sleepApi.pullSleepIngressFromRelay({ handleId, ...RELAY }));
    expect(rust!.calls.filter(([n]) => n === "releaseDelivery").map(([, a]) => a)).toEqual([[handleId, 7]]);
    // An auto-ACK pull whose ACK failed still holds leases: its delivery is released too (consumed ones are gone).
    await retireDuring("pull", () => sleepApi.pullSleepIngressFromRelay({ handleId, ...RELAY, autoAck: true }));
    expect(rust!.calls.filter(([n]) => n === "releaseDelivery")).toHaveLength(2);
    await retireDuring("create", () => sleepApi.createSleepIngress());
    expect(rust!.calls.filter(([n]) => n === "stop").map(([, a]) => a)).toEqual([["rs-2"]]);
    // The stopped handle was never registered: its id is not a handle of this runtime, so the call is refused.
    expect(await rejection(sleepApi.exportSleepIngressState("rs-2"))).toMatchObject({
      code: sleepApi.PEN_SLEEP_RUST_UNAVAILABLE, reason: "unknown-handle",
    });
    expect(goCalls).toEqual([]);
  });

  it("retires a handle whose pin or requireAuth(false) went stale, but keeps one after a stale requireAuth(true)", async () => {
    const h = rustHarness();
    const run = async (name: string, call: (id: string) => Promise<unknown>) => {
      const { handleId } = await sleepApi.createSleepIngress();
      const gate = deferred<void>();
      rust!.gates.set(name, gate);
      const pending = call(handleId);
      await vi.waitFor(() => expect(rust!.names()).toContain(name));
      h.foreground = false;
      h.appState!("background");
      gate.resolve();
      expect(await rejection(pending)).toMatchObject({ code: sleepApi.PEN_SLEEP_STALE });
      h.foreground = true;
      h.appState!("active");
      rust!.calls.length = 0;
      return handleId;
    };
    const pinned = await run("pinSender", (id) => sleepApi.addSleepIngressTrustedSender(id, "pub", "node"));
    expect(await rejection(sleepApi.openSleepIngressEnvelope(pinned, "env"))).toMatchObject({ code: sleepApi.PEN_SLEEP_STALE, reason: "stale-trust" });
    expect(rust!.calls).toEqual([]);
    const relaxed = await run("setRequireAuth", (id) => sleepApi.setSleepIngressRequireAuth(id, false));
    expect(await rejection(sleepApi.openSleepIngressEnvelope(relaxed, "env"))).toMatchObject({ reason: "stale-trust" });
    const strict = await run("setRequireAuth", (id) => sleepApi.setSleepIngressRequireAuth(id, true));
    expect(await sleepApi.openSleepIngressEnvelope(strict, "env")).toBe("payload");
  });

  it("a fatal Rust fault stops (zeroizes) this runtime's Rust handles; new handles start on a new Rust activation", async () => {
    rustHarness();
    const first = await sleepApi.createSleepIngress();
    const second = await sleepApi.createSleepIngress();
    rust!.failures.set("open", Object.assign(new Error("panic"), { code: "ERR_PEN_SLEEP_FATAL" }));
    expect(await rejection(sleepApi.openSleepIngressEnvelope(first.handleId, "env"))).toMatchObject({ code: "ERR_PEN_SLEEP_FATAL" });
    await vi.waitFor(() => expect(rust!.calls.filter(([n]) => n === "stop").map(([, a]) => a[0]).sort()).toEqual(["rs-1", "rs-2"]));
    expect(await rejection(sleepApi.exportSleepIngressState(second.handleId))).toMatchObject({ code: sleepApi.PEN_SLEEP_RUST_UNAVAILABLE, reason: "fatal" });
    const created = await sleepApi.createSleepIngress();
    expect(created.handleId).toBe("rs-3");
    expect(penServicesCounters().sleep.fatal).toBe(1);
    expect(goCalls).toEqual([]);
  });

  it("an unknown native rejection counts as fatal; a refusal does not", async () => {
    rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    rust!.failures.set("open", Object.assign(new Error("bad envelope"), { code: "ERR_PEN_SLEEP_REFUSED" }));
    expect(await rejection(sleepApi.openSleepIngressEnvelope(handleId, "env"))).toMatchObject({ code: "ERR_PEN_SLEEP_REFUSED" });
    expect(penServicesCounters().sleep).toMatchObject({ failure: 1, fatal: 0 });
    rust!.failures.set("open", new TypeError("bridge exploded"));
    await rejection(sleepApi.openSleepIngressEnvelope(handleId, "env"));
    expect(penServicesCounters().sleep.fatal).toBe(1);
  });

  it("a stale fatal latches nothing", async () => {
    const h = rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    const gate = deferred<void>();
    rust!.gates.set("open", gate);
    rust!.failures.set("open", Object.assign(new Error("panic"), { code: "ERR_PEN_SLEEP_FATAL" }));
    const pending = sleepApi.openSleepIngressEnvelope(handleId, "env");
    await vi.waitFor(() => expect(rust!.names()).toContain("open"));
    h.foreground = false;
    h.appState!("background");
    gate.resolve();
    expect(await rejection(pending)).toMatchObject({ code: sleepApi.PEN_SLEEP_STALE });
    h.foreground = true;
    h.appState!("active");
    expect((await sleepApi.createSleepIngress()).handleId.startsWith("rs-")).toBe(true);
    expect(penServicesCounters().sleep.fatal).toBe(0);
  });

  it("ignores the crash marker and latch an older build left: the group runs on Rust and the record stays as it was", async () => {
    const h: Harness = { kv: createMemoryKvBackend(), foreground: true, appState: null };
    seedSleep(h.kv, { pending: true, crashes: 1, activation: 3, latchedAtMs: 9 });
    const before = h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY);
    launch(h);
    expect(penServicesLaunch().sleep).toMatchObject({ backend: "rust", reason: "required" });
    expect((await sleepApi.createSleepIngress()).handleId.startsWith("rs-")).toBe(true);
    expect(h.kv.getStringSync(PEN_SERVICES_STORAGE_KEY)).toBe(before);
  });

  it("creates and serves a Rust handle in the background too (a push wake)", async () => {
    const h = rustHarness();
    h.foreground = false;
    const handle = await sleepApi.createSleepIngress();
    expect(handle.handleId.startsWith("rs-")).toBe(true);
    expect(await sleepApi.openSleepIngressEnvelope(handle.handleId, "env")).toBe("payload");
    await sleepApi.stopSleepIngress(handle.handleId);
    expect(goCalls).toEqual([]);
  });

  it("stops an id this runtime did not record (a JS reload left it in native) on Rust", async () => {
    rustHarness();
    await sleepApi.stopSleepIngress("rs-from-an-earlier-runtime");
    expect(rust!.calls).toEqual([["stop", ["rs-from-an-earlier-runtime"]]]);
  });

  it("stop reaches a Rust handle in the background without a ticket", async () => {
    const h = rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    h.foreground = false;
    h.appState!("background");
    const before = penServicesCounters().sleep.eligible;
    await sleepApi.stopSleepIngress(handleId);
    expect(rust!.names()).toEqual(["create", "stop"]);
    expect(penServicesCounters().sleep.eligible).toBe(before);
  });

  it("fences calls behind an unsettled trust change, so a stale requireAuth(false) never lets an open through", async () => {
    const h = rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    const sentinel = await sleepApi.createSleepIngress();
    const gate = deferred<void>();
    rust!.afterGates.set("setRequireAuth", gate);
    const relaxing = sleepApi.setSleepIngressRequireAuth(handleId, false);
    await vi.waitFor(() => expect(rust!.names()).toContain("setRequireAuth"));
    h.foreground = false;
    h.appState!("background");
    h.foreground = true;
    h.appState!("active");
    // Dispatched in the new activation while the relaxation (already applied natively) is unsettled.
    const opening = sleepApi.openSleepIngressEnvelope(handleId, "unsigned");
    // A call on another handle started after the open takes the same steps in order: once it reaches native, an
    // unfenced open would have too.
    await sleepApi.exportSleepIngressState(sentinel.handleId);
    gate.resolve();
    expect(await rejection(relaxing)).toMatchObject({ code: sleepApi.PEN_SLEEP_STALE });
    expect(await rejection(opening)).toMatchObject({ code: sleepApi.PEN_SLEEP_STALE, reason: "stale-trust" });
    expect(rust!.names()).not.toContain("open");
  });

  it("fences a drain behind an unsettled enqueue, so a stale enqueue is withdrawn before it can be delivered", async () => {
    const h = rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    const sentinel = await sleepApi.createSleepIngress();
    const gate = deferred<void>();
    rust!.afterGates.set("enqueue", gate);
    const enqueuing = sleepApi.enqueueSleepIngressEnvelope(handleId, "stale");
    await vi.waitFor(() => expect(rust!.names()).toContain("enqueue"));
    h.foreground = false;
    h.appState!("background");
    h.foreground = true;
    h.appState!("active");
    const draining = sleepApi.drainSleepIngress(handleId);
    await sleepApi.exportSleepIngressState(sentinel.handleId);
    gate.resolve();
    expect(await rejection(enqueuing)).toMatchObject({ code: sleepApi.PEN_SLEEP_STALE });
    expect((await draining).items).toEqual([]);
  });

  it("a create that settles alongside another call's fatal ends stopped", async () => {
    rustHarness();
    const first = await sleepApi.createSleepIngress();
    const createGate = deferred<void>();
    const openGate = deferred<void>();
    rust!.gates.set("open", openGate);
    rust!.failures.set("open", Object.assign(new Error("panic"), { code: "ERR_PEN_SLEEP_FATAL" }));
    const opening = sleepApi.openSleepIngressEnvelope(first.handleId, "env");
    await vi.waitFor(() => expect(rust!.names()).toContain("open"));
    rust!.gates.set("create", createGate);
    const creating = sleepApi.createSleepIngress();
    await vi.waitFor(() => expect(rust!.names().filter((n) => n === "create")).toHaveLength(2));
    createGate.resolve();
    openGate.resolve();
    await rejection(opening);
    const second = await creating.then((c) => c.handleId, () => null);
    if (second !== null) {
      await vi.waitFor(() => expect(rust!.calls.filter(([n]) => n === "stop").map(([, a]) => a[0])).toContain(second));
      expect(await rejection(sleepApi.exportSleepIngressState(second))).toMatchObject({ code: sleepApi.PEN_SLEEP_RUST_UNAVAILABLE });
    } else {
      expect(rust!.calls.filter(([n]) => n === "stop").map(([, a]) => a[0])).toContain("rs-2");
    }
  });

  it("a drain whose commit fails returns its items and retires only that handle, without a new ticket or a latch", async () => {
    rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    const other = await sleepApi.createSleepIngress();
    await sleepApi.enqueueSleepIngressEnvelope(handleId, "a");
    const realSettle = rust!.settleDrain;
    rust!.settleDrain = (h: string, token: number, commit: boolean) =>
      commit ? Promise.reject(Object.assign(new Error("panic"), { code: "ERR_PEN_SLEEP_FATAL" })) : realSettle(h, token, commit);
    const eligible = penServicesCounters().sleep.eligible;
    expect((await sleepApi.drainSleepIngress(handleId)).items).toEqual(["a"]);
    expect(penServicesCounters().sleep).toMatchObject({ fatal: 0, eligible: eligible + 1 });
    expect(await rejection(sleepApi.openSleepIngressEnvelope(handleId, "env"))).toMatchObject({ code: sleepApi.PEN_SLEEP_RUST_UNAVAILABLE, reason: "uncertain" });
    expect(await sleepApi.openSleepIngressEnvelope(other.handleId, "env")).toBe("payload");
  });

  it("pull and ACK use the handle the caller named when they were called, even if the options object changes", async () => {
    rustHarness();
    const a = await sleepApi.createSleepIngress();
    const b = await sleepApi.createSleepIngress();
    const options = { handleId: a.handleId, ...RELAY };
    const pulling = sleepApi.pullSleepIngressFromRelay(options);
    options.handleId = b.handleId;
    expect((await pulling).items[0]?.handleId).toBe(a.handleId);
    expect(rust!.calls.find(([n]) => n === "pull")![1][0]).toMatchObject({ handleId: a.handleId });
    const ackOptions = { handleId: a.handleId, ...RELAY, ackIds: ["d"] };
    const acking = sleepApi.ackSleepIngressRelay(ackOptions);
    ackOptions.handleId = b.handleId;
    ackOptions.ackIds = ["other"];
    await acking;
    expect(rust!.calls.find(([n]) => n === "ack")![1][0]).toMatchObject({ handleId: a.handleId, ackIdsCsv: "d" });
  });

  it("a stale enqueue whose withdraw fails retires the handle before a waiting drain can deliver it", async () => {
    const h = rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    const sentinel = await sleepApi.createSleepIngress();
    const gate = deferred<void>();
    rust!.afterGates.set("enqueue", gate);
    rust!.failures.set("withdraw", Object.assign(new Error("busy"), { code: "ERR_PEN_SLEEP_REFUSED" }));
    const enqueuing = sleepApi.enqueueSleepIngressEnvelope(handleId, "stale");
    await vi.waitFor(() => expect(rust!.names()).toContain("enqueue"));
    h.foreground = false;
    h.appState!("background");
    h.foreground = true;
    h.appState!("active");
    const draining = sleepApi.drainSleepIngress(handleId);
    await sleepApi.exportSleepIngressState(sentinel.handleId);
    gate.resolve();
    expect(await rejection(enqueuing)).toMatchObject({ code: sleepApi.PEN_SLEEP_STALE });
    expect(await rejection(draining)).toMatchObject({ code: sleepApi.PEN_SLEEP_RUST_UNAVAILABLE, reason: "uncertain" });
    expect(rust!.names()).not.toContain("drain");
  });

  it("a stop that failed natively is retried by the next stop", async () => {
    rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    rust!.failures.set("stop", Object.assign(new Error("busy"), { code: "ERR_PEN_SLEEP_REFUSED" }));
    await rejection(sleepApi.stopSleepIngress(handleId));
    await sleepApi.stopSleepIngress(handleId);
    await sleepApi.stopSleepIngress(handleId);
    expect(rust!.names().filter((n) => n === "stop")).toHaveLength(2);
  });

  it("a stopped Rust handle never falls through to Go", async () => {
    rustHarness();
    const { handleId } = await sleepApi.createSleepIngress();
    await sleepApi.stopSleepIngress(handleId);
    await sleepApi.stopSleepIngress(handleId);
    expect(await rejection(sleepApi.openSleepIngressEnvelope(handleId, "env"))).toMatchObject({ code: sleepApi.PEN_SLEEP_RUST_UNAVAILABLE, reason: "stopped" });
    expect(goCalls).toEqual([]);
  });
});
