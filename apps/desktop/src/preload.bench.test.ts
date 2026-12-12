import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { IPC_CHANNELS } from "./ipcChannels.ts";

// Part 14 P14-0: the preload's bench probe (preload.cts installBenchProbe). It exists only when main's host-info answer
// says bench: true for a trusted page; otherwise the page gets no listener, observer or channel from it.
const source = stripTypeScriptTypes(readFileSync(new URL("./preload.cts", import.meta.url), "utf8"), { mode: "strip" });

class FakeElement {
  textContent = "";
  readonly kind: "composer" | "inside-composer" | "user" | "answer" | "other";
  readonly attrs: Record<string, string>;
  readonly parent: FakeElement | null;
  constructor(kind: FakeElement["kind"], attrs: Record<string, string> = {}, parent: FakeElement | null = null) {
    this.kind = kind;
    this.attrs = attrs;
    this.parent = parent;
  }
  closest(selector: string): FakeElement | null {
    if (!selector.includes("composer-editor")) return null;
    if (this.kind === "composer") return this;
    return this.parent?.closest(selector) ?? null;
  }
  getAttribute(name: string): string | null {
    return this.attrs[name] ?? null;
  }
  focus(): void {
    dom.document.activeElement = this;
  }
  contains(other: unknown): boolean {
    return other === this || (other instanceof FakeElement && other.parent === this);
  }
}

let dom: ReturnType<typeof makeDom>;
function makeDom() {
  const state = {
    clock: 0,
    composer: new FakeElement("composer") as FakeElement | null,
    users: [] as FakeElement[],
    answers: [] as FakeElement[],
    tasks: [] as Array<() => void>,
    windowListeners: [] as Array<{ type: string; fn: (e: unknown) => void; capture: boolean }>,
    observers: [] as Array<{ callback: () => void; target: unknown; options: unknown }>,
  };
  const document = {
    activeElement: null as unknown,
    querySelector: (sel: string) => (sel.includes("composer-editor") ? state.composer : null),
    querySelectorAll: (sel: string) => (sel.includes('"user"') ? [...state.users] : sel.includes('"assistant"') ? [...state.answers] : []),
  };
  const globals = {
    window: { addEventListener: (type: string, fn: (e: unknown) => void, capture?: boolean) => void state.windowListeners.push({ type, fn, capture: capture === true }) },
    document,
    location: { pathname: "/new" },
    Element: FakeElement,
    performance: { now: () => state.clock },
    requestAnimationFrame: (fn: () => void) => void state.tasks.push(fn),
    setTimeout: (fn: () => void) => void state.tasks.push(fn),
    MutationObserver: class {
      readonly callback: () => void;
      constructor(callback: () => void) {
        this.callback = callback;
      }
      observe(target: unknown, options: unknown) {
        state.observers.push({ callback: this.callback, target, options });
      }
      disconnect() {}
    },
  };
  return {
    state, document, globals,
    mutate: () => state.observers.forEach((o) => o.callback()),
    runTasks: () => {
      for (let guard = 0; state.tasks.length > 0 && guard < 1000; guard += 1) (state.tasks.shift() as () => void)();
    },
  };
}

function load(options: { trusted: boolean; bench: boolean; withDom: boolean }) {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const sends: unknown[][] = [];
  const ipcRenderer = {
    sendSync: () => ({
      wsUrl: "ws://127.0.0.1:1/ws", token: "t", status: "ready",
      build: options.trusted ? { commit: "a", branch: "b", builtAt: null, dirty: false } : null,
      ...(options.bench ? { bench: true } : {}),
    }),
    send: (...args: unknown[]) => void sends.push(args),
    invoke: async () => undefined,
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => void listeners.set(name, fn),
    removeListener: () => undefined,
  };
  dom = makeDom();
  runInNewContext(source, {
    require: () => ({ ipcRenderer, contextBridge: { exposeInMainWorld: () => undefined }, webFrame: { getZoomFactor: () => 1 }, webUtils: {} }),
    process: { platform: "darwin", getProcessMemoryInfo: async () => ({ private: 123_456, shared: 1 }) },
    Date,
    ...(options.withDom ? dom.globals : {}),
  });
  // Objects made in the vm context have its prototypes: compare plain copies.
  const benchSends = () => sends.filter((s) => s[0] === IPC_CHANNELS.BENCH_RENDERER).map((s) => JSON.parse(JSON.stringify(s[1])) as unknown);
  return { listeners, sends, benchSends };
}

describe("preload bench probe", () => {
  it("installs nothing without bench mode: no DOM access, no command channel, no report", () => {
    // No window, document or MutationObserver exists in this context: touching one would throw.
    const off = load({ trusted: true, bench: false, withDom: false });
    assert.equal(off.listeners.has(IPC_CHANNELS.BENCH_COMMAND), false);
    assert.deepEqual(off.benchSends(), []);
    const untrusted = load({ trusted: false, bench: true, withDom: false });
    assert.equal(untrusted.listeners.has(IPC_CHANNELS.BENCH_COMMAND), false, "a page main does not trust never gets the probe");
  });

  it("in bench mode reports a usable composer, then times keystrokes and the send on the renderer's clock", async () => {
    const page = load({ trusted: true, bench: true, withDom: true });
    assert.deepEqual(page.benchSends(), [{ kind: "usable" }]);
    assert.deepEqual(dom.state.windowListeners.map((l) => [l.type, l.capture]), [["keydown", true], ["keydown", false]]);
    assert.equal(dom.state.observers.length, 1);
    const [capture, bubble] = dom.state.windowListeners;
    const key = (k: string, at: number, handlerMs: number | null) => {
      const event = { target: new FakeElement("inside-composer", {}, dom.state.composer), key: k, shiftKey: false, isComposing: false, timeStamp: at };
      dom.state.clock = at + 0.25;
      capture?.fn(event);
      dom.state.clock += handlerMs ?? 0;
      if (handlerMs !== null) bubble?.fn(event);
    };
    key("h", 100, 1.5);
    dom.state.clock = 112;
    dom.runTasks();
    key("i", 120, null); // stopPropagation: never bubbles back to the window
    key("x", 130, 0.75);
    // A keydown outside the composer is not timed.
    capture?.fn({ target: new FakeElement("other"), key: "y", timeStamp: 140 });
    // Enter sends: the thread and the first word are timed from its timeStamp.
    key("Enter", 200, 2);
    dom.state.clock = 230;
    dom.mutate();
    assert.equal(page.benchSends().length, 1, "no user row yet");
    (dom.globals.location as { pathname: string }).pathname = "/env/thr_1";
    dom.state.users.push(new FakeElement("user"));
    dom.state.clock = 261.5;
    dom.mutate();
    const answer = new FakeElement("answer");
    dom.state.answers.push(answer);
    dom.state.clock = 300;
    dom.mutate();
    answer.textContent = " Hello";
    dom.state.clock = 412.75;
    dom.mutate();
    dom.mutate();
    assert.deepEqual(page.benchSends().slice(1), [{ kind: "thread-created", sinceSendMs: 61.5 }, { kind: "first-word", sinceSendMs: 212.75 }]);
    page.listeners.get(IPC_CHANNELS.BENCH_COMMAND)?.({}, { op: "flush-keys" });
    dom.state.clock = 500;
    dom.runTasks();
    const timings = page.benchSends().at(-1) as { kind: string; handlerMs: number[]; frameMs: number[]; missed: number };
    assert.equal(timings.kind, "key-timings");
    assert.deepEqual(timings.handlerMs, [1.5, 0.75, 2], "capture to bubble at the window, composer keys only");
    assert.equal(timings.missed, 1, "the keydown that never bubbled back");
    assert.deepEqual(timings.frameMs, [12, 380, 370, 300], "keydown timeStamp to the task after the next frame");
    page.listeners.get(IPC_CHANNELS.BENCH_COMMAND)?.({}, { op: "sample-memory" });
    await new Promise((done) => setImmediate(done));
    assert.deepEqual(page.benchSends().at(-1), { kind: "memory", privateKb: 123_456 });
  });

  it("focus-composer focuses the composer, or says why it cannot", () => {
    const page = load({ trusted: true, bench: true, withDom: true });
    page.listeners.get(IPC_CHANNELS.BENCH_COMMAND)?.({}, { op: "focus-composer" });
    assert.deepEqual(page.benchSends().at(-1), { kind: "focused", ok: true, reason: "" });
    assert.equal(dom.document.activeElement, dom.state.composer);
    dom.state.composer = new FakeElement("composer", { "aria-disabled": "true" });
    page.listeners.get(IPC_CHANNELS.BENCH_COMMAND)?.({}, { op: "focus-composer" });
    assert.deepEqual(page.benchSends().at(-1), { kind: "focused", ok: false, reason: "the composer is disabled" });
    dom.state.composer = null;
    page.listeners.get(IPC_CHANNELS.BENCH_COMMAND)?.({}, { op: "focus-composer" });
    assert.deepEqual(page.benchSends().at(-1), { kind: "focused", ok: false, reason: "no composer on screen" });
  });

  it("waits for an enabled composer and a ready host before calling the window usable", () => {
    dom = makeDom();
    const page = load({ trusted: true, bench: true, withDom: true });
    assert.deepEqual(page.benchSends(), [{ kind: "usable" }]);
    const disabled = makeDom();
    disabled.state.composer = new FakeElement("composer", { "aria-disabled": "true" });
    // Re-run with the disabled composer in place before the probe installs.
    const listeners = new Map<string, unknown>();
    const sends: unknown[][] = [];
    runInNewContext(source, {
      require: () => ({
        ipcRenderer: {
          sendSync: () => ({ wsUrl: "ws://x", token: "t", build: { commit: "a", branch: "b", builtAt: null, dirty: false }, bench: true }),
          send: (...args: unknown[]) => void sends.push(args), invoke: async () => undefined,
          on: (name: string, fn: unknown) => void listeners.set(name, fn), removeListener: () => undefined,
        },
        contextBridge: { exposeInMainWorld: () => undefined }, webFrame: {}, webUtils: {},
      }),
      process: { platform: "darwin" }, Date, ...disabled.globals,
    });
    assert.deepEqual(sends.filter((s) => s[0] === IPC_CHANNELS.BENCH_RENDERER), []);
    disabled.state.composer = new FakeElement("composer");
    disabled.mutate();
    assert.deepEqual(sends.filter((s) => s[0] === IPC_CHANNELS.BENCH_RENDERER).map((s) => JSON.parse(JSON.stringify(s[1])) as unknown), [{ kind: "usable" }]);
  });
});

