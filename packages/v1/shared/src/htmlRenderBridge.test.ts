import * as NodeVM from "node:vm";
import { describe, expect, it } from "vite-plus/test";
import {
  GOAT_VIZ_BOOTSTRAP_HTML,
  GOAT_VIZ_CDN_CSP,
  GOAT_VIZ_CSP,
  GOAT_VIZ_HANDSHAKE_TYPE,
  GOAT_VIZ_KIT_CSS,
  GOAT_VIZ_VISIBILITY_TYPE,
  buildLiveVisualShellHtml,
  extractCdnHostLabels,
  extractCompleteCssPrefix,
  goatVizVisibilityMessage,
  htmlRenderShortcutsMessages,
  parseLiveHtmlFenceMeta,
  readHtmlRenderImageRequest,
  readHtmlRenderKeyDown,
  sanitizeCdnResourceUrl,
  sanitizeInlineStyleText,
  stepLiveVisualHeight,
  trimIncompleteHtmlTail,
} from "./htmlRender.ts";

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

  const rafQueue: Array<{ id: number; cb: (ts: number) => void }> = [];
  let rafCounter = 0;
  const intervalCbs: Array<() => void> = [];
  const windowObj: Record<string, unknown> = {
    parent,
    innerHeight: 400,
    innerWidth: 728,
    requestAnimationFrame: (cb: (ts: number) => void) => {
      const id = ++rafCounter;
      rafQueue.push({ id, cb });
      return id;
    },
    cancelAnimationFrame: (id: number) => {
      const idx = rafQueue.findIndex((entry) => entry.id === id);
      if (idx !== -1) rafQueue.splice(idx, 1);
    },
    setInterval: (fn: () => void) => {
      intervalCbs.push(fn);
      return intervalCbs.length;
    },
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
    src: "https://example.com/chart.png",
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
    flushRafs: (ts = 16) => {
      const batch = rafQueue.splice(0, rafQueue.length);
      for (const entry of batch) entry.cb(ts);
    },
    tickIntervals: () => {
      for (const cb of intervalCbs) cb();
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

  it("pauses and resumes user rAF, setInterval, and CSS animations via goat/visibility", () => {
    const page = pageBridge();
    const port = page.handshake();
    const raf = page.windowObj.requestAnimationFrame as (cb: (ts: number) => void) => number;
    const caf = page.windowObj.cancelAnimationFrame as (id: number) => void;
    const setInt = page.windowObj.setInterval as (fn: () => void, ms: number) => number;

    let rafTicks = 0;
    let intervalTicks = 0;
    setInt(() => {
      intervalTicks += 1;
    }, 50);

    // Pause via goat/visibility
    port.emit(goatVizVisibilityMessage(false));
    expect(page.attrs.get("data-goat-paused")).toBe("true");
    expect(GOAT_VIZ_VISIBILITY_TYPE).toBe("goat/visibility");

    const keptId = raf(() => {
      rafTicks += 1;
    });
    const cancelledId = raf(() => {
      rafTicks += 100;
    });
    caf(cancelledId);
    expect(keptId).toBeGreaterThan(0);

    // While paused, flushing native rAFs and ticking intervals must invoke zero user work
    page.flushRafs(16);
    page.tickIntervals();
    expect(rafTicks).toBe(0);
    expect(intervalTicks).toBe(0);

    // Resuming flushes queued rAFs cleanly and restores intervals
    port.emit(goatVizVisibilityMessage(true));
    expect(page.attrs.has("data-goat-paused")).toBe(false);
    page.flushRafs(32);
    page.tickIntervals();
    expect(rafTicks).toBe(1);
    expect(intervalTicks).toBe(1);
  });

  it("enforces curated CDN allowlist, query-string exfiltration stripping, style sanitization, and fence parsing", () => {
    // Fence parser combinations
    expect(parseLiveHtmlFenceMeta("wide cdn")).toEqual({
      mode: "wide",
      title: null,
      cdn: true,
      compact: false,
    });
    expect(parseLiveHtmlFenceMeta('cdn compact wide title="3D Globe"')).toEqual({
      mode: "wide",
      title: "3D Globe",
      cdn: true,
      compact: true,
    });

    // Curated CDN CSP keeps connect-src 'none', form-action 'none', img-src data: blob:, no wildcards, no /gh/
    expect(GOAT_VIZ_CDN_CSP).toContain("connect-src 'none'");
    expect(GOAT_VIZ_CDN_CSP).toContain("form-action 'none'");
    expect(GOAT_VIZ_CDN_CSP).toContain("img-src data: blob:");
    expect(GOAT_VIZ_CDN_CSP).toContain("https://cdnjs.cloudflare.com");
    expect(GOAT_VIZ_CDN_CSP).toContain("https://cdn.jsdelivr.net/npm/");
    expect(GOAT_VIZ_CDN_CSP).toContain("https://esm.sh");
    expect(GOAT_VIZ_CDN_CSP).toContain("https://fonts.googleapis.com");
    expect(GOAT_VIZ_CDN_CSP).toContain("https://fonts.gstatic.com");
    expect(GOAT_VIZ_CDN_CSP).not.toContain("*");
    expect(GOAT_VIZ_CDN_CSP).not.toContain("/gh/");
    expect(GOAT_VIZ_CSP).not.toContain("https:");

    // Script allowlist + query/hash strip
    expect(
      sanitizeCdnResourceUrl("https://cdnjs.cloudflare.com/ajax/libs/three.js/r128/three.min.js?leak=SECRET#frag", "script"),
    ).toEqual({
      ok: true,
      url: "https://cdnjs.cloudflare.com/ajax/libs/three.js/r128/three.min.js",
      hostLabel: "cdnjs",
    });
    expect(
      sanitizeCdnResourceUrl("https://cdn.jsdelivr.net/npm/d3@7/dist/d3.min.js?token=abc", "script"),
    ).toEqual({
      ok: true,
      url: "https://cdn.jsdelivr.net/npm/d3@7/dist/d3.min.js",
      hostLabel: "jsdelivr",
    });
    expect(sanitizeCdnResourceUrl("https://esm.sh/three@0.170.0?exfil=1", "script")).toEqual({
      ok: true,
      url: "https://esm.sh/three@0.170.0",
      hostLabel: "esm.sh",
    });

    // Reject arbitrary GitHub repos, path traversal, HTTP, arbitrary hosts, credentials, and fonts as script
    expect(sanitizeCdnResourceUrl("https://cdn.jsdelivr.net/gh/evil/repo/pwn.js", "script")).toEqual({ ok: false });
    expect(sanitizeCdnResourceUrl("https://cdn.jsdelivr.net/npm/../gh/evil/repo/pwn.js", "script")).toEqual({ ok: false });
    expect(sanitizeCdnResourceUrl("https://evil.example/lib.js", "script")).toEqual({ ok: false });
    expect(sanitizeCdnResourceUrl("http://cdnjs.cloudflare.com/ajax/libs/three.js/r128/three.min.js", "script")).toEqual({ ok: false });
    expect(sanitizeCdnResourceUrl("https://user:pass@esm.sh/three", "script")).toEqual({ ok: false });
    expect(sanitizeCdnResourceUrl("https://fonts.googleapis.com/css2?family=Inter", "script")).toEqual({ ok: false });

    // Google Fonts stylesheet keeps ONLY family & display, stripping text= and leak=
    expect(
      sanitizeCdnResourceUrl(
        "https://fonts.googleapis.com/css2?family=Inter:wght@400;600&display=swap&text=SECRET_KEY&leak=1#h",
        "style",
      ),
    ).toEqual({
      ok: true,
      url: "https://fonts.googleapis.com/css2?family=Inter%3Awght%40400%3B600&display=swap",
      hostLabel: "Google Fonts",
    });
    expect(sanitizeCdnResourceUrl("https://fonts.googleapis.com/css2?text=ONLY_LEAK", "style")).toEqual({ ok: false });

    // Extract deduplicated host labels
    const sampleHtml = [
      '<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter&display=swap">',
      '<script src="https://cdnjs.cloudflare.com/ajax/libs/three.js/r128/three.min.js"></script>',
      '<script src="https://evil.example/track.js"></script>',
    ].join("");
    expect(extractCdnHostLabels(sampleHtml)).toEqual(["cdnjs", "Google Fonts"]);

    // Inline <style> sanitization strips @charset/@import/remote url(...) while keeping local #id & data:image/* in @layer goat-user
    const dirtyCss =
      '@charset "utf-8"; @import url("https://evil.example/a.css"); .a{background:url("https://evil.example/p.png")} #viz circle{fill:url(#grad1);stroke:url(\'#grad2\');background:url(data:image/png;base64,AA==)}';
    const cleanCss = sanitizeInlineStyleText(dirtyCss);
    expect(cleanCss).toMatch(/^@layer goat-user\{.*\}$/);
    expect(cleanCss).not.toContain("@charset");
    expect(cleanCss).not.toContain("@import");
    expect(cleanCss).not.toContain("evil.example");
    expect(cleanCss).toContain("url(#grad1)");
    expect(cleanCss).toContain("url('#grad2')");
    expect(cleanCss).toContain("url(data:image/png;base64,AA==)");

    // Progressive balanced CSS extraction handles nested @media, quoted braces, and comments
    expect(
      extractCompleteCssPrefix(
        '/* } */ .a::after{content:"}"} @media (max-width:480px){.b{gap:4px}} .unfinished{color:',
      ),
    ).toBe('/* } */ .a::after{content:"}"} @media (max-width:480px){.b{gap:4px}}');
    expect(extractCompleteCssPrefix(".only-open{padding:8px")).toBe("");
    expect(
      trimIncompleteHtmlTail(
        "<style>.a{color:var(--accent)} .b{background:",
        false,
      ),
    ).toBe("<style>.a{color:var(--accent)}</style>");

    // Shell builder emits Zero-Egress CSP by default, curated CDN CSP only when allowCdn=true, and @layer cascade
    const offlineShell = buildLiveVisualShellHtml(undefined, { allowCdn: false, compact: true });
    expect(offlineShell).toContain(`content="${GOAT_VIZ_CSP}"`);
    expect(GOAT_VIZ_CSP).toContain("connect-src 'none'");
    expect(offlineShell).not.toContain('data-goat-allow-cdn="true"');
    expect(offlineShell).not.toContain('data-goat-allow-cdn="1"');
    expect(offlineShell).toContain('data-density="compact"');

    const cdnShell = buildLiveVisualShellHtml(undefined, { allowCdn: true });
    expect(cdnShell).toContain(`content="${GOAT_VIZ_CDN_CSP}"`);
    expect(cdnShell).toContain('data-goat-allow-cdn="true"');
    expect(GOAT_VIZ_CDN_CSP).not.toContain("style-src 'unsafe-inline' https://cdnjs.cloudflare.com https://cdn.jsdelivr.net/npm/ https://esm.sh");

    // Strict Google Fonts & esm.sh script-only sanitization
    expect(sanitizeCdnResourceUrl("https://esm.sh/evil.css", "style")).toEqual({ ok: false });
    expect(sanitizeCdnResourceUrl("https://esm.sh/three@0.170.0?leak=1", "script")).toEqual({
      ok: true,
      url: "https://esm.sh/three@0.170.0",
      hostLabel: "esm.sh",
    });
    expect(
      sanitizeCdnResourceUrl(
        "https://fonts.googleapis.com/css2?family=Inter:wght@400&text=SECRET&leak=1",
        "style",
      ),
    ).toEqual({
      ok: true,
      url: "https://fonts.googleapis.com/css2?family=Inter%3Awght%40400",
      hostLabel: "Google Fonts",
    });
    expect(
      sanitizeCdnResourceUrl("https://fonts.googleapis.com/evil?family=Inter", "style"),
    ).toEqual({ ok: false });
    expect(
      sanitizeCdnResourceUrl("https://fonts.googleapis.com/css2?family=Inter=SECRET", "style"),
    ).toEqual({ ok: false });
    expect(
      sanitizeCdnResourceUrl(`https://fonts.googleapis.com/css2?family=${"A".repeat(121)}`, "style"),
    ).toEqual({ ok: false });

    // Cascade layer order & anti-slop CSS guardrails
    expect(GOAT_VIZ_KIT_CSS).toContain("@layer goat-host,goat-reset,goat-kit,goat-user;");
    expect(GOAT_VIZ_KIT_CSS).toContain("@layer goat-host{");
    expect(GOAT_VIZ_KIT_CSS).toContain("@layer goat-reset{");
    expect(GOAT_VIZ_KIT_CSS).toContain("@layer goat-kit{");
    expect(GOAT_VIZ_KIT_CSS).not.toContain("border-left:");
    expect(GOAT_VIZ_KIT_CSS).not.toContain("backdrop-filter");
    expect(GOAT_VIZ_KIT_CSS).not.toContain("will-change");
    expect(GOAT_VIZ_KIT_CSS).not.toContain(":has(");
    expect(GOAT_VIZ_KIT_CSS).toContain("container-type:inline-size");
    expect(GOAT_VIZ_KIT_CSS).toContain("word-break:keep-all");
    expect(GOAT_VIZ_KIT_CSS).toContain("text-wrap:balance");
  });

  it("replays N-byte streaming prefixes of a <style> + segmented <svg> + tabs fragment with monotonic non-shrinking height", () => {
    const fragment = [
      '<style>/* } */ #viz circle{fill:url(#g1)} .card::after{content:"}"} @media (max-width:480px){.card{padding:8px}}</style>',
      '<div class="nav nav-pills"><button data-tab-target="p1" aria-selected="true">Diagram</button><button data-tab-target="p2">Stats</button></div>',
      '<div data-tab-panel="p1"><svg id="viz" viewBox="0 0 240 120" style="width:100%"><defs><linearGradient id="g1"></linearGradient></defs><g data-tooltip="Node A"><circle cx="60" cy="60" r="24" data-tooltip="Dot 1"/></g></svg></div>',
      '<div data-tab-panel="p2"><div class="stat-grid"><div class="stat-card"><dl><dt>Latency</dt><dd>12ms</dd></dl></div></div></div>',
    ].join("");
    let streamHeight = 128;
    const simulatedHeights = [90, 140, 210, 160, 260, 190];
    let stepIdx = 0;
    for (let n = 16; n < fragment.length; n += 29) {
      const prefix = fragment.slice(0, n);
      const trimmed = trimIncompleteHtmlTail(prefix, false);
      // Never leaks an unclosed <style> or raw incomplete HTML tag tail
      const openStyles = (trimmed.match(/<style/gi) ?? []).length;
      const closeStyles = (trimmed.match(/<\/style>/gi) ?? []).length;
      expect(openStyles).toBe(closeStyles);
      expect(trimmed.lastIndexOf("<")).toBeLessThanOrEqual(trimmed.lastIndexOf(">"));
      const nextMeasured = simulatedHeights[stepIdx++ % simulatedHeights.length]!;
      const nextHeight = stepLiveVisualHeight(streamHeight, nextMeasured, false);
      expect(nextHeight).toBeGreaterThanOrEqual(streamHeight);
      streamHeight = nextHeight;
    }
    // Tall multi-section live visuals (3600px) expand cleanly up to HTML_RENDER_MAX_FIT_HEIGHT (20_000px)
    expect(stepLiveVisualHeight(240, 3600, false)).toBeGreaterThanOrEqual(3600);
    expect(stepLiveVisualHeight(240, 3600, true)).toBe(3600);
    expect(stepLiveVisualHeight(240, 25_000, true)).toBe(20_000);
  });
});
