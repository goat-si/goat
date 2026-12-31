// Exercise the sandboxed guest and popup preloads in isolated VM contexts.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import vm from "node:vm";
import ts from "typescript";
import * as GuestProtocol from "./GuestProtocol.ts";

type RecordedIpcMessage = { readonly channel: string; readonly payload: unknown };

type PreloadHarness = ReturnType<typeof loadPreload>;
type FakeEvent = Record<string, unknown>;
class FakeDomElement {
  readonly tagName: string;
  readonly attributes: Map<string, string>;
  readonly style: Record<string, string> = {};
  readonly children: FakeDomElement[] = [];
  readonly listeners = new Map<string, Array<(event: FakeEvent) => void>>();
  className: string;
  type: string;
  value: string;
  placeholder = "";
  textContent = "";
  parentElement: FakeDomElement | null = null;
  shadowRoot: FakeDomElement | null = null;
  shadowMode: string | null = null;
  constructor(tag: string, attrs: Record<string, string> = {}) {
    this.tagName = tag.toUpperCase();
    this.attributes = new Map(Object.entries(attrs));
    this.className = attrs["class"] ?? "";
    this.type = attrs["type"] ?? "";
    this.value = attrs["value"] ?? "";
  }
  setAttribute(name: string, value: string) { this.attributes.set(name, value); }
  getAttribute(name: string) { return this.attributes.get(name) ?? null; }
  hasAttribute(name: string) { return this.attributes.has(name); }
  append(...nodes: FakeDomElement[]) {
    for (const node of nodes) node.parentElement = this;
    this.children.push(...nodes);
  }
  remove() {
    const siblings = this.parentElement?.children ?? [];
    if (siblings.includes(this)) siblings.splice(siblings.indexOf(this), 1);
    this.parentElement = null;
  }
  attachShadow(init?: { readonly mode?: string }) {
    this.shadowMode = init?.mode ?? null;
    return (this.shadowRoot = new FakeDomElement("shadow-root"));
  }
  addEventListener(type: string, listener: (event: FakeEvent) => void) {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }
  dispatch(type: string, event: FakeEvent = {}) {
    const ignore = () => undefined;
    const full = { isTrusted: true, preventDefault: ignore, stopPropagation: ignore, stopImmediatePropagation: ignore, ...event };
    for (const listener of this.listeners.get(type) ?? []) listener(full);
  }
  focus() {}
  getBoundingClientRect() { return { left: 20, top: 40, width: 120, height: 36 }; }
  cloneNode() {
    const copy = new FakeDomElement(this.tagName, Object.fromEntries(this.attributes));
    copy.textContent = this.textContent;
    copy.append(...this.children.map((child) => child.cloneNode()));
    return copy;
  }
  querySelectorAll(selector: string): FakeDomElement[] {
    const wanted = selector.toUpperCase().split(",").map((part) => part.trim());
    return this.children.flatMap((child) => [...(wanted.includes(child.tagName) ? [child] : []), ...child.querySelectorAll(selector)]);
  }
  get outerHTML(): string {
    const attributes = [...this.attributes].map(([name, value]) => " " + name + '="' + value + '"').join("");
    const tag = this.tagName.toLowerCase();
    return "<" + tag + attributes + ">" + (this.children.map((child) => child.outerHTML).join("") || this.textContent) + "</" + tag + ">";
  }
}
const makeFakeElement = (tag: string, attrs?: Record<string, string>): FakeDomElement => new FakeDomElement(tag, attrs);

/** A page with one sign-in form, as far as the capture looks at it. */
const makeLoginPage = () => {
  class HTMLInputElement {
    autocomplete = ""; id = ""; inputMode = ""; maxLength = -1; ariaInvalid = null; labels = null; ignored = false;
    readonly type: string; readonly name: string; value: string;
    constructor(type: string, name: string, value: string) { this.type = type; this.name = name; this.value = value; }
    checkVisibility() { return true; }
    getClientRects() { return [{}]; }
    getAttribute() { return null; }
    matches() { return false; }
    closest() { return this.ignored ? this : null; }
    compareDocumentPosition() { return 4; }
    getRootNode() { return {}; }
  }
  class HTMLFormElement { querySelectorAll(selector: string) { return selector === "input" ? fields : selector === "*" ? boxes : []; } }
  const boxes: object[] = [];
  const fields = [new HTMLInputElement("text", "account", "ann"), new HTMLInputElement("password", "password", "hunter2!")];
  const form = new HTMLFormElement();
  const events = new EventEmitter();
  const userActivation = { isActive: true };
  let nowMs = 0;
  class Observer { observe() {} disconnect() {} }
  const globals = {
    HTMLInputElement, HTMLFormElement, MutationObserver: Observer, PerformanceObserver: Observer, Element: class {}, ShadowRoot: class {}, Node: { DOCUMENT_POSITION_FOLLOWING: 4, TEXT_NODE: 3 }, TextEncoder, setTimeout, clearTimeout,
    document: Object.assign(form, { body: { localName: "body", childNodes: [{ nodeType: 3, textContent: "Sign in" }], querySelectorAll: () => [], matches: () => false, checkVisibility: () => true, getClientRects: () => [{}] } }), window: { navigation: new EventTarget() }, navigator: { userActivation }, location: { origin: "https://example.com" }, performance: { now: () => nowMs },
    getComputedStyle: () => ({ getPropertyValue: () => "none" }), addEventListener: events.on.bind(events),
  };
  return { globals, fields, boxes, events, userActivation, handedOver: [] as unknown[], submit: () => { nowMs += 1_000; events.emit("submit", { isTrusted: true, target: form, submitter: null }); } };
};

const loadGuestPreload = (options?: Parameters<typeof loadPreload>[1]) => loadPreload("guestPreload.cts", options);

function loadPreload(file: string, options?: {
  readonly hoverTarget?: FakeDomElement;
  readonly paintEntries?: ReadonlyArray<{ name: string }>;
  readonly onSendSync?: (channel: string, payload: unknown) => unknown;
}) {
  const transpile = (name: string) =>
    ts.transpileModule(readFileSync(new URL("./" + name, import.meta.url), "utf8"), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
    });
  const transpiled = transpile(file);

  const sent: RecordedIpcMessage[] = [];
  const sendSyncCalls: RecordedIpcMessage[] = [];
  // Electron's guest page: Window is the window's class, and prompt() is an own property that throws.
  const page = vm.createContext({});
  vm.runInContext("globalThis.window = globalThis; globalThis.Window = class Window {}; Object.setPrototypeOf(globalThis, Window.prototype); window.prompt = () => { throw new Error('prompt() is not supported.'); };", page);
  const ipc = new EventEmitter();
  const windowEvents = new EventEmitter();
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
        loginPage.handedOver.push(payload);
      },
      sendSync: (channel: string, payload?: unknown) => {
        const cloned = structuredClone(payload);
        sendSyncCalls.push({ channel, payload: cloned });
        return options?.onSendSync ? options.onSendSync(channel, cloned) : null;
      },
      sendToHost: () => undefined,
      on: ipc.on.bind(ipc),
    },
  };

  const documentElement = makeFakeElement("html");
  class MockDate extends Date {
    constructor(value = nowMs) { super(value); }
    static override now(): number { return nowMs; }
  }

  const schedule = (callback: () => void) => {
    const id = nextTimerId++;
    timers.set(id, callback);
    return id;
  };
  const cancel = (id: number) => timers.delete(id);
  const required: string[] = [];
  const loginPage = makeLoginPage();
  const sandbox = {
    Date: MockDate,
    Element: Object,
    PerformanceObserver: FakePerformanceObserver,
    performance: { getEntriesByType: (type: string) => type === "paint" ? options?.paintEntries ?? [] : [] },
    require: (specifier: string) => {
      required.push(specifier);
      if (specifier === "electron") return electronMock;
      // The bundler inlines the preload's own module.
      const exports: Record<string, unknown> = {};
      vm.runInNewContext(transpile(specifier.slice(2)).outputText, { exports, ...loginPage.globals });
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
      addEventListener: windowEvents.on.bind(windowEvents),
      removeEventListener: windowEvents.off.bind(windowEvents),
    },
    document: {
      title: "Settings",
      documentElement,
      createElement: (tag: string) => makeFakeElement(tag),
      elementFromPoint: () => options?.hoverTarget ?? null,
      querySelector: () => null,
    },
    requestAnimationFrame: schedule,
    cancelAnimationFrame: cancel,
    setTimeout: schedule,
    clearTimeout: cancel,
  };

  vm.runInNewContext(transpiled.outputText, sandbox, { filename: file });
  assert.deepEqual(required, ["electron", "./syncPromptBridge.ts", ...(file === "guestPreload.cts" ? ["./guestLoginCapture.ts"] : [])]);

  return {
    sent,
    loginPage,
    sendSyncCalls,
    /** The page's own world, where executeInMainWorld runs. */
    page,
    emitPaint: (name: string) => paintCallback?.({ getEntries: () => [{ name }] }),
    dispatchIpc: (channel: string, ...args: unknown[]) => ipc.emit(channel, {}, ...args),
    dispatchWindow: (type: string, event: FakeEvent) => windowEvents.emit(type, event),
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
  isTrusted: true, repeat: false, isComposing: false, defaultPrevented: false, key: "a", code: "KeyA", keyCode: 65,
  ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...over,
});

describe("guestPreload", () => {
  it("keeps inlined IPC channels aligned with the main process", () => {
    const source = readFileSync(new URL("./guestPreload.cts", import.meta.url), "utf8");
    const bridge = readFileSync(new URL("./syncPromptBridge.ts", import.meta.url), "utf8");
    const inlined = Object.fromEntries(
      [...(source + bridge).matchAll(/^const ([A-Z_]+_CHANNEL) = "([^"]+)";$/gmu)].map((match) => [match[1], match[2]]),
    );
    assert.deepEqual(inlined, { ...GuestProtocol });
  });

  const enter = () => keyEvent({ key: "Enter", code: "Enter", keyCode: 13 });
  const composition = { channel: GuestProtocol.HUMAN_INPUT_CHANNEL, payload: { kind: "composition", sentAt: 10_000 } };
  for (const [text, enterFirst] of [["안세영", false], ["日本語", true], ["日本語", false], ["你好", true]] as const) {
    it(`reports only composition for ${text} with Enter ${enterFirst ? "before" : "after"} compositionend`, () => {
      const h = loadGuestPreload();
      const processKey = keyEvent({ key: "Process", code: "KeyD", keyCode: 229, isComposing: false });
      h.dispatchWindow("keydown", processKey);
      h.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
      h.dispatchWindow("keydown", keyEvent({ key: "Backspace", code: "Backspace", keyCode: 8, isComposing: true }));
      const zoom = { key: "=", code: "Equal", keyCode: 187, metaKey: true };
      h.dispatchWindow("keydown", keyEvent({ ...zoom, isComposing: true }));
      if (enterFirst) h.dispatchWindow("keydown", keyEvent({ key: "Enter", code: "Enter", keyCode: 229, isComposing: true }));
      h.flushTimers();
      assert.deepEqual(h.sent, [composition]);
      h.dispatchWindow("compositionend", { isTrusted: true, data: text });
      if (!enterFirst) h.dispatchWindow("keydown", enter());
      h.dispatchWindow("keyup", enter());
      h.flushTimers();
      assert.deepEqual(h.sent, [composition, composition]);
      h.dispatchWindow("keydown", enter());
      h.dispatchWindow("keydown", keyEvent({ ...zoom, isComposing: false }));
      h.flushTimers();
      assert.deepEqual(h.sent[2]?.payload, { kind: "key", key: "Enter", code: "Enter", sentAt: 10_000 });
      assert.equal(h.sent.at(-1)?.channel, GuestProtocol.PAGE_UNHANDLED_SHORTCUT_CHANNEL);
    });
  }

  it("throttles composition keepalives and resumes plain input after blur", () => {
    const h = loadGuestPreload();
    h.dispatchWindow("compositionstart", { isTrusted: true, data: "" });
    h.advanceTime(249);
    h.dispatchWindow("compositionupdate", { isTrusted: true, data: "に" });
    assert.equal(h.sent.length, 1);
    h.advanceTime(1);
    h.dispatchWindow("compositionupdate", { isTrusted: true, data: "にほ" });
    assert.deepEqual(h.sent[1]?.payload, { kind: "composition", sentAt: 10_250 });
    h.dispatchWindow("blur", { isTrusted: true });
    h.dispatchWindow("keydown", keyEvent({ key: "a", code: "KeyA", keyCode: 65 }));
    assert.deepEqual(h.sent.at(-1)?.payload, { kind: "key", key: "a", code: "KeyA", sentAt: 10_250 });
  });

  function clickForm(harness: PreloadHarness, target: FakeDomElement, isTrusted: boolean) {
    harness.dispatchWindow("click", {
      isTrusted, target, clientX: 40, clientY: 50,
      preventDefault: () => undefined,
      stopPropagation: () => undefined,
      stopImmediatePropagation: () => undefined,
    });
  }

  it("mounts isolated Shadow-DOM picker overlay, scrubs password input values, and submits annotation cleanly", () => {
    const form = makeFakeElement("form", { id: "login-form" });
    const pwd = makeFakeElement("input", { type: "password", name: "password", value: "s3cr3t-pass" });
    const korean = makeFakeElement("input", { type: "text", placeholder: "비밀번호 입력", value: "kor-pw-123" });
    const code = makeFakeElement("input", { type: "text", "aria-label": "인증번호", value: "654321" });
    const remember = makeFakeElement("input", { type: "checkbox", "aria-label": "비밀번호 저장", value: "remember-on" });
    form.append(pwd, korean, code, remember);
    const harness = loadGuestPreload({ hoverTarget: form });

    harness.dispatchIpc(GuestProtocol.START_PICK_CHANNEL, { theme: "dark", sendEnabled: false });
    assert.equal(harness.overlayHosts().length, 1);
    const host = harness.overlayHosts()[0]!;
    assert.equal(host.getAttribute("data-theme"), "dark");

    // Closed shadow root prevents hostile page JS from inspecting or tampering with the overlay.
    assert.equal(host.shadowMode, "closed");

    // Untrusted synthetic clicks from page scripts are ignored.
    clickForm(harness, form, false);
    const shadow = host.shadowRoot!;
    const pop = shadow.children.find((child) => child.className === "pop")!;
    assert.notEqual(pop.style["display"], "flex");

    // Trusted click selects the hovered form and opens the Shadow-DOM popover.
    clickForm(harness, form, true);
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
    const shown = ["s3cr3t-pass", "kor-pw-123", "654321", "[REDACTED]", "remember-on"].filter((text) => payload.element.htmlPreview.includes(text));
    assert.deepEqual(shown, ["[REDACTED]", "remember-on"]);

    // Without a comment the element goes out alone, scrubbed the same way.
    harness.dispatchIpc(GuestProtocol.START_PICK_CHANNEL, { theme: "light", sendEnabled: false });
    clickForm(harness, form, true);
    const nextPop = harness.overlayHosts()[0]!.shadowRoot!.children.find((child) => child.className === "pop")!;
    nextPop.children.flatMap((child) => child.children).find((child) => child.textContent === "Attach")!.dispatch("click");
    const picked = harness.sent.find((msg) => msg.channel === GuestProtocol.ELEMENT_PICKED_CHANNEL)!.payload as { element: { htmlPreview: string } };
    assert.equal(picked.element.htmlPreview, payload.element.htmlPreview);
  });

  it("hands main one sign-in of an armed page, wipes its copy, and tells no value when asked about the page", () => {
    const { loginPage: page, sent, dispatchIpc } = loadGuestPreload();
    page.fields[0]!.id = "x".repeat(300);
    dispatchIpc("preview:login-control", { type: "probe", request: 7 });
    const hints = (type: string, name: string) => ({ type, autocomplete: "", name, id: "", label: "", inputMode: "", maxLength: -1 });
    const [usernameField, passwordField] = [{ ...hints("text", "account"), id: "x".repeat(256) }, hints("password", "password")];
    assert.deepEqual(sent.splice(0), [{ channel: "preview:login-state", payload: { request: 7, error: false, loading: false, fields: [usernameField, passwordField] } }]);
    page.boxes.push({ shadowRoot: Object.assign(new page.globals.ShadowRoot(), { querySelectorAll: (selector: string) => (selector === "input" ? [page.fields[1]] : []) }) }, { shadowRoot: [] });
    dispatchIpc("preview:login-control", { type: "probe", request: 8 });
    assert.equal((sent.splice(0)[0]!.payload as { fields: unknown[] }).fields.length, 3, "a form in a shadow root nobody typed in");
    page.submit();
    assert.deepEqual([page.events.eventNames(), sent], [[], []], "nothing listens before main arms the page");
    dispatchIpc("preview:login-control", { type: "arm", token: "t" });
    page.userActivation.isActive = false;
    page.submit();
    page.userActivation.isActive = true;
    page.fields[1]!.ignored = true;
    page.submit();
    assert.deepEqual(sent, [], "a script submitted it, or the page asks password managers to stay away");
    page.fields[1]!.ignored = false;
    page.fields[1]!.value = "x".repeat(4_097);
    page.submit();
    assert.deepEqual(sent, [], "longer than main takes");
    page.fields[1]!.value = "hunter2!";
    page.submit();
    const bytes = (text: string) => new Uint8Array(Buffer.from(text));
    assert.deepEqual(sent, [{ channel: "preview:login-capture", payload: { token: "t", origin: "https://example.com", username: bytes("ann"), password: bytes("hunter2!"), usernameField, passwordField } }]);
    const { username, password } = page.handedOver.at(-1) as Record<"username" | "password", Uint8Array>;
    assert.ok([...username, ...password].every((byte) => byte === 0));
    dispatchIpc("preview:login-control", { type: "disarm" });
    page.submit();
    assert.equal(sent.length, 1);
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
  });
});
