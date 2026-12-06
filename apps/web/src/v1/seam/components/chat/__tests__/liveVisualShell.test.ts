// @vitest-environment node
import NodeVM from "node:vm";
import { describe, expect, it } from "vitest";
import {
  GOAT_VIZ_CSP,
  GOAT_VIZ_HANDSHAKE_TYPE,
} from "@goat/shared/htmlRender";
import {
  GOAT_LIVE_VISUAL_BOOTSTRAP_HTML,
  GOAT_LIVE_VISUAL_KIT_CSS,
  GOAT_VIZ_VISIBILITY_TYPE,
  buildLiveVisualShellHtml,
  extractCompleteCssPrefix,
  goatVizVisibilityMessage,
  parseLiveHtmlFenceMeta,
  sanitizeInlineStyleText,
  stepLiveVisualHeight,
  trimIncompleteHtmlTail,
} from "../liveVisualShell.ts";

class FakeMessagePort {
  private readonly listeners = new Map<string, Array<(event: { data: unknown }) => void>>();
  readonly sent: unknown[] = [];

  addEventListener(type: string, listener: (event: { data: unknown }) => void) {
    const list = this.listeners.get(type) ?? [];
    list.push(listener);
    this.listeners.set(type, list);
  }

  start() {}

  postMessage(data: unknown) {
    this.sent.push(data);
  }

  emit(data: unknown) {
    for (const listener of this.listeners.get("message") ?? []) {
      listener({ data });
    }
  }
}

class FakeMessageEvent {
  readonly data: unknown;
  readonly ports: ReadonlyArray<FakeMessagePort>;
  readonly source: unknown;

  constructor(data: unknown, ports: ReadonlyArray<FakeMessagePort>, source: unknown) {
    this.data = data;
    this.ports = ports;
    this.source = source;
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

function bootLiveShellVm() {
  const listeners = new Map<string, Array<(event: unknown) => void>>();
  const docListeners = new Map<string, Array<(event: unknown) => void>>();
  const attrs = new Map<string, string>();
  const classes = new Set<string>();
  const intervalRawCalls: unknown[][] = [];

  const styleEl = { textContent: "" };
  const parent = { postMessage: () => {} };

  const windowObj: Record<string, unknown> = {
    parent,
    innerHeight: 600,
    innerWidth: 800,
    setInterval: (...args: unknown[]) => {
      intervalRawCalls.push(args);
      return intervalRawCalls.length;
    },
    addEventListener: (type: string, fn: (event: unknown) => void) => {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
    removeEventListener: () => {},
    dispatchEvent: () => true,
  };
  windowObj.window = windowObj;

  const documentObj: Record<string, unknown> = {
    baseURI: "https://sandbox.invalid/",
    visibilityState: "visible",
    documentElement: {
      scrollHeight: 200,
      classList: {
        toggle: (name: string, force?: boolean) => {
          if (force) classes.add(name);
          else classes.delete(name);
          return force === true;
        },
      },
      getAttribute: (name: string) => attrs.get(name) ?? null,
      setAttribute: (name: string, value: string) => attrs.set(name, String(value)),
      removeAttribute: (name: string) => attrs.delete(name),
    },
    body: { scrollHeight: 200 },
    getElementById: (id: string) => (id === "goat-theme" ? styleEl : null),
    addEventListener: (type: string, fn: (event: unknown) => void) => {
      const list = docListeners.get(type) ?? [];
      list.push(fn);
      docListeners.set(type, list);
    },
    images: [],
  };

  const script = /<script>([\s\S]*?)<\/script>/.exec(GOAT_LIVE_VISUAL_BOOTSTRAP_HTML)?.[1];
  expect(script).toBeDefined();
  NodeVM.runInNewContext(script!, {
    window: windowObj,
    document: documentObj,
    location: { hash: "", pathname: "/", search: "" },
    history: { state: null, replaceState: () => {} },
    MessagePort: FakeMessagePort,
    MessageEvent: FakeMessageEvent,
    CustomEvent: FakeCustomEvent,
    setTimeout: () => 0,
  });

  const dispatch = (type: string, event: unknown) => {
    for (const fn of listeners.get(type) ?? []) fn(event);
  };

  return {
    windowObj,
    attrs,
    intervalRawCalls,
    handshake: () => {
      const port = new FakeMessagePort();
      dispatch("message", new FakeMessageEvent({ type: GOAT_VIZ_HANDSHAKE_TYPE }, [port], parent));
      return port;
    },
  };
}

describe("liveVisualShell (dedicated live-only shell)", () => {
  it("pauses offscreen animation state on goat/visibility and passes string setInterval through", () => {
    const vm = bootLiveShellVm();
    const port = vm.handshake();

    expect(GOAT_VIZ_VISIBILITY_TYPE).toBe("goat/visibility");
    port.emit(goatVizVisibilityMessage(false));
    expect(vm.attrs.get("data-goat-paused")).toBe("true");

    const setInt = vm.windowObj.setInterval as (fn: unknown, ms: number) => number;
    const beforeCalls = vm.intervalRawCalls.length;
    setInt("window.__tick = 1", 25);
    expect(vm.intervalRawCalls.length).toBe(beforeCalls + 1);
    expect(vm.intervalRawCalls[beforeCalls]?.[0]).toBe("window.__tick = 1");
    expect(vm.intervalRawCalls[beforeCalls]?.[1]).toBe(25);

    port.emit(goatVizVisibilityMessage(true));
    expect(vm.attrs.has("data-goat-paused")).toBe(false);
  });

  it("parses compact fence modifier, sanitizes inline styles into @layer goat-user, and enforces anti-slop CSS guardrails", () => {
    expect(parseLiveHtmlFenceMeta("wide compact")).toEqual({
      mode: "wide",
      title: null,
      compact: true,
    });
    expect(parseLiveHtmlFenceMeta('compact wide title="Overview"')).toEqual({
      mode: "wide",
      title: "Overview",
      compact: true,
    });

    const dirtyCss = [
      '@charset "utf-8";',
      '@import url("https://evil.example/a.css");',
      '.x { background: url(https://evil.example/px.png); background-image: url(" https://evil.example/spaced.png "); fill: url(#grad1); stroke: url(\'#grad2\'); }',
      ".ok { background: url(data:image/png;base64,AA==); }",
    ].join(" ");
    const cleanCss = sanitizeInlineStyleText(dirtyCss);
    expect(cleanCss).toMatch(/^@layer goat-user\{.*\}$/);
    expect(cleanCss).not.toContain("@charset");
    expect(cleanCss).not.toContain("@import");
    expect(cleanCss).not.toContain("evil.example");
    expect(cleanCss).toContain("url(#grad1)");
    expect(cleanCss).toContain("url('#grad2')");
    expect(cleanCss).toContain("url(data:image/png;base64,AA==)");

    expect(
      extractCompleteCssPrefix(
        '/* } */ .a::after{content:"}"} @media (max-width:480px){.b{gap:4px}} .unfinished{color:',
      ),
    ).toBe('/* } */ .a::after{content:"}"} @media (max-width:480px){.b{gap:4px}}');
    expect(extractCompleteCssPrefix(".only-open{padding:8px")).toBe("");
    expect(trimIncompleteHtmlTail("<style>.a{color:var(--accent)} .b{background:", false)).toBe(
      "<style>.a{color:var(--accent)}</style>",
    );

    const offlineShell = buildLiveVisualShellHtml(undefined, { compact: true });
    expect(offlineShell).toContain(
      '/url\\s*\\(\\s*([\'"]?)\\s*(?:(?:https?:)?\\/\\/|javascript:|vbscript:)[^)]*\\1\\s*\\)/gi',
    );
    expect(offlineShell).toContain(`content="${GOAT_VIZ_CSP}"`);
    expect(offlineShell).toContain('data-goat-live-visual="1"');
    expect(offlineShell).toContain('data-density="compact"');
    expect(offlineShell).toContain('<style id="goat-live-visual-kit">');

    expect(GOAT_LIVE_VISUAL_KIT_CSS).toContain("@layer goat-host,goat-reset,goat-kit,goat-user;");
    expect(GOAT_LIVE_VISUAL_KIT_CSS).toContain("@layer goat-host{");
    expect(GOAT_LIVE_VISUAL_KIT_CSS).toContain("@layer goat-reset{");
    expect(GOAT_LIVE_VISUAL_KIT_CSS).toContain("@layer goat-kit{");
    expect(GOAT_LIVE_VISUAL_KIT_CSS).not.toContain("border-left:");
    expect(GOAT_LIVE_VISUAL_KIT_CSS).not.toContain("backdrop-filter");
    expect(GOAT_LIVE_VISUAL_KIT_CSS).not.toContain("will-change");
    expect(GOAT_LIVE_VISUAL_KIT_CSS).not.toContain(":has(");
    expect(GOAT_LIVE_VISUAL_KIT_CSS).toContain("container-type:inline-size");
    expect(GOAT_LIVE_VISUAL_KIT_CSS).toContain("word-break:keep-all");
    expect(GOAT_LIVE_VISUAL_KIT_CSS).toMatch(/(?:^|[}"])th,td\{[^}]*word-break:keep-all;overflow-wrap:break-word/);
    expect(GOAT_LIVE_VISUAL_KIT_CSS).toContain("text-wrap:balance");
  });

  it("replays N-byte streaming prefixes with balanced <style> and monotonic height up to 20_000px", () => {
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
      const openStyles = (trimmed.match(/<style/gi) ?? []).length;
      const closeStyles = (trimmed.match(/<\/style>/gi) ?? []).length;
      expect(openStyles).toBe(closeStyles);
      expect(trimmed.lastIndexOf("<")).toBeLessThanOrEqual(trimmed.lastIndexOf(">"));
      const nextMeasured = simulatedHeights[stepIdx++ % simulatedHeights.length]!;
      const nextHeight = stepLiveVisualHeight(streamHeight, nextMeasured, false);
      expect(nextHeight).toBeGreaterThanOrEqual(streamHeight);
      streamHeight = nextHeight;
    }
    expect(stepLiveVisualHeight(240, 3600, false)).toBeGreaterThanOrEqual(3600);
    expect(stepLiveVisualHeight(240, 3600, true)).toBe(3600);
    expect(stepLiveVisualHeight(240, 25_000, true)).toBe(20_000);
  });
});
