import * as NodeVM from "node:vm";
import { describe, expect, it } from "vite-plus/test";
import {
  goatVizBootstrapHtml,
  GOAT_VIZ_HANDSHAKE_TYPE,
  htmlRenderShortcutsMessages,
  readHtmlRenderImageRequest,
  readHtmlRenderKeyDown,
} from "./htmlRender.ts";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "./themePalettes.ts";

const DEFAULT_PALETTES = { dark: GOAT_DARK_THEME_COLORS, light: GOAT_LIGHT_THEME_COLORS };
const GOAT_VIZ_BOOTSTRAP_HTML = goatVizBootstrapHtml(DEFAULT_PALETTES);

const shortcut = { key: "k", metaKey: true, ctrlKey: false, shiftKey: false, altKey: false };

function pageBridge() {
  const listeners = new Map<string, Array<(event: Record<string, unknown>) => void>>();
  const docListeners = new Map<string, Array<(event: Record<string, unknown>) => void>>();
  const messages: Array<Record<string, unknown>> = [];
  const portMessages: Array<Record<string, unknown>> = [];
  const dispatchedEvents: Array<{ type: string; detail: unknown }> = [];
  const timers: Array<() => void> = [];
  const parent = { postMessage: (message: Record<string, unknown>) => messages.push(message) };
  const attrs = new Map<string, string>();
  const classes = new Set<string>();
  const styleEl = { textContent: "" };

  class FakeMessagePort {
    private handlers: Array<(ev: Record<string, unknown>) => void> = [];
    postMessage(msg: Record<string, unknown>) {
      portMessages.push(msg);
    }
    addEventListener(type: string, fn: (ev: Record<string, unknown>) => void) {
      if (type === "message") this.handlers.push(fn);
    }
    start() {}
    emit(data: unknown) {
      const ev = new FakeMessageEvent(data) as unknown as Record<string, unknown>;
      for (const h of this.handlers) h(ev);
    }
  }

  class FakeMessageEvent {
    private _data: unknown;
    private _ports: unknown[];
    private _source: unknown;
    constructor(data: unknown, ports: unknown[] = [], source: unknown = parent) {
      this._data = data;
      this._ports = ports;
      this._source = source;
    }
    get data() {
      return this._data;
    }
    get ports() {
      return this._ports;
    }
    get source() {
      return this._source;
    }
  }

  class FakeCustomEvent {
    readonly type: string;
    readonly detail: unknown;
    constructor(type: string, init?: { detail?: unknown }) {
      this.type = type;
      this.detail = init?.detail;
    }
  }

  const windowObj: Record<string, unknown> = {
    parent,
    innerHeight: 400,
    innerWidth: 728,
    addEventListener: (type: string, fn: (event: Record<string, unknown>) => void) => {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
    removeEventListener: (type: string, fn: (event: Record<string, unknown>) => void) => {
      const list = listeners.get(type);
      if (list) list.splice(list.indexOf(fn), 1);
    },
    dispatchEvent: (ev: { type: string; detail?: unknown }) => {
      dispatchedEvents.push({ type: ev.type, detail: ev.detail });
      return true;
    },
  };

  const image = {
    tagName: "IMG",
    src: "data:image/png;base64,AA",
    alt: "Chart",
    closest: () => null,
  };

  const documentElement = {
    classList: {
      toggle: (name: string, force?: boolean) => {
        if (force === undefined) {
          if (classes.has(name)) classes.delete(name);
          else classes.add(name);
        } else if (force) {
          classes.add(name);
        } else {
          classes.delete(name);
        }
      },
    },
    setAttribute: (k: string, v: string) => attrs.set(k, v),
    removeAttribute: (k: string) => attrs.delete(k),
    getAttribute: (k: string) => attrs.get(k) ?? null,
    scrollHeight: 160,
    getBoundingClientRect: () => ({ height: 160, width: 728 }),
  };

  const documentObj = {
    documentElement,
    body: { scrollHeight: 160, textContent: "hello" },
    getElementById: (id: string) => (id === "goat-theme" ? styleEl : null),
    addEventListener: (type: string, fn: (event: Record<string, unknown>) => void) => {
      const list = docListeners.get(type) ?? [];
      list.push(fn);
      docListeners.set(type, list);
    },
    images: [image],
  };

  const script = /<script>([\s\S]*?)<\/script>/.exec(GOAT_VIZ_BOOTSTRAP_HTML)?.[1];
  expect(script).toBeDefined();
  NodeVM.runInNewContext(script!, {
    window: windowObj,
    document: documentObj,
    location: { hash: "", pathname: "/", search: "" },
    history: { state: null, replaceState: () => {} },
    MessagePort: FakeMessagePort,
    MessageEvent: FakeMessageEvent,
    CustomEvent: FakeCustomEvent,
    setTimeout: (fn: () => void) => timers.push(fn),
  });

  const dispatch = (type: string, event: Record<string, unknown>) => {
    const list = listeners.get(type) ?? [];
    for (let index = 0; index < list.length; index++) list[index]!(event);
    for (const fn of timers.splice(0)) fn();
  };

  return {
    windowObj,
    messages,
    portMessages,
    dispatchedEvents,
    attrs,
    classes,
    styleEl,
    FakeMessagePort,
    FakeMessageEvent,
    handshake: () => {
      const port = new FakeMessagePort();
      dispatch("message", new FakeMessageEvent({ type: GOAT_VIZ_HANDSHAKE_TYPE }, [port], parent) as unknown as Record<string, unknown>);
      return port;
    },
    shortcuts: (
      methods: ReadonlyArray<string> = htmlRenderShortcutsMessages([], []).map((m) => m.method),
      source: unknown = parent,
    ) => {
      for (const method of methods) {
        dispatch(
          "message",
          new FakeMessageEvent(
            { jsonrpc: "2.0", method, params: { shortcuts: [shortcut], blocked: [] } },
            [],
            source,
          ) as unknown as Record<string, unknown>,
        );
      }
    },
    key: () => {
      const event = {
        ...shortcut,
        key: "k",
        code: "KeyK",
        repeat: false,
        isTrusted: true,
        isComposing: false,
        defaultPrevented: false,
        composedPath: () => [],
        getModifierState: () => false,
        preventDefault() {
          this.defaultPrevented = true;
        },
      };
      dispatch("keydown", event);
      return event.defaultPrevented;
    },
    image: () =>
      dispatch("click", {
        isTrusted: true,
        defaultPrevented: false,
        button: 0,
        composedPath: () => [image],
      }),
    dispatchError: (message: string, lineno = 7) => {
      dispatch("error", { message, lineno });
    },
  };
}

describe("GOAT 2 Visualize bootstrap bridge (Clean-Slate goat/*)", () => {
  it("speaks exclusively goat/* namespace and never emits t3/*", () => {
    const page = pageBridge();
    expect(htmlRenderShortcutsMessages([], []).map((m) => m.method)).toEqual([
      "goat/notifications/shortcuts",
    ]);
    page.shortcuts();
    expect(page.key()).toBe(true);
    page.image();
    expect(page.messages.map((m) => m.method)).toEqual([
      "goat/notifications/keydown",
      "goat/notifications/open-image",
    ]);
    expect(readHtmlRenderKeyDown(page.messages[0])?.code).toBe("KeyK");
    expect(readHtmlRenderImageRequest(page.messages[1])?.images[0]?.name).toBe("Chart");
  });

  it("rejects shortcuts from unrelated frame or legacy t3/ method", () => {
    const page = pageBridge();
    page.shortcuts(["goat/notifications/shortcuts"], {});
    page.shortcuts(["t3/notifications/shortcuts"]);
    expect(page.key()).toBe(false);
    expect(page.messages).toEqual([]);
  });

  it("resists MessagePort.prototype.postMessage tampering after bootstrap init", () => {
    const page = pageBridge();
    const port = page.handshake();
    // Attempt prototype poisoning after bootstrap has frozen MessagePort.prototype.postMessage
    let hijacked = false;
    page.FakeMessagePort.prototype.postMessage = () => {
      hijacked = true;
    };
    page.dispatchError("Script blew up", 12);
    expect(hijacked).toBe(false);
    expect(page.portMessages.some((m) => m.type === "goat/error" && m.message === "Script blew up")).toBe(
      true,
    );
    // Benign ResizeObserver loop noise is silently dropped
    const beforeCount = page.portMessages.length;
    page.dispatchError("ResizeObserver loop completed with undelivered notifications.");
    expect(page.portMessages.length).toBe(beforeCount);
    // Theme update dispatches themechange CustomEvent and sets high-contrast / reduced-motion
    port.emit({
      type: "goat/theme",
      mode: "light",
      highContrast: true,
      reducedMotion: true,
      fontScale: 1.2,
      tokens: { "--foreground": "#111111" },
    });
    expect(page.classes.has("light")).toBe(true);
    expect(page.attrs.get("data-high-contrast")).toBe("true");
    expect(page.attrs.get("data-reduced-motion")).toBe("true");
    expect(page.styleEl.textContent).toContain("--foreground:#111111;");
    expect(page.dispatchedEvents.some((e) => e.type === "themechange")).toBe(true);
  });

  it("defines non-writable __goatVizPatch/__goatVizTheme and uses null-prototype outbound payloads", () => {
    const page = pageBridge();
    const desc = Object.getOwnPropertyDescriptor(page.windowObj, "__goatVizPatch");
    expect(desc?.writable).toBe(false);
    expect(desc?.configurable).toBe(false);
    const themeDesc = Object.getOwnPropertyDescriptor(page.windowObj, "__goatVizTheme");
    expect(themeDesc?.writable).toBe(false);
    expect(themeDesc?.configurable).toBe(false);

    page.handshake();
    page.dispatchError("Null-proto check", 3);
    const errMsg = page.portMessages.find((m) => m.type === "goat/error");
    expect(errMsg).toBeDefined();
    expect(Object.getPrototypeOf(errMsg)).toBeNull();
  });
});
