// Tests for the sandboxed browser guest preload:
// 1. Inlined IPC channel names match GuestProtocol.ts and only "electron" is required.
// 2. IME composition handling for Korean Hangul, Japanese Hiragana/Kanji, Chinese Pinyin,
//    Backspace during composition, and post-compositionend Enter commit guards.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import vm from "node:vm";
import ts from "typescript";
import * as GuestProtocol from "./GuestProtocol.ts";

interface RecordedIpcMessage {
  readonly channel: string;
  readonly payload: unknown;
}

interface PreloadHarness {
  readonly sent: RecordedIpcMessage[];
  readonly sentToHost: RecordedIpcMessage[];
  readonly sendSyncCalls: RecordedIpcMessage[];
  /** The page's own world, where executeInMainWorld runs. */
  readonly page: vm.Context;
  readonly dispatchIpc: (channel: string, ...args: unknown[]) => void;
  readonly dispatchWindow: (type: string, event: Record<string, unknown>) => void;
  readonly emitPaint: (name: string) => void;
  readonly flushTimers: () => void;
  readonly advanceTime: (ms: number) => void;
  readonly overlayHosts: () => ReadonlyArray<FakeDomElement>;
}

interface FakeDomElement {
  readonly tagName: string;
  readonly attributes: Map<string, string>;
  readonly style: Record<string, string>;
  readonly children: FakeDomElement[];
  readonly listeners: Map<string, Array<(event: Record<string, unknown>) => void>>;
  className: string;
  type: string;
  value: string;
  placeholder: string;
  textContent: string;
  parentElement: FakeDomElement | null;
  shadowRoot: FakeDomElement | null;
  shadowMode: string | null;
  removed: boolean;
  readonly setAttribute: (name: string, val: string) => void;
  readonly getAttribute: (name: string) => string | null;
  readonly hasAttribute: (name: string) => boolean;
  readonly append: (...nodes: FakeDomElement[]) => void;
  readonly remove: () => void;
  readonly attachShadow: (init?: { readonly mode?: string }) => FakeDomElement;
  readonly addEventListener: (type: string, fn: (event: Record<string, unknown>) => void) => void;
  readonly dispatch: (type: string, event?: Record<string, unknown>) => void;
  readonly focus: () => void;
  readonly getBoundingClientRect: () => { left: number; top: number; width: number; height: number };
  readonly cloneNode: () => FakeDomElement;
  readonly querySelectorAll: (selector: string) => FakeDomElement[];
  readonly outerHTML: string;
}

function makeFakeElement(tag: string, attrs: Record<string, string> = {}, rect = { left: 20, top: 40, width: 120, height: 36 }): FakeDomElement {
  const attributes = new Map<string, string>(Object.entries(attrs));
  const children: FakeDomElement[] = [];
  const listeners = new Map<string, Array<(event: Record<string, unknown>) => void>>();
  const el: FakeDomElement = {
    tagName: tag.toUpperCase(),
    attributes,
    style: {},
    children,
    listeners,
    className: attrs["class"] ?? "",
    type: attrs["type"] ?? "",
    value: attrs["value"] ?? "",
    placeholder: "",
    textContent: "",
    parentElement: null,
    shadowRoot: null,
    shadowMode: null,
    removed: false,
    setAttribute(name: string, val: string) {
      attributes.set(name, val);
    },
    getAttribute(name: string) {
      return attributes.get(name) ?? null;
    },
    hasAttribute(name: string) {
      return attributes.has(name);
    },
    append(...nodes: FakeDomElement[]) {
      for (const node of nodes) {
        node.parentElement = el;
        node.removed = false;
        children.push(node);
      }
    },
    remove() {
      el.removed = true;
      if (el.parentElement) {
        const idx = el.parentElement.children.indexOf(el);
        if (idx >= 0) el.parentElement.children.splice(idx, 1);
        el.parentElement = null;
      }
    },
    attachShadow(init?: { readonly mode?: string }) {
      const shadow = makeFakeElement("shadow-root");
      el.shadowRoot = shadow;
      el.shadowMode = init?.mode ?? null;
      return shadow;
    },
    addEventListener(type: string, fn: (event: Record<string, unknown>) => void) {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
    dispatch(type: string, event: Record<string, unknown> = {}) {
      const evt = {
        isTrusted: true,
        preventDefault: () => undefined,
        stopPropagation: () => undefined,
        stopImmediatePropagation: () => undefined,
        ...event,
      };
      for (const fn of listeners.get(type) ?? []) fn(evt);
    },
    focus() {},
    getBoundingClientRect: () => rect,
    cloneNode() {
      const copy = makeFakeElement(tag, Object.fromEntries(attributes.entries()), rect);
      copy.textContent = el.textContent;
      for (const child of children) copy.append(child.cloneNode());
      return copy;
    },
    querySelectorAll(selector: string) {
      const wanted = selector.split(",").map((s) => s.trim().toLowerCase());
      const found: FakeDomElement[] = [];
      const walk = (node: FakeDomElement) => {
        for (const child of node.children) {
          if (wanted.includes(child.tagName.toLowerCase())) found.push(child);
          walk(child);
        }
      };
      walk(el);
      return found;
    },
    get outerHTML() {
      const attrStr = [...attributes.entries()].map(([k, v]) => ` ${k}="${v}"`).join("");
      const inner = children.length > 0 ? children.map((c) => c.outerHTML).join("") : el.textContent;
      return `<${tag.toLowerCase()}${attrStr}>${inner}</${tag.toLowerCase()}>`;
    },
  };
  return el;
}

const loadGuestPreload = (options?: Parameters<typeof loadPreload>[1]): PreloadHarness => loadPreload("guestPreload.cts", options);

function loadPreload(file: string, options?: {
  readonly hoverTarget?: FakeDomElement;
  readonly paintEntries?: ReadonlyArray<{ name: string }>;
  readonly onSendSync?: (channel: string, payload: unknown) => unknown;
}): PreloadHarness {
  const transpile = (name: string) =>
    ts.transpileModule(readFileSync(new URL("./" + name, import.meta.url), "utf8"), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
    });
  const transpiled = transpile(file);

  const sent: RecordedIpcMessage[] = [];
  const sentToHost: RecordedIpcMessage[] = [];
  const sendSyncCalls: RecordedIpcMessage[] = [];
  // Electron's guest page: Window is the window's class, and prompt() is an own property that throws.
  const page = vm.createContext({});
  vm.runInContext("globalThis.window = globalThis; globalThis.Window = class Window {}; Object.setPrototypeOf(globalThis, Window.prototype); window.prompt = () => { throw new Error('prompt() is not supported.'); };", page);
  const ipcListeners = new Map<string, Array<(...args: unknown[]) => void>>();
  const windowListeners = new Map<string, Array<(event: Record<string, unknown>) => void>>();
  let nextTimerId = 1;
  let nowMs = 10_000;
  const timers = new Map<number, () => void>();
  let paintCallback: ((entries: { getEntries: () => Array<{ name: string }> }) => void) | undefined;
  class FakePerformanceObserver {
    static supportedEntryTypes = ["paint"];
    constructor(callback: typeof paintCallback) { paintCallback = callback; }
    observe() {}
  }

  const electronMock = {
    contextBridge: {
      // As Electron does it: the function's source text runs in the page's world.
      executeInMainWorld: ({ func, args }: { func: (...args: unknown[]) => unknown; args?: unknown[] }) =>
        (vm.runInContext("(" + func.toString() + ")", page) as typeof func)(...(args ?? [])),
    },
    ipcRenderer: {
      send: (channel: string, payload?: unknown) => {
        // Clone across VM realm boundaries just as Electron IPC structured-clones messages.
        sent.push({ channel, payload: structuredClone(payload) });
      },
      sendSync: (channel: string, payload?: unknown) => {
        const cloned = structuredClone(payload);
        sendSyncCalls.push({ channel, payload: cloned });
        return options?.onSendSync ? options.onSendSync(channel, cloned) : null;
      },
      sendToHost: (channel: string, payload?: unknown) => {
        sentToHost.push({ channel, payload: structuredClone(payload) });
      },
      on: (channel: string, listener: (...args: unknown[]) => void) => {
        const list = ipcListeners.get(channel) ?? [];
        list.push(listener);
        ipcListeners.set(channel, list);
      },
    },
  };

  const documentElement = makeFakeElement("html");
  class MockDate extends Date {
    constructor(value?: number) {
      super(value ?? nowMs);
    }
    static override now(): number {
      return nowMs;
    }
  }

  const sandbox = {
    Date: MockDate,
    Element: Object,
    PerformanceObserver: FakePerformanceObserver,
    performance: { getEntriesByType: (type: string) => type === "paint" ? options?.paintEntries ?? [] : [] },
    require: (specifier: string) => {
      if (specifier === "electron") return electronMock;
      // The bundler inlines the preload's own module.
      assert.equal(specifier, "./syncPromptBridge.ts");
      const exports: Record<string, unknown> = {};
      vm.runInNewContext(transpile("syncPromptBridge.ts").outputText, { exports });
      return exports;
    },
    window: {
      devicePixelRatio: 1,
      innerWidth: 1280,
      innerHeight: 720,
      location: { href: "https://app.example.test/settings" },
      getComputedStyle: () => ({
        getPropertyValue: (prop: string) => (prop === "display" ? "flex" : prop === "color" ? "rgb(0, 0, 0)" : ""),
      }),
      addEventListener: (type: string, listener: (event: Record<string, unknown>) => void) => {
        const list = windowListeners.get(type) ?? [];
        list.push(listener);
        windowListeners.set(type, list);
      },
      removeEventListener: (type: string, listener: (event: Record<string, unknown>) => void) => {
        const list = windowListeners.get(type);
        if (!list) return;
        const idx = list.indexOf(listener);
        if (idx >= 0) list.splice(idx, 1);
      },
    },
    document: {
      title: "Settings",
      documentElement,
      createElement: (tag: string) => makeFakeElement(tag),
      elementFromPoint: () => options?.hoverTarget ?? null,
      querySelector: () => null,
    },
    requestAnimationFrame: (callback: () => void) => {
      const id = nextTimerId++;
      timers.set(id, callback);
      return id;
    },
    cancelAnimationFrame: (id: number) => {
      timers.delete(id);
    },
    setTimeout: (callback: () => void) => {
      const id = nextTimerId++;
      timers.set(id, callback);
      return id;
    },
    clearTimeout: (id: number) => {
      timers.delete(id);
    },
  };

  vm.runInNewContext(transpiled.outputText, sandbox, { filename: "guestPreload.cts" });

  return {
    sent,
    sentToHost,
    sendSyncCalls,
    page,
    emitPaint: (name) => paintCallback?.({ getEntries: () => [{ name }] }),
    dispatchIpc: (channel, ...args) => {
      for (const listener of ipcListeners.get(channel) ?? []) {
        listener({}, ...args);
      }
    },
    dispatchWindow: (type, event) => {
      for (const listener of [...(windowListeners.get(type) ?? [])]) {
        listener(event);
      }
    },
    flushTimers: () => {
      while (timers.size > 0) {
        const entries = [...timers.entries()];
        timers.clear();
        for (const [, callback] of entries) callback();
      }
    },
    advanceTime: (ms: number) => {
      nowMs += ms;
    },
    overlayHosts: () =>
      documentElement.children.filter((child) => child.hasAttribute("data-goat-preview-picker")),
  };
}

const keyEvent = (over: Record<string, unknown> = {}): Record<string, unknown> => ({
  isTrusted: true,
  repeat: false,
  isComposing: false,
  defaultPrevented: false,
  key: "a",
  code: "KeyA",
  keyCode: 65,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  ...over,
});

describe("guestPreload", () => {
  it("returns buffered paint entries only for a valid main-process request", () => {
    const harness = loadGuestPreload({ paintEntries: [{ name: "first-paint" }, { name: "first-contentful-paint" }] });
    harness.dispatchIpc(GuestProtocol.REQUEST_PAINT_CHANNEL, "invalid");
    harness.emitPaint("first-paint");
    assert.equal(harness.sent.length, 0);
    harness.dispatchIpc(GuestProtocol.REQUEST_PAINT_CHANNEL, 17);
    assert.deepEqual(harness.sent, [
      { channel: GuestProtocol.FIRST_PAINT_CHANNEL, payload: { name: "first-paint", request: 17 } },
      { channel: GuestProtocol.FIRST_PAINT_CHANNEL, payload: { name: "first-contentful-paint", request: 17 } },
    ]);
    harness.emitPaint("first-contentful-paint");
    assert.deepEqual(harness.sent.at(-1), { channel: GuestProtocol.FIRST_PAINT_CHANNEL, payload: { name: "first-contentful-paint", request: 17 } });
  });
  it("uses the GuestProtocol.ts channel names", () => {
    const source = readFileSync(new URL("./guestPreload.cts", import.meta.url), "utf8");
    const bridge = readFileSync(new URL("./syncPromptBridge.ts", import.meta.url), "utf8");
    const inlined = Object.fromEntries(
      [...(source + bridge).matchAll(/^const ([A-Z_]+_CHANNEL) = "([^"]+)";$/gmu)].map((match) => [match[1], match[2]]),
    );
    assert.deepEqual(Object.keys(inlined).sort(), [
      "ANNOTATION_CAPTURED_CHANNEL",
      "ANNOTATION_SEND_ENABLED_CHANNEL",
      "ANNOTATION_THEME_CHANNEL",
      "CANCEL_PICK_CHANNEL",
      "ELEMENT_PICKED_CHANNEL",
      "FIRST_PAINT_CHANNEL",
      "HUMAN_INPUT_CHANNEL",
      "PAGE_UNHANDLED_SHORTCUT_CHANNEL",
      "POINTER_DOWN_HOST_CHANNEL",
      "PREVIEW_SYNC_PROMPT_CHANNEL",
      "RECORDING_CURSOR_CHANNEL",
      "RECORDING_INPUT_CHANNEL",
      "REQUEST_PAINT_CHANNEL",
      "START_PICK_CHANNEL",
      "THUMB_PRESS_CHANNEL",
    ]);
    for (const [name, value] of Object.entries(inlined)) {
      assert.equal(value, (GuestProtocol as Record<string, string>)[name], name);
    }
    // Nothing but electron may be required by a sandboxed preload.
    assert.deepEqual([...source.matchAll(/require\("([^"]+)"\)/gu)].map((match) => match[1]), ["electron", "./syncPromptBridge.ts"]);
  });

  it("keeps human control alive via composition events without emitting raw keydowns during Korean Hangul (안세영)", () => {
    const harness = loadGuestPreload();

    // First Jamo keydown can arrive as Process/229 right before compositionstart.
    harness.dispatchWindow("keydown", keyEvent({ key: "Process", code: "KeyD", keyCode: 229, isComposing: false }));
    assert.deepEqual(harness.sent, []);

    harness.dispatchWindow("compositionstart", { isTrusted: true, data: "" });

    // Remaining Jamo keystrokes for ㅇ ㅏ ㄴ ㅅ ㅔ ㅇ ㅕ ㅇ must not emit raw keydowns or shortcuts.
    for (const [code, key] of [
      ["KeyK", "Process"],
      ["KeyS", "Process"],
      ["KeyT", "Process"],
      ["KeyP", "Process"],
      ["KeyD", "Process"],
      ["KeyU", "Process"],
      ["KeyD", "Process"],
    ] as const) {
      harness.dispatchWindow("keydown", keyEvent({ key, code, keyCode: 229, isComposing: true }));
      harness.dispatchWindow("keyup", keyEvent({ key, code, keyCode: 229, isComposing: true }));
    }

    // Only the initial compositionstart keepalive fired; zero raw keydown IPC mid-composition.
    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
    ]);

    // Commit syllable sequence.
    harness.dispatchWindow("compositionend", { isTrusted: true, data: "안세영" });
    harness.flushTimers();

    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
    ]);
  });

  it("handles Japanese Hiragana/Kanji (にほんご -> 日本語) Enter commit in both event orders without double-firing", () => {
    // Order A: keydown(Enter, isComposing=true) -> compositionend -> keyup(Enter)
    const orderA = loadGuestPreload();
    orderA.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    for (const ch of ["n", "i", "h", "o", "n", "g", "o"]) {
      orderA.dispatchWindow(
        "keydown",
        keyEvent({ key: "Process", code: `Key${ch.toUpperCase()}`, keyCode: 229, isComposing: true }),
      );
    }
    orderA.dispatchWindow("keydown", keyEvent({ key: " ", code: "Space", keyCode: 229, isComposing: true }));
    orderA.dispatchWindow("keydown", keyEvent({ key: "Enter", code: "Enter", keyCode: 229, isComposing: true }));
    assert.deepEqual(orderA.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
    ]);

    orderA.dispatchWindow("compositionend", { isTrusted: true, data: "日本語" });
    orderA.dispatchWindow("keyup", keyEvent({ key: "Enter", code: "Enter", keyCode: 13, isComposing: false }));
    orderA.flushTimers();

    assert.deepEqual(orderA.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
    ]);

    // Order B (post-compositionend paired Enter): compositionend -> keydown(Enter, isComposing=false) -> keyup(Enter)
    const orderB = loadGuestPreload();
    orderB.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    orderB.dispatchWindow("keydown", keyEvent({ key: "Process", code: "KeyN", keyCode: 229, isComposing: true }));
    orderB.dispatchWindow("compositionend", { isTrusted: true, data: "日本語" });
    orderB.dispatchWindow("keydown", keyEvent({ key: "Enter", code: "Enter", keyCode: 13, isComposing: false }));
    orderB.dispatchWindow("keyup", keyEvent({ key: "Enter", code: "Enter", keyCode: 13, isComposing: false }));
    orderB.flushTimers();

    // Paired Enter does not double-fire a raw keydown or forward shortcuts.
    assert.deepEqual(orderB.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
    ]);

    // A subsequent standalone Enter press after keyup is reported normally.
    orderB.dispatchWindow("keydown", keyEvent({ key: "Enter", code: "Enter", keyCode: 13, isComposing: false }));
    orderB.flushTimers();
    assert.deepEqual(orderB.sent.at(-1), {
      channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
      payload: { kind: "key", key: "Enter", code: "Enter", sentAt: 10_000 },
    });
  });

  it("stamps a press report with when the page saw it", () => {
    const pointer = loadGuestPreload();
    pointer.dispatchWindow("pointerdown", { isTrusted: true, clientX: 12, clientY: 34, button: 0 });
    assert.deepEqual(
      pointer.sent.find((entry) => entry.channel === GuestProtocol.HUMAN_INPUT_CHANNEL)?.payload,
      { kind: "pointer", x: 12, y: 34, button: 0, sentAt: 10_000 },
      "a press report carries when the page saw it, so main can match the agent's echo after a busy stretch",
    );
  });

  it("handles Chinese Pinyin (nihao -> 你好) Enter commit and Backspace during composition", () => {
    const harness = loadGuestPreload();
    harness.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    for (const ch of ["n", "i", "h", "a", "o"]) {
      harness.dispatchWindow(
        "keydown",
        keyEvent({ key: "Process", code: `Key${ch.toUpperCase()}`, keyCode: 229, isComposing: true }),
      );
    }
    // Backspace editing the preedit buffer while composing must not emit raw keydown human-input.
    harness.dispatchWindow("keydown", keyEvent({ key: "Backspace", code: "Backspace", keyCode: 8, isComposing: true }));
    harness.dispatchWindow("keydown", keyEvent({ key: "Process", code: "Backspace", keyCode: 229, isComposing: false }));
    harness.dispatchWindow("keydown", keyEvent({ key: "Process", code: "KeyO", keyCode: 229, isComposing: true }));
    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
    ]);

    // Commit with Enter (with meta/ctrl chord guard checked too).
    harness.dispatchWindow("compositionend", { isTrusted: true, data: "你好" });
    harness.dispatchWindow(
      "keydown",
      keyEvent({ key: "Enter", code: "Enter", keyCode: 13, isComposing: false, metaKey: true }),
    );
    harness.flushTimers();

    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "composition", sentAt: 10_000 },
      },
    ]);
  });

  it("skips page-first shortcut forwarding during IME composition and forwards normal chords afterward", () => {
    const harness = loadGuestPreload();

    harness.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    harness.sent.length = 0;
    harness.dispatchWindow(
      "keydown",
      keyEvent({ key: "=", code: "Equal", keyCode: 187, metaKey: true, isComposing: true }),
    );
    harness.dispatchWindow(
      "keydown",
      keyEvent({ key: "Process", code: "Equal", keyCode: 229, metaKey: true, isComposing: false }),
    );
    harness.flushTimers();
    assert.deepEqual(harness.sent, []);

    // End composition and clear the post-composition guard via keyup.
    harness.dispatchWindow("compositionend", { isTrusted: true, data: "안" });
    harness.dispatchWindow("keyup", keyEvent({ key: "Enter", code: "Enter", keyCode: 13 }));
    harness.sent.length = 0;

    // Normal unhandled Cmd+= now reports both human input and the unhandled shortcut.
    harness.dispatchWindow(
      "keydown",
      keyEvent({ key: "=", code: "Equal", keyCode: 187, metaKey: true, isComposing: false }),
    );
    harness.flushTimers();
    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "key", key: "=", code: "Equal", sentAt: 10_000 },
      },
      {
        channel: GuestProtocol.PAGE_UNHANDLED_SHORTCUT_CHANNEL,
        payload: {
          key: "=",
          code: "Equal",
          ctrlKey: false,
          metaKey: true,
          altKey: false,
          shiftKey: false,
        },
      },
    ]);
  });

  it("resets composition state if the guest window blurs mid-composition", () => {
    const harness = loadGuestPreload();
    harness.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    harness.sent.length = 0;
    harness.dispatchWindow("blur", { isTrusted: true });

    harness.dispatchWindow("keydown", keyEvent({ key: "a", code: "KeyA", keyCode: 65 }));
    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "key", key: "a", code: "KeyA", sentAt: 10_000 },
      },
    ]);
  });

  it("throttles compositionupdate keepalives so long CJK compositions renew human control without spamming IPC", () => {
    const harness = loadGuestPreload();
    harness.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    // Rapid compositionupdates within 250ms are throttled.
    harness.advanceTime(100);
    harness.dispatchWindow("compositionupdate", { isTrusted: true, data: "に" });
    harness.advanceTime(100);
    harness.dispatchWindow("compositionupdate", { isTrusted: true, data: "にほ" });
    assert.equal(harness.sent.length, 1);

    // Once >= 250ms elapses, compositionupdate renews the human-control lease.
    harness.advanceTime(100);
    harness.dispatchWindow("compositionupdate", { isTrusted: true, data: "にほん" });
    assert.equal(harness.sent.length, 2);

    // compositionend always renews immediately even inside the throttle window.
    harness.advanceTime(50);
    harness.dispatchWindow("compositionend", { isTrusted: true, data: "日本" });
    assert.equal(harness.sent.length, 3);
    assert.ok(
      harness.sent.every(
        (entry) =>
          entry.channel === GuestProtocol.HUMAN_INPUT_CHANNEL &&
          (entry.payload as { kind?: string }).kind === "composition",
      ),
    );
  });

  it("mounts isolated Shadow-DOM picker overlay, scrubs password input values, and submits annotation cleanly", () => {
    const form = makeFakeElement("form", { id: "login-form" });
    const pwd = makeFakeElement("input", { type: "password", name: "password", value: "s3cr3t-pass" });
    form.append(pwd);
    const harness = loadGuestPreload({ hoverTarget: form });

    harness.dispatchIpc(GuestProtocol.START_PICK_CHANNEL, { theme: "dark", sendEnabled: false });
    assert.equal(harness.overlayHosts().length, 1);
    const host = harness.overlayHosts()[0]!;
    assert.equal(host.getAttribute("data-theme"), "dark");

    // Closed shadow root prevents hostile page JS from inspecting or tampering with the overlay.
    assert.equal(host.shadowMode, "closed");

    // Untrusted synthetic clicks from page scripts are ignored.
    harness.dispatchWindow("click", {
      isTrusted: false,
      clientX: 40,
      clientY: 50,
      target: form,
      preventDefault: () => undefined,
      stopPropagation: () => undefined,
      stopImmediatePropagation: () => undefined,
    });
    const shadow = host.shadowRoot!;
    const pop = shadow.children.find((child) => child.className === "pop")!;
    assert.notEqual(pop.style["display"], "flex");

    // Trusted click selects the hovered form and opens the Shadow-DOM popover.
    harness.dispatchWindow("click", {
      isTrusted: true,
      clientX: 40,
      clientY: 50,
      target: form,
      preventDefault: () => undefined,
      stopPropagation: () => undefined,
      stopImmediatePropagation: () => undefined,
    });
    const textarea = pop.children.find((child) => child.tagName === "TEXTAREA")!;
    textarea.value = "Align the submit button";

    // Enter during IME composition must not submit the annotation early.
    textarea.dispatch("keydown", {
      isTrusted: true,
      key: "Enter",
      code: "Enter",
      keyCode: 229,
      isComposing: true,
    });
    assert.equal(harness.overlayHosts().length, 1);
    assert.equal(
      harness.sent.some((msg) => msg.channel === GuestProtocol.ANNOTATION_CAPTURED_CHANNEL),
      false,
    );

    const row = pop.children.find((child) => child.className === "pop-row")!;
    const attachBtn = row.children.find((child) => child.textContent === "Attach")!;
    // Untrusted synthetic click on Attach button is ignored.
    attachBtn.dispatch("click", { isTrusted: false });
    assert.equal(harness.overlayHosts().length, 1);

    // Trusted click submits cleanly.
    attachBtn.dispatch("click", { isTrusted: true });

    // Overlay is completely removed before sending the annotation capture IPC.
    assert.equal(harness.overlayHosts().length, 0);
    const captured = harness.sent.find((msg) => msg.channel === GuestProtocol.ANNOTATION_CAPTURED_CHANNEL);
    assert.ok(captured);
    const payload = captured.payload as {
      comment: string;
      submission: string;
      element: { selector: string; htmlPreview: string; tagName: string };
    };
    assert.equal(payload.comment, "Align the submit button");
    assert.equal(payload.submission, "attach");
    assert.equal(payload.element.selector, "#login-form");
    assert.equal(payload.element.tagName, "form");
    assert.ok(!payload.element.htmlPreview.includes("s3cr3t-pass"));
    assert.ok(payload.element.htmlPreview.includes("[REDACTED]"));
  });

  it("cancels picking on Escape and cleans up DOM artifacts on main CANCEL_PICK_CHANNEL", () => {
    const harness = loadGuestPreload();
    harness.dispatchIpc(GuestProtocol.START_PICK_CHANNEL, { theme: "light" });
    assert.equal(harness.overlayHosts().length, 1);

    harness.dispatchWindow("keydown", {
      ...keyEvent({ key: "Escape", code: "Escape", keyCode: 27 }),
      preventDefault: () => undefined,
      stopPropagation: () => undefined,
    });
    assert.equal(harness.overlayHosts().length, 0);
    assert.ok(harness.sent.some((msg) => msg.channel === GuestProtocol.CANCEL_PICK_CHANNEL));

    // Re-activating and receiving main CANCEL_PICK_CHANNEL removes overlay with no artifacts.
    harness.dispatchIpc(GuestProtocol.START_PICK_CHANNEL, { theme: "light" });
    assert.equal(harness.overlayHosts().length, 1);
    harness.dispatchIpc(GuestProtocol.CANCEL_PICK_CHANNEL);
    assert.equal(harness.overlayHosts().length, 0);
  });

  it("B1a: restores window.prompt() on Window.prototype with the native shape, over one sync IPC message", () => {
    let nextReply: unknown = "alice";
    const harness = loadGuestPreload({ onSendSync: () => nextReply });
    const page = harness.page;
    const evaluate = (code: string): unknown => vm.runInContext(code, page);
    assert.deepEqual({ ...(evaluate("({ own: Object.hasOwn(window, 'prompt'), ...Object.getOwnPropertyDescriptor(Window.prototype, 'prompt'), value: 0 })") as object) }, {
      own: false, value: 0, writable: true, enumerable: true, configurable: true,
    });
    assert.equal(evaluate("prompt.length"), 0);
    assert.equal(evaluate("prompt.name"), "prompt");
    assert.match(String(evaluate("Function.prototype.toString.call(prompt)")), /\[native code\]/u);

    const channel = GuestProtocol.PREVIEW_SYNC_PROMPT_CHANNEL;
    assert.equal(evaluate("prompt('Enter name', 'bob')"), "alice");
    assert.deepEqual(harness.sendSyncCalls.at(-1), { channel, payload: { message: "Enter name", defaultPromptText: "bob" } });
    nextReply = null;
    assert.equal(evaluate("window.prompt({ toString: () => 'from an object' }, 7)"), null);
    assert.deepEqual(harness.sendSyncCalls.at(-1), { channel, payload: { message: "from an object", defaultPromptText: "7" } });
    assert.equal(evaluate("prompt()"), null);
    assert.deepEqual(harness.sendSyncCalls.at(-1), { channel, payload: { message: "", defaultPromptText: "" } });
    assert.equal(evaluate("window.prompt = () => 'the page\\'s own'; prompt()"), "the page's own", "a page can replace it");
  });

  it("the popup preload restores window.prompt() and touches nothing else", () => {
    const { page, sendSyncCalls, sent } = loadPreload("popupPreload.cts", { onSendSync: () => "ok" });
    assert.equal(vm.runInContext("prompt('code?')", page), "ok");
    assert.equal(sendSyncCalls.length, 1);
    assert.deepEqual(sent, []);
    const source = readFileSync(new URL("./popupPreload.cts", import.meta.url), "utf8");
    assert.deepEqual([...source.matchAll(/require\("([^"]+)"\)/gu)].map((match) => match[1]), ["electron", "./syncPromptBridge.ts"]);
  });

  it("P0 #2 (BD-203): scrubs Korean sensitive inputs (placeholder/aria-label/title) in picker HTML while preserving checkboxes", () => {
    const form = makeFakeElement("form", { id: "kr-form" });
    const pw = makeFakeElement("input", { type: "text", placeholder: "비밀번호 입력", value: "kor-pw-123" });
    const otp = makeFakeElement("input", { type: "text", "aria-label": "인증번호", value: "654321" });
    const chk = makeFakeElement("input", { type: "checkbox", "aria-label": "비밀번호 저장", value: "remember-on" });
    form.append(pw, otp, chk);
    const harness = loadGuestPreload({ hoverTarget: form });

    harness.dispatchIpc(GuestProtocol.START_PICK_CHANNEL, { theme: "light", sendEnabled: false });
    harness.dispatchWindow("click", {
      isTrusted: true,
      clientX: 40,
      clientY: 50,
      target: form,
      preventDefault: () => undefined,
      stopPropagation: () => undefined,
      stopImmediatePropagation: () => undefined,
    });
    const host = harness.overlayHosts()[0]!;
    const pop = host.shadowRoot!.children.find((child) => child.className === "pop")!;
    const row = pop.children.find((child) => child.className === "pop-row")!;
    const attachBtn = row.children.find((child) => child.textContent === "Attach")!;
    attachBtn.dispatch("click", { isTrusted: true });

    const picked = harness.sent.find((msg) => msg.channel === GuestProtocol.ELEMENT_PICKED_CHANNEL);
    assert.ok(picked);
    const html = (picked.payload as { element: { htmlPreview: string } }).element.htmlPreview;
    assert.ok(!html.includes("kor-pw-123"), "Korean placeholder password must be scrubbed");
    assert.ok(!html.includes("654321"), "Korean aria-label OTP must be scrubbed");
    assert.ok(html.includes("remember-on"), "checkbox must not be scrubbed");
  });

  it("B7: reports throttled trusted wheel events with sentAt and stamps thumb-press reports", () => {
    const harness = loadGuestPreload();
    // Untrusted synthetic wheel is ignored.
    harness.dispatchWindow("wheel", { isTrusted: false, clientX: 50, clientY: 60 });
    assert.equal(harness.sent.length, 0);

    // First trusted wheel emits immediately with coordinates + sentAt.
    harness.dispatchWindow("wheel", { isTrusted: true, clientX: 120, clientY: 240 });
    assert.deepEqual(harness.sent, [
      {
        channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
        payload: { kind: "wheel", x: 120, y: 240, sentAt: 10_000 },
      },
    ]);

    // Burst within 150ms keepalive window is throttled.
    harness.advanceTime(100);
    harness.dispatchWindow("wheel", { isTrusted: true, clientX: 125, clientY: 245 });
    assert.equal(harness.sent.length, 1);

    // After 150ms keepalive, next trusted wheel reports with updated sentAt.
    harness.advanceTime(60);
    harness.dispatchWindow("wheel", { isTrusted: true, clientX: 130, clientY: 250 });
    assert.deepEqual(harness.sent.at(-1), {
      channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
      payload: { kind: "wheel", x: 130, y: 250, sentAt: 10_160 },
    });

    // Thumb-press pointer report carries sentAt too.
    harness.dispatchIpc(GuestProtocol.THUMB_PRESS_CHANNEL, "down", 80, 90, 3);
    assert.deepEqual(harness.sent.at(-1), {
      channel: GuestProtocol.HUMAN_INPUT_CHANNEL,
      payload: { kind: "pointer", x: 80, y: 90, button: 3, sentAt: 10_160 },
    });
  });
});
