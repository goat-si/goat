import { describe, expect, it } from "vitest";
import { goatVizBootstrapHtml } from "./htmlRender.ts";
import {
  GOAT_VIZ_HANDSHAKE_TYPE,
  htmlRenderShortcutsMessages,
  readHtmlRenderImageRequest,
  readHtmlRenderKeyDown,
} from "@goat2/client/html-render";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "@goat2/client/theme-palettes";

// Zone B has no Node types.
const NodeVM = (await import("node:vm" as string)) as { runInNewContext(code: string, context: Record<string, unknown>): unknown };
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
    readonly isTrusted: boolean;
    constructor(data: unknown, ports: unknown[] = [], source: unknown = parent, isTrusted = true) {
      this._data = data;
      this._ports = ports;
      this._source = source;
      this.isTrusted = isTrusted;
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

  const scrolledIds: string[] = [];
  const sectionEl = {
    scrollIntoView: () => {
      scrolledIds.push("section-1");
    },
  };
  const hashEl = {
    scrollIntoView: () => {
      scrolledIds.push("hash");
    },
  };

  const documentObj = {
    baseURI: "https://app.goat.test/live-visual-shell.html",
    referrer: "",
    documentElement,
    body: { scrollHeight: 160, textContent: "hello" },
    getElementById: (id: string) =>
      id === "goat-theme" ? styleEl : id === "section-1" ? sectionEl : id === "hash" ? hashEl : null,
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
    location: {
      href: "https://app.goat.test/live-visual-shell.html",
      origin: "https://app.goat.test",
      hash: "",
      pathname: "/live-visual-shell.html",
      search: "",
    },
    history: { state: null, replaceState: () => {} },
    MessagePort: FakeMessagePort,
    MessageEvent: FakeMessageEvent,
    CustomEvent: FakeCustomEvent,
    URL,
    TextEncoder,
    setTimeout: (fn: () => void) => timers.push(fn),
  });

  const dispatch = (type: string, event: Record<string, unknown>) => {
    const list = listeners.get(type) ?? [];
    for (let index = 0; index < list.length; index++) list[index]!(event);
    for (const fn of timers.splice(0)) fn();
  };

  const dispatchDoc = (type: string, event: Record<string, unknown>) => {
    const list = docListeners.get(type) ?? [];
    for (let index = 0; index < list.length; index++) list[index]!(event);
  };

  return {
    windowObj,
    messages,
    portMessages,
    dispatchedEvents,
    scrolledIds,
    attrs,
    classes,
    styleEl,
    FakeMessagePort,
    FakeMessageEvent,
    handshake: (origin = "https://app.goat.test", isTrusted = true) => {
      const port = new FakeMessagePort();
      const ev = new FakeMessageEvent(
        { type: GOAT_VIZ_HANDSHAKE_TYPE },
        [port],
        parent,
        isTrusted,
      ) as unknown as Record<string, unknown>;
      ev.origin = origin;
      dispatch("message", ev);
      return port;
    },
    clickLink: (href: string, options: { isTrusted?: boolean; metaKey?: boolean; ctrlKey?: boolean; button?: number; eventType?: "click" | "auxclick" } = {}) => {
      const linkAttrs = new Map<string, string>([["href", href]]);
      const link = {
        matches: (selector: string) => selector.includes("a[href]"),
        getAttribute: (name: string) => linkAttrs.get(name) ?? null,
        getAttributeNS: () => null,
        setAttribute: (name: string, value: string) => linkAttrs.set(name, value),
      };
      const event = {
        type: options.eventType ?? "click",
        isTrusted: options.isTrusted ?? true,
        metaKey: options.metaKey ?? false,
        ctrlKey: options.ctrlKey ?? false,
        button: options.button ?? (options.eventType === "auxclick" ? 1 : 0),
        defaultPrevented: false,
        target: link,
        composedPath: () => [link],
        preventDefault() {
          this.defaultPrevented = true;
        },
      };
      dispatchDoc(options.eventType ?? "click", event);
      return { defaultPrevented: event.defaultPrevented };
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

  it("blocks same-origin, relative, space-padded fragment, credential, C0/DEL, >32 KiB, and Unicode space link bypasses in frame click guard", () => {
    const page = pageBridge();
    page.handshake("https://app.goat.test");

    // Legitimate external https:// link passes through
    const okClick = page.clickLink("https://example.com/docs?q=1");
    expect(okClick.defaultPrevented).toBe(true);
    expect(page.portMessages.filter((m) => m.type === "goat/open-link")).toEqual([
      {
        type: "goat/open-link",
        href: "https://example.com/docs?q=1",
        metaKey: false,
        ctrlKey: false,
      },
    ]);

    // Legitimate in-document #fragment and ASCII-space-padded " #hash" scroll locally without emitting open-link
    const beforeFragCount = page.portMessages.filter((m) => m.type === "goat/open-link").length;
    expect(page.clickLink("#section-1").defaultPrevented).toBe(true);
    expect(page.clickLink(" #hash").defaultPrevented).toBe(true);
    expect(page.scrolledIds).toEqual(["section-1", "hash"]);
    expect(page.portMessages.filter((m) => m.type === "goat/open-link")).toHaveLength(beforeFragCount);

    // Every bypass vector must be prevented AND never emitted to host
    const blockedVectors = [
      "/settings",
      "https:/path",
      "https:///path",
      "https://app.goat.test/settings",
      "https://APP.GOAT.TEST:443/live-visual-shell.html",
      "https://user:pass@example.com/secret",
      "https://:@example.com/secret",
      "\tjavascript:alert(1)",
      "java\tscript:alert(1)",
      "https://example.com/a\u0000b",
      "https://example.com/a\u007fb",
      `https://example.com/${"a".repeat(32 * 1024)}`,
      "\u00a0#hash",
      "\u2003https://example.com/unicode",
      "\ufeffhttps://example.com/bom",
    ];
    for (const href of blockedVectors) {
      const res = page.clickLink(href);
      expect(res.defaultPrevented, `click must call preventDefault for ${JSON.stringify(href)}`).toBe(true);
    }
    expect(page.portMessages.filter((m) => m.type === "goat/open-link")).toHaveLength(beforeFragCount);
    expect(page.scrolledIds).toEqual(["section-1", "hash"]);
  });

  it("ignores untrusted synthetic goat/init handshake spoofing and keeps hostPort/hostOrigin one-shot", () => {
    const page = pageBridge();
    // Untrusted synthetic handshake before real handshake must be ignored completely
    page.handshake("https://spoofed.invalid", false);
    const realPort = page.handshake("https://app.goat.test", true);
    // Second handshake cannot overwrite hostOrigin or hostPort
    page.handshake("https://spoofed2.invalid", true);
    expect(page.clickLink("https://app.goat.test/settings").defaultPrevented).toBe(true);
    expect(page.portMessages.filter((m) => m.type === "goat/open-link")).toEqual([]);
    // Legitimate external link still routes through the original realPort
    expect(page.clickLink("https://example.com/ok").defaultPrevented).toBe(true);
    expect(page.portMessages.filter((m) => m.type === "goat/open-link")).toHaveLength(1);
    expect(realPort).toBeDefined();
  });
});
