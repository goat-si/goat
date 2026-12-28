import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { type BenchProbeDom, type BenchProbeElement, installBenchProbe } from "./benchProbe.ts";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { preloadRequire } from "../testing/preloadRequire.ts";

// Part 14 P14-0: the preload's bench probe (bench/benchProbe.ts). The preload loads and installs it only when main's
// host-info answer says bench: true for a trusted page; otherwise the page gets no listener, observer or channel.
const source = stripTypeScriptTypes(readFileSync(new URL("../preload.cts", import.meta.url), "utf8"), { mode: "strip" });

function loadPreload(options: { trusted: boolean; bench: boolean }) {
  const required: string[] = [];
  const installs: unknown[][] = [];
  const listeners = new Map<string, unknown>();
  const ipcRenderer = {
    sendSync: () => ({
      wsUrl: "ws://127.0.0.1:1/ws", token: "t",
      build: options.trusted ? { commit: "a", branch: "b", builtAt: null, dirty: false } : null,
      ...(options.bench ? { bench: true } : {}),
    }),
    send: () => undefined,
    invoke: async () => undefined,
    on: (name: string, fn: unknown) => void listeners.set(name, fn),
    removeListener: () => undefined,
  };
  const electron = { ipcRenderer, contextBridge: { exposeInMainWorld: () => undefined }, webFrame: {}, webUtils: {} };
  const loadBundled = preloadRequire(() => electron);
  runInNewContext(source, {
    require: (id: string) => {
      required.push(id);
      if (id.includes("benchProbe")) return { installPreloadBenchProbe: (...args: unknown[]) => void installs.push(args) };
      return loadBundled(id);
    },
    process: { platform: "darwin" },
    Date,
  });
  return { required, installs, listeners };
}

describe("preload: bench probe gate", () => {
  it("loads nothing for bench mode on a normal launch", () => {
    const page = loadPreload({ trusted: true, bench: false });
    // A trusted page also gets its bundled bridges (testing/preloadRequire.ts); nothing for bench mode.
    assert.deepEqual(page.required, ["electron", "./window/panelZoomPreload.ts", "./updates/readySnoozePreload.ts", "./window/savedDownloadsPreload.ts", "./cua/autoStagePreload.ts", "./security/docViewerPreload.ts"]);
    assert.deepEqual(page.installs, []);
    assert.equal(page.listeners.has(IPC_CHANNELS.BENCH_COMMAND), false);
  });

  it("installs the probe for a trusted page in bench mode, never for an untrusted one", () => {
    const page = loadPreload({ trusted: true, bench: true });
    assert.deepEqual(page.required, ["electron", "./bench/benchProbe.ts", "./window/panelZoomPreload.ts", "./updates/readySnoozePreload.ts", "./window/savedDownloadsPreload.ts", "./cua/autoStagePreload.ts", "./security/docViewerPreload.ts"]);
    assert.equal(page.installs.length, 1);
    const [, hostStatus] = page.installs[0] as [unknown, () => string];
    assert.equal(hostStatus(), "ready", "the probe reads the preload's own host endpoint");
    const untrusted = loadPreload({ trusted: false, bench: true });
    assert.deepEqual(untrusted.installs, []);
    assert.deepEqual(untrusted.required, ["electron"]);
  });
});

class FakeElement implements BenchProbeElement {
  textContent: string | null = "";
  /** An assistant row's answer body ([data-thread-find-text="true"]); null until the message has text. */
  body: FakeElement | null = null;
  readonly composer: boolean;
  readonly attrs: Record<string, string>;
  readonly parent: FakeElement | null;
  constructor(composer: boolean, attrs: Record<string, string> = {}, parent: FakeElement | null = null) {
    this.composer = composer;
    this.attrs = attrs;
    this.parent = parent;
  }
  closest(selector: string): unknown {
    if (!selector.includes("composer-editor")) return null;
    return this.composer ? this : (this.parent?.closest(selector) ?? null);
  }
  querySelector(selector: string): FakeElement | null {
    return selector === '[data-thread-find-text="true"]' ? this.body : null;
  }
  getAttribute(name: string): string | null {
    return this.attrs[name] ?? null;
  }
  focus(): void {
    page.active = this;
  }
  contains(other: unknown): boolean {
    return other === this || (other instanceof FakeElement && other.parent === this);
  }
}

let page: ReturnType<typeof makePage>;
function makePage(hostStatus = "ready") {
  const state = {
    clock: 0, path: "/new", active: null as unknown, hostStatus,
    composer: new FakeElement(true) as FakeElement | null,
    users: [] as FakeElement[], answers: [] as FakeElement[],
    frames: [] as Array<() => void>, windowListeners: [] as Array<{ fn: (e: KeyboardEvent) => void; capture: boolean }>,
    onChange: [] as Array<() => void>, sends: [] as unknown[], commands: null as ((event: unknown, payload: unknown) => void) | null,
    hostChange: [] as Array<() => void>,
  };
  const dom: BenchProbeDom = {
    addWindowListener: (_type, fn, capture) => void state.windowListeners.push({ fn, capture }),
    querySelector: (sel) => (sel.includes("composer-editor") ? state.composer : null),
    querySelectorAll: (sel) => (sel.includes('"user"') ? [...state.users] : sel.includes('"assistant"') ? [...state.answers] : []),
    activeElement: () => state.active,
    pathname: () => state.path,
    now: () => state.clock,
    afterNextFrame: (run) => void state.frames.push(run),
    observe: (onChange) => void state.onChange.push(onChange),
    isElement: (value): value is BenchProbeElement => value instanceof FakeElement,
  };
  installBenchProbe({
    ipc: { send: (channel, payload) => void state.sends.push([channel, payload]), on: (channel, fn) => { if (channel === IPC_CHANNELS.BENCH_COMMAND) state.commands = fn; } },
    hostStatus: () => state.hostStatus,
    onHostChange: (fn) => void state.hostChange.push(fn),
    memory: async () => ({ private: 123_456 }),
    dom,
  });
  return Object.assign(state, {
    reports: () => state.sends.filter((s) => (s as unknown[])[0] === IPC_CHANNELS.BENCH_RENDERER).map((s) => (s as unknown[])[1]),
    mutate: () => state.onChange.forEach((fn) => fn()),
    runFrames: () => state.frames.splice(0).forEach((fn) => fn()),
    command: (op: string) => state.commands?.({}, { op }),
  });
}

describe("bench probe", () => {
  it("reports a usable composer once the host is ready, then times keystrokes and the send on the renderer's clock", async () => {
    page = makePage();
    assert.deepEqual(page.reports(), [{ kind: "usable" }]);
    assert.deepEqual(page.windowListeners.map((l) => l.capture), [true, false]);
    const [capture, bubble] = page.windowListeners;
    const key = (k: string, at: number, handlerMs: number | null) => {
      const event = { target: new FakeElement(false, {}, page.composer), key: k, shiftKey: false, isComposing: false, timeStamp: at } as unknown as KeyboardEvent;
      page.clock = at + 0.25;
      capture?.fn(event);
      page.clock += handlerMs ?? 0;
      if (handlerMs !== null) bubble?.fn(event);
    };
    key("h", 100, 1.5);
    page.clock = 112;
    page.runFrames();
    key("i", 120, null); // stopPropagation: never bubbles back to the window
    key("x", 130, 0.75);
    capture?.fn({ target: new FakeElement(false), key: "y", timeStamp: 140 } as unknown as KeyboardEvent);
    key("Enter", 200, 2);
    page.clock = 230;
    page.mutate();
    assert.equal(page.reports().length, 1, "no user row yet");
    page.path = "/env/thr_1";
    page.users.push(new FakeElement(false));
    page.clock = 261.5;
    page.mutate();
    // A real assistant row mounts with its hidden "GOAT" author heading and no answer body while it streams nothing.
    const answer = new FakeElement(false);
    answer.textContent = "GOAT";
    page.answers.push(answer);
    page.clock = 300;
    page.mutate();
    answer.body = new FakeElement(false);
    answer.body.textContent = "";
    page.clock = 350;
    page.mutate();
    answer.body.textContent = " Hello";
    answer.textContent = "GOAT Hello";
    page.clock = 412.75;
    page.mutate();
    page.mutate();
    assert.deepEqual(page.reports().slice(1), [{ kind: "thread-created", sinceSendMs: 61.5 }, { kind: "first-word", sinceSendMs: 212.75 }]);
    page.command("flush-keys");
    page.clock = 500;
    page.runFrames();
    page.runFrames();
    const timings = page.reports().at(-1) as { kind: string; handlerMs: number[]; frameMs: number[]; missed: number };
    assert.equal(timings.kind, "key-timings");
    assert.deepEqual(timings.handlerMs, [1.5, 0.75, 2], "capture to bubble at the window, composer keys only");
    assert.equal(timings.missed, 1, "the keydown that never bubbled back");
    assert.deepEqual(timings.frameMs, [12, 380, 370, 300], "keydown timeStamp to the task after the next frame");
    page.command("sample-memory");
    await new Promise((done) => setImmediate(done));
    assert.deepEqual(page.reports().at(-1), { kind: "memory", privateKb: 123_456 });
  });

  it("an answer already on screen before the send is not the first word", () => {
    page = makePage();
    const old = new FakeElement(false);
    old.body = new FakeElement(false);
    old.body.textContent = "an earlier answer";
    page.answers.push(old);
    const [capture] = page.windowListeners;
    page.clock = 10;
    capture?.fn({ target: page.composer, key: "Enter", shiftKey: false, isComposing: false, timeStamp: 10 } as unknown as KeyboardEvent);
    page.mutate();
    assert.ok(!page.reports().some((r) => (r as { kind: string }).kind === "first-word"));
    // "(empty response)" is what a finished answer with no text shows: not a word either.
    const empty = new FakeElement(false);
    empty.body = new FakeElement(false);
    empty.body.textContent = "(empty response)";
    page.answers.push(empty);
    page.mutate();
    assert.ok(!page.reports().some((r) => (r as { kind: string }).kind === "first-word"));
  });

  it("waits for an enabled composer and a ready host before calling the window usable", () => {
    page = makePage("pending");
    assert.deepEqual(page.reports(), []);
    page.hostStatus = "ready";
    page.composer = new FakeElement(true, { "aria-disabled": "true" });
    page.hostChange.forEach((fn) => fn());
    assert.deepEqual(page.reports(), [], "a disabled composer is not usable");
    page.composer = new FakeElement(true);
    page.mutate();
    assert.deepEqual(page.reports(), [{ kind: "usable" }]);
  });

  it("focus-composer focuses the composer, or says why it cannot", () => {
    page = makePage();
    page.command("focus-composer");
    assert.deepEqual(page.reports().at(-1), { kind: "focused", ok: true, reason: "" });
    assert.equal(page.active, page.composer);
    page.composer = new FakeElement(true, { "aria-disabled": "true" });
    page.command("focus-composer");
    assert.deepEqual(page.reports().at(-1), { kind: "focused", ok: false, reason: "the composer is disabled" });
    page.composer = null;
    page.command("focus-composer");
    assert.deepEqual(page.reports().at(-1), { kind: "focused", ok: false, reason: "no composer on screen" });
  });
});

