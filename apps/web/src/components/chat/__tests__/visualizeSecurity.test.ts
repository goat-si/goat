// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { JSDOM } from "jsdom";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, MessageId, RunId } from "@goat2/contracts";
import { deriveMessagesTimelineRows } from "../MessagesTimeline.logic.ts";
import { goatVizBootstrapHtml } from "@goat2/client/runtime/shared/htmlRender";
import {
  GOAT_VIZ_CSP,
  LIVE_VISUAL_HEIGHT_DEBOUNCE_MS,
  LIVE_VISUAL_HEIGHT_STEP_PX,
  LIVE_VISUAL_PATCH_THROTTLE_MS,
  WIDGET_STREAM_MAX_BYTES,
} from "@goat2/client/html-render";
import {
  parseLiveHtmlFenceMeta,
  stepLiveVisualHeight,
  trimIncompleteHtmlTail,
} from "~/lib/liveVisual/liveVisualShell.ts";
import {
  GOAT_LIVE_VISUAL_KIT_CSS,
  buildLiveVisualShellHtml,
} from "~/lib/liveVisual/liveVisualShellDocument.ts";
import { RenderErrorBoundary } from "../../RenderErrorBoundary.tsx";
import ChatMarkdown from "../../ChatMarkdown.tsx";
import { LiveVisualFrame } from "../LiveVisualFrame.tsx";
import { useHtmlRenderTheme } from "../../../hooks/useHtmlRenderTheme.ts";
import {
  MAX_ACTIVE_WEB_WIDGETS,
  WIDGET_HYDRATION_DEBOUNCE_MS,
  __resetWidgetViewportLruForTests,
  createWidgetViewportLru,
} from "../../../timeline/widgetViewportLru.ts";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "~/lib/themePalettes.ts";

const DEFAULT_PALETTES = { dark: GOAT_DARK_THEME_COLORS, light: GOAT_LIGHT_THEME_COLORS };
const GOAT_VIZ_BOOTSTRAP_HTML = goatVizBootstrapHtml(DEFAULT_PALETTES);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("goat2-local");
let cleanup: (() => void) | null = null;

function readWorkspaceFile(relativeFromHere: string): string {
  return readFileSync(fileURLToPath(new URL(relativeFromHere, import.meta.url)), "utf8");
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  __resetWidgetViewportLruForTests();
  vi.useRealTimers();
});

describe("Part 12 Visualize — Static Security, CSP & Clean-Slate Invariants", () => {
  const auditedSources: ReadonlyArray<readonly [string, string]> = [
    ["LiveVisualFrame.tsx", "../LiveVisualFrame.tsx"],
    ["HtmlRenderFrame.tsx", "../HtmlRenderFrame.tsx"],
    ["HtmlRenderDialog.tsx", "../HtmlRenderDialog.tsx"],
    ["BrowserDocumentFrame.tsx", "../../files/BrowserDocumentFrame.tsx"],
    ["useHtmlRenderTheme.ts", "../../../hooks/useHtmlRenderTheme.ts"],
    ["shared htmlRender.ts", "../../../../../../packages/goat2-client/runtime/shared/htmlRender.ts"],
  ];

  it("bans allow-same-origin across all Visualize frames and shared modules", () => {
    for (const [label, relPath] of auditedSources) {
      const source = readWorkspaceFile(relPath);
      const codeOnly = source
        .replace(/\/\*[\s\S]*?\*\//g, "")
        .replace(/\/\/[^\n]*/g, "");
      expect(codeOnly, `${label} must never grant allow-same-origin`).not.toContain("allow-same-origin");
    }
  });

  it("removes all legacy t3-* and t3/ protocol aliases (Clean-Slate)", () => {
    for (const [label, relPath] of auditedSources) {
      const source = readWorkspaceFile(relPath);
      expect(source, `${label} must not contain t3- legacy identifiers`).not.toMatch(/\bt3-/);
      expect(source, `${label} must not contain t3/ legacy methods`).not.toMatch(/\bt3\//);
      expect(source, `${label} must not import legacyT3Names`).not.toContain("legacyT3Names");
    }
  });

  it("bundles the one htmlRender.ts of @goat2/client", () => {
    // HtmlRenderFrame.tsx imports it by its package path; the package export maps that path to the audited file.
    const client = JSON.parse(readWorkspaceFile("../../../../../../packages/goat2-client/package.json")) as {
      readonly exports: Record<string, { readonly import?: string }>;
    };
    expect(client.exports["./runtime/*"]?.import).toBe("./runtime/*.ts");
    expect(readWorkspaceFile("../HtmlRenderFrame.tsx")).toMatch(/from "@goat2\/client\/runtime\/shared\/htmlRender"/);
  });

  it("enforces strict zero-egress CSP and opaque-origin sandbox in LiveVisualFrame and bootstrap", () => {
    expect(GOAT_VIZ_CSP).toContain("default-src 'none'");
    expect(GOAT_VIZ_CSP).toContain("connect-src blob: data:");
    expect(GOAT_VIZ_CSP).toContain("frame-src 'none'");
    expect(GOAT_VIZ_CSP).toContain("object-src 'none'");
    expect(GOAT_VIZ_CSP).toContain("base-uri 'none'");
    expect(GOAT_VIZ_CSP).toContain("form-action 'none'");
    expect(GOAT_VIZ_CSP).not.toContain("https:");

    const frameSrc = readWorkspaceFile("../LiveVisualFrame.tsx");
    expect(frameSrc).toContain('sandbox="allow-scripts allow-forms"');
    expect(frameSrc).toContain('referrerPolicy="no-referrer"');
    expect(frameSrc).toContain("layout style");
    expect(frameSrc).not.toContain("backdrop-filter");
    expect(frameSrc).not.toContain("backdrop-blur");
    expect(frameSrc).not.toContain("will-change");
    expect(frameSrc).not.toContain(":has(");

    expect(GOAT_VIZ_BOOTSTRAP_HTML).not.toContain("backdrop-filter");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).not.toContain("will-change");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("MessagePort");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("themechange");
  });

  it("builds a full opaque-origin srcdoc shell embedding strict CSP, x-dns-prefetch-control, and goat-viz-root", () => {
    const shell = buildLiveVisualShellHtml();
    expect(shell).toContain("<!doctype html>");
    expect(shell).toContain('http-equiv="Content-Security-Policy"');
    expect(shell).toContain('http-equiv="x-dns-prefetch-control" content="off"');
    expect(shell).toContain("default-src 'none'");
    expect(shell).toContain('<div id="goat-viz-root"></div>');
    expect(shell).not.toMatch(/\bt3-/);
  });

  it("hardens bootstrap against Object.prototype.toJSON, DOM clobbering, SVG namespace loss, dangerous tags, and ResizeObserver isFinal bypass", () => {
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("Object.create");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("Object.defineProperty");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("meta[http-equiv],base,link,iframe,object,embed");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("setAttributeNS");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("namespaceURI");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("formaction");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("vbscript");
    // ResizeObserver must NEVER pass isFinalState/true (would bypass SLACK & 40/2s breaker)
    expect(GOAT_VIZ_BOOTSTRAP_HTML).not.toContain("ResizeObserver(function(){measureAndReport(isFinalState)");
  });
});

describe("Part 12 Visualize — Stepped Height, Throttle & Fence Parsing", () => {
  it("uses 100-150ms throttle, 64-80px height step, 250ms debounce, and 256 KiB byte cap", () => {
    expect(LIVE_VISUAL_PATCH_THROTTLE_MS).toBeGreaterThanOrEqual(100);
    expect(LIVE_VISUAL_PATCH_THROTTLE_MS).toBeLessThanOrEqual(150);
    expect(LIVE_VISUAL_HEIGHT_STEP_PX).toBeGreaterThanOrEqual(64);
    expect(LIVE_VISUAL_HEIGHT_STEP_PX).toBeLessThanOrEqual(80);
    expect(LIVE_VISUAL_HEIGHT_DEBOUNCE_MS).toBe(250);
    expect(WIDGET_STREAM_MAX_BYTES).toBe(256 * 1024);
  });

  it("grows height monotonically in quantum steps while streaming and snaps on isFinal", () => {
    const first = stepLiveVisualHeight(0, 90, false);
    expect(first % LIVE_VISUAL_HEIGHT_STEP_PX).toBe(0);
    expect(first).toBeGreaterThanOrEqual(90);

    // Small growth within same step quantum does not cause reflow
    const sameStep = stepLiveVisualHeight(first, first - 4, false);
    expect(sameStep).toBe(first);

    // Streaming never shrinks height
    const noShrink = stepLiveVisualHeight(first, 50, false);
    expect(noShrink).toBe(first);

    // Crossing quantum grows monotonically
    const grown = stepLiveVisualHeight(first, first + 25, false);
    expect(grown).toBeGreaterThan(first);
    expect(grown % LIVE_VISUAL_HEIGHT_STEP_PX).toBe(0);

    // Final snap uses exact measured height (including shrinking to fit)
    const snapped = stepLiveVisualHeight(grown, 183, true);
    expect(snapped).toBe(183);
  });

  it("trims incomplete tags and unclosed style blocks while streaming, preserving final html", () => {
    expect(trimIncompleteHtmlTail('<div class="card">Hello</div><span cl', false)).toBe(
      '<div class="card">Hello</div>',
    );
    expect(trimIncompleteHtmlTail("<p>ok</p><style>.a{color:red", false)).toBe("<p>ok</p>");
    expect(trimIncompleteHtmlTail("<div>done</di", false)).toBe("<div>done");
    expect(trimIncompleteHtmlTail('<div class="card">Hi</div><style>.a{color:red}</style>', true)).toBe(
      '<div class="card">Hi</div><style>.a{color:red}</style>',
    );
  });

  it("parses live-html fence meta for inline/wide, compact, and optional title", () => {
    expect(parseLiveHtmlFenceMeta(undefined)).toEqual({
      mode: "inline",
      title: null,
      compact: false,
    });
    expect(parseLiveHtmlFenceMeta("wide")).toEqual({
      mode: "wide",
      title: null,
      compact: false,
    });
    expect(parseLiveHtmlFenceMeta('mode=wide title="Latency Flamechart"')).toEqual({
      mode: "wide",
      title: "Latency Flamechart",
      compact: false,
    });
    expect(parseLiveHtmlFenceMeta("title='KPI Grid'")).toEqual({
      mode: "inline",
      title: "KPI Grid",
      compact: false,
    });
    expect(parseLiveHtmlFenceMeta('compact wide title="KPI Grid"')).toEqual({
      mode: "wide",
      title: "KPI Grid",
      compact: true,
    });
  });
});

describe("Part 12 Visualize — Viewport LRU (MAX_ACTIVE_WEB_WIDGETS = 4)", () => {
  it("enforces at most 4 active iframes and preserves pinned streaming widgets", () => {
    expect(MAX_ACTIVE_WEB_WIDGETS).toBe(4);
    const lru = createWidgetViewportLru(MAX_ACTIVE_WEB_WIDGETS);
    const active = new Map<string, boolean>();
    const unsubs: Array<() => void> = [];

    for (let i = 0; i < 10; i++) {
      const id = `widget-${i}`;
      const el = document.createElement("div");
      const unsub = lru.register({
        id,
        element: el,
        pinned: i === 0,
        onActiveChange: (isActive) => active.set(id, isActive),
      });
      unsubs.push(unsub);
      lru.setVisible(id, true);
    }

    const activeIds = [...active.entries()].filter(([, v]) => v).map(([k]) => k);
    expect(activeIds.length).toBeLessThanOrEqual(MAX_ACTIVE_WEB_WIDGETS);
    expect(activeIds).toContain("widget-0"); // pinned streaming widget stays active
    expect(activeIds).toContain("widget-9"); // most recently visible widget stays active

    // Rehydrating an evicted widget activates it and keeps active count <= 4
    lru.touch("widget-2");
    const afterTouch = [...active.entries()].filter(([, v]) => v).map(([k]) => k);
    expect(afterTouch.length).toBeLessThanOrEqual(MAX_ACTIVE_WEB_WIDGETS);
    expect(afterTouch).toContain("widget-2");
    expect(afterTouch).toContain("widget-0");

    // Cached height is preserved for dehydrated placeholders (0px jump)
    lru.setCachedHeight("widget-3", 312);
    expect(lru.getCachedHeight("widget-3")).toBe(312);

    for (const unsub of unsubs) unsub();
    lru.dispose();
  });
});

describe("Part 12 Visualize — LiveVisualFrame & ChatMarkdown Runtime", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  it("detects live-html and live-html wide fences in ChatMarkdown and mounts 1-time shell iframe without srcdoc CSP inheritance", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    const markdown = [
      "Before chart",
      "",
      "```live-html wide",
      '<div class="card">Streaming chart</div>',
      "```",
      "",
      "After chart",
    ].join("\n");

    await act(async () => {
      root.render(
        createElement(ChatMarkdown, {
          text: markdown,
          cwd: undefined,
          environmentId: ENV_ID,
          isStreaming: false,
        }),
      );
    });

    expect(host.textContent).toContain("Before chart");
    expect(host.textContent).toContain("After chart");
    const wrapper = host.querySelector<HTMLElement>("[data-live-visual]");
    expect(wrapper).not.toBeNull();
    expect(wrapper?.getAttribute("data-visual-mode")).toBe("wide");

    const iframe = host.querySelector<HTMLIFrameElement>("iframe");
    expect(iframe).not.toBeNull();
    expect(iframe?.getAttribute("sandbox")).toBe("allow-scripts allow-forms");
    expect(iframe?.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(iframe?.getAttribute("srcdoc")).toBeNull();
    const initialSrc = iframe?.getAttribute("src") ?? "";
    expect(initialSrc.startsWith("/live-visual-shell.html#goat-theme=")).toBe(true);

    // Streaming updates must NOT reload shell src (1-time shell load invariant)
    const updatedMarkdown = [
      "Before chart",
      "",
      "```live-html wide",
      '<div class="card">Streaming chart updated</div>',
    ].join("\n");
    await act(async () => {
      root.render(
        createElement(ChatMarkdown, {
          text: updatedMarkdown,
          cwd: undefined,
          environmentId: ENV_ID,
          isStreaming: true,
        }),
      );
    });
    const iframeAfter = host.querySelector<HTMLIFrameElement>("iframe");
    expect(iframeAfter?.getAttribute("src")).toBe(initialSrc);
  });

  it("renders a reply starting directly at offset 0 with fenced live-html (<style> + <div.viz-console> + <script>) and keeps expand button outside iframe bounds", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    const postedToFrame: unknown[] = [];
    let hostPortHandler: ((event: MessageEvent) => void) | null = null;
    const originalMessageChannel = globalThis.MessageChannel;
    class FakeMessageChannel {
      port1 = {
        postMessage: (msg: unknown) => postedToFrame.push(msg),
        addEventListener: (type: string, fn: (ev: MessageEvent) => void) => {
          if (type === "message") hostPortHandler = fn;
        },
        removeEventListener: () => {},
        start: () => {},
        close: () => {},
      };
      port2 = {};
    }
    vi.stubGlobal("MessageChannel", FakeMessageChannel);

    try {
      const offsetZeroReply = [
        '```live-html title="Live Status"',
        "<style>.sub{color:var(--muted);background:var(--muted)}</style>",
        '<div class="viz-console"><div class="stat-grid"><div class="stat-card"><span class="stat-label">State</span><span class="stat-value">OK</span></div></div><p class="sub">Meta</p></div>',
        "<script>document.title='ok';</script>",
        "```",
      ].join("\n");

      await act(async () => {
        root.render(
          createElement(ChatMarkdown, {
            text: offsetZeroReply,
            cwd: undefined,
            environmentId: ENV_ID,
            isStreaming: false,
            streamingId: "msg-offset-0",
          }),
        );
      });

      const wrapper = host.querySelector<HTMLElement>("[data-live-visual]");
      expect(wrapper).not.toBeNull();
      expect(wrapper?.getAttribute("data-visual-id")).toBe("live-html:msg-offset-0:0:0");
      const iframe = wrapper?.querySelector<HTMLIFrameElement>("iframe");
      expect(iframe).not.toBeNull();
      expect(iframe?.getAttribute("src")?.startsWith("/live-visual-shell.html#goat-theme=")).toBe(true);

      // Expand button lives in a dedicated <header data-visual-toolbar> BEFORE the iframe container (zero overlap)
      const toolbar = wrapper?.querySelector<HTMLElement>('header[data-visual-toolbar="true"]');
      const frameBox = wrapper?.querySelector<HTMLElement>("[data-live-visual] > div");
      expect(toolbar).not.toBeNull();
      expect(frameBox).not.toBeNull();
      expect(toolbar?.contains(iframe ?? null)).toBe(false);
      expect(frameBox?.querySelector('button[aria-label]')).toBeNull();
      expect(toolbar?.querySelector('button[aria-label]')).not.toBeNull();
      expect(toolbar?.className).not.toContain("absolute");

      // Handshake + goat/ready makes the iframe visibly opacity-100 and removes skeleton
      await act(async () => {
        iframe?.dispatchEvent(new Event("load"));
      });
      const patchMsg = postedToFrame.find(
        (m) => typeof m === "object" && m !== null && (m as { type?: string }).type === "goat/patch",
      ) as { html?: string; isFinal?: boolean } | undefined;
      expect(patchMsg?.isFinal).toBe(true);
      expect(patchMsg?.html).toContain('class="viz-console"');
      expect(patchMsg?.html).toContain("<script>document.title='ok';</script>");

      await act(async () => {
        hostPortHandler?.({ data: { type: "goat/ready", height: 180 } } as MessageEvent);
      });
      expect(wrapper?.querySelector('[data-visual-skeleton="true"]')).toBeNull();
      expect(iframe?.className).toContain("opacity-100");
    } finally {
      vi.stubGlobal("MessageChannel", originalMessageChannel);
    }
  });

  it("handles file-drag pointerEvents passthrough and silent error banner with 1-click Fix visual", async () => {
    const onFixVisual = vi.fn();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    // Mock MessageChannel so we can drive the port directly in jsdom
    const postedToFrame: unknown[] = [];
    let hostPortHandler: ((event: MessageEvent) => void) | null = null;
    const originalMessageChannel = globalThis.MessageChannel;
    class FakeMessageChannel {
      port1 = {
        postMessage: (msg: unknown) => postedToFrame.push(msg),
        addEventListener: (type: string, fn: (ev: MessageEvent) => void) => {
          if (type === "message") hostPortHandler = fn;
        },
        removeEventListener: () => {},
        start: () => {},
        close: () => {},
      };
      port2 = {};
    }
    vi.stubGlobal("MessageChannel", FakeMessageChannel);

    try {
      await act(async () => {
        root.render(
          createElement(LiveVisualFrame, {
            id: "viz-test-1",
            html: '<div class="card">Chart</div>',
            isFinal: false,
            mode: "inline",
            title: "Test Visual",
            onFixVisual,
          }),
        );
      });

      const iframe = host.querySelector<HTMLIFrameElement>("iframe");
      expect(iframe).not.toBeNull();

      // Trigger load to complete MessageChannel handshake
      await act(async () => {
        iframe?.dispatchEvent(new Event("load"));
      });

      // File drag disables iframe pointer events, drop restores it
      await act(async () => {
        window.dispatchEvent(new Event("dragenter"));
      });
      expect(iframe?.style.pointerEvents).toBe("none");

      await act(async () => {
        window.dispatchEvent(new Event("drop"));
      });
      expect(iframe?.style.pointerEvents).not.toBe("none");

      // Simulate goat/error from frame -> silent inline banner, 0 auto-retries
      await act(async () => {
        hostPortHandler?.(
          new MessageEvent("message", {
            data: { type: "goat/error", kind: "runtime", message: "ReferenceError: chart is not defined", line: 4 },
          }),
        );
      });
      expect(onFixVisual).not.toHaveBeenCalled();

      const fixButton = Array.from(host.querySelectorAll("button")).find((btn) =>
        btn.textContent?.includes("Fix visual"),
      );
      expect(fixButton).toBeDefined();
      await act(async () => {
        fixButton?.click();
      });
      expect(onFixVisual).toHaveBeenCalledTimes(1);
      expect(onFixVisual.mock.calls[0]?.[0]).toMatchObject({
        message: "ReferenceError: chart is not defined",
      });

      // Verify 100-150ms throttle on rapid streaming goat/patch updates & immediate flush on isFinal
      const countPatches = () =>
        postedToFrame.filter(
          (msg) => typeof msg === "object" && msg !== null && (msg as { type?: unknown }).type === "goat/patch",
        ).length;
      const beforeBurst = countPatches();
      await act(async () => {
        root.render(
          createElement(LiveVisualFrame, {
            id: "viz-test-1",
            html: '<div class="card">Chunk 1</div>',
            isFinal: false,
            mode: "inline",
            title: "Test Visual",
            onFixVisual,
          }),
        );
      });
      await act(async () => {
        root.render(
          createElement(LiveVisualFrame, {
            id: "viz-test-1",
            html: '<div class="card">Chunk 2</div>',
            isFinal: false,
            mode: "inline",
            title: "Test Visual",
            onFixVisual,
          }),
        );
      });
      // Within 120ms window, burst is throttled instead of posting every chunk immediately
      expect(countPatches() - beforeBurst).toBeLessThanOrEqual(1);
      await act(async () => {
        vi.advanceTimersByTime(LIVE_VISUAL_PATCH_THROTTLE_MS + 10);
      });
      expect(countPatches() - beforeBurst).toBeGreaterThanOrEqual(1);

      // Final chunk flushes immediately with isFinal: true
      const beforeFinal = countPatches();
      await act(async () => {
        root.render(
          createElement(LiveVisualFrame, {
            id: "viz-test-1",
            html: '<div class="card">Final</div>',
            isFinal: true,
            mode: "inline",
            title: "Test Visual",
            onFixVisual,
          }),
        );
      });
      expect(countPatches()).toBe(beforeFinal + 1);
      const lastPatch = postedToFrame
        .filter((m) => typeof m === "object" && m !== null && (m as { type?: unknown }).type === "goat/patch")
        .at(-1) as { isFinal?: boolean; html?: string } | undefined;
      expect(lastPatch?.isFinal).toBe(true);
      expect(lastPatch?.html).toContain("Final");

      // Live goat/theme sync reflects data-high-contrast & data-reduced-motion attributes
      const countThemes = () =>
        postedToFrame.filter(
          (msg) => typeof msg === "object" && msg !== null && (msg as { type?: unknown }).type === "goat/theme",
        ).length;
      const themesBefore = countThemes();
      await act(async () => {
        document.documentElement.setAttribute("data-high-contrast", "true");
        document.documentElement.setAttribute("data-reduced-motion", "true");
        await Promise.resolve();
      });
      expect(countThemes()).toBeGreaterThan(themesBefore);
      const latestTheme = postedToFrame
        .filter((m) => typeof m === "object" && m !== null && (m as { type?: unknown }).type === "goat/theme")
        .at(-1) as { highContrast?: boolean; reducedMotion?: boolean } | undefined;
      expect(latestTheme?.highContrast).toBe(true);
      expect(latestTheme?.reducedMotion).toBe(true);
      await act(async () => {
        document.documentElement.removeAttribute("data-high-contrast");
        document.documentElement.removeAttribute("data-reduced-motion");
        await Promise.resolve();
      });

      // 2nd iframe load event (self-navigation attempt) MUST revoke MessagePort & block further patches
      const beforeSecondLoad = postedToFrame.length;
      await act(async () => {
        iframe?.dispatchEvent(new Event("load"));
      });
      await act(async () => {
        root.render(
          createElement(LiveVisualFrame, {
            id: "viz-test-1",
            html: '<div class="card">After nav hijack</div>',
            isFinal: true,
            mode: "inline",
            title: "Test Visual",
            onFixVisual,
          }),
        );
      });
      // After 2nd load revocation, host MUST NOT send any more messages to the navigated iframe
      expect(postedToFrame.length).toBe(beforeSecondLoad);
      expect(host.querySelector('[data-visual-error-banner="true"]')?.textContent).toContain(
        "navigation",
      );
    } finally {
      vi.stubGlobal("MessageChannel", originalMessageChannel);
    }
  });

  it("isolates a broken visual inside RenderErrorBoundary without crashing surrounding timeline content", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };
    const consoleErrorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    function BrokenVisual(): never {
      throw new Error("Simulated visual crash");
    }
    try {
      await act(async () => {
        root.render(
          createElement(
            "div",
            null,
            createElement("p", null, "Surrounding timeline message survives"),
            createElement(
              RenderErrorBoundary as React.ComponentType<Omit<React.ComponentProps<typeof RenderErrorBoundary>, "children"> & { children?: React.ReactNode }>,
              { fallback: createElement("pre", null, "Fallback source code") },
              createElement(BrokenVisual),
            ),
          ),
        );
      });
      expect(host.textContent).toContain("Surrounding timeline message survives");
      expect(host.textContent).toContain("Fallback source code");
    } finally {
      consoleErrorSpy.mockRestore();
    }
  });

  it("defeats DOM clobbering, obfuscated URLs, dangerous tags, and preserves SVG namespaceURI in live bootstrap", () => {
    const dom = new JSDOM(buildLiveVisualShellHtml(), {
      runScripts: "dangerously",
      url: "https://sandbox.invalid/",
    });
    try {
      const win = dom.window as unknown as Window & {
        Element: typeof Element;
        MouseEvent: typeof MouseEvent;
        __goatVizPatch: (p: { html: string; isFinal: boolean; seq: number }) => void;
      };
      const doc = win.document;
      const rootEl = doc.getElementById("goat-viz-root")!;
      const patchFn = win.__goatVizPatch;
      expect(typeof patchFn).toBe("function");

      // 1. Streaming patch with DOM-clobbering form + obfuscated javascript/vbscript/formaction + blocked tags + SVG
      patchFn({
        seq: 1,
        isFinal: false,
        html: [
          '<meta http-equiv="refresh" content="0;url=https://evil.example">',
          '<base href="https://evil.example">',
          '<link rel="dns-prefetch" href="//exfil.example">',
          '<iframe src="https://evil.example"></iframe>',
          '<object data="https://evil.example"></object>',
          '<embed src="https://evil.example">',
          '<form onclick="evil()" action="java\tscript:alert(1)">',
          '<input name="attributes"><input name="firstChild"><input name="nodeType"><input name="tagName">',
          '<button formaction="vbscript:evil()">Go</button>',
          '<a href="data:text/html,<script>alert(1)</script>">Bad</a>',
          "</form>",
          '<svg viewBox="0 0 10 10"><circle cx="5" cy="5" r="4"></circle></svg>',
        ].join(""),
      });

      expect(rootEl.querySelector("meta,base,link,iframe,object,embed")).toBeNull();
      const form = rootEl.querySelector("form");
      expect(form).not.toBeNull();
      expect(win.Element.prototype.getAttribute.call(form, "onclick")).toBeNull();
      expect(win.Element.prototype.getAttribute.call(form, "action")).toBeNull();
      const btn = rootEl.querySelector("button");
      expect(win.Element.prototype.getAttribute.call(btn, "formaction")).toBeNull();
      expect(win.Element.prototype.hasAttribute.call(btn, "disabled")).toBe(true);
      const badLink = rootEl.querySelector("a");
      expect(win.Element.prototype.getAttribute.call(badLink, "href")).toBeNull();
      const svg = rootEl.querySelector("svg");
      const circle = rootEl.querySelector("circle");
      expect(svg?.namespaceURI).toBe("http://www.w3.org/2000/svg");
      expect(circle?.namespaceURI).toBe("http://www.w3.org/2000/svg");

      // 2. Final patch unlocks controls, keeps SVG namespace intact, and STILL strips dangerous URLs & srcdoc
      patchFn({
        seq: 2,
        isFinal: true,
        html: [
          '<button id="ok-btn" formaction="javascript:evil()">Done</button>',
          '<a id="bad-final-link" href="data:text/html,<script>alert(1)</script>">Bad</a>',
          '<a id="bad-tab-link" href="java\tscript:alert(1)">Tab</a>',
          '<img id="bad-svg-img" src="data:image/svg+xml,<svg onload=alert(1)>">',
          '<img id="ok-png-img" src="data:image/png;base64,iVBORw0KGgo=">',
          '<div id="bad-srcdoc" srcdoc="<script>alert(1)</script>"></div>',
          '<svg viewBox="0 0 20 20"><circle cx="10" cy="10" r="8"></circle></svg>',
        ].join(""),
      });
      expect(rootEl.querySelector("#ok-btn")?.hasAttribute("disabled")).toBe(false);
      expect(rootEl.querySelector("#ok-btn")?.getAttribute("formaction")).toBeNull();
      expect(rootEl.querySelector("#bad-final-link")?.getAttribute("href")).toBeNull();
      expect(rootEl.querySelector("#bad-tab-link")?.getAttribute("href")).toBeNull();
      expect(rootEl.querySelector("#bad-svg-img")?.getAttribute("src")).toBeNull();
      expect(rootEl.querySelector("#ok-png-img")?.getAttribute("src")).toBe(
        "data:image/png;base64,iVBORw0KGgo=",
      );
      expect(rootEl.querySelector("#bad-srcdoc")?.getAttribute("srcdoc")).toBeNull();
      expect(rootEl.querySelector("svg")?.namespaceURI).toBe("http://www.w3.org/2000/svg");
      expect(rootEl.querySelector("circle")?.getAttribute("r")).toBe("8");

      // 3. Clicking a non-http(s) link always calls preventDefault() so the iframe never self-navigates
      const rawDangerLink = doc.createElement("a");
      rawDangerLink.setAttribute("href", "data:text/html,<h1>pwn</h1>");
      rootEl.appendChild(rawDangerLink);
      const clickEv = new win.MouseEvent("click", { bubbles: true, cancelable: true });
      rawDangerLink.dispatchEvent(clickEv);
      expect(clickEv.defaultPrevented).toBe(true);
    } finally {
      dom.window.close();
    }
  });
});

describe("Live Visuals — Streaming Declarative Tabs, Offline Kit & Scroll Perf", () => {
  function mountIsolatedShell(options?: { compact?: boolean }) {
    const dom = new JSDOM(buildLiveVisualShellHtml(undefined, options), {
      runScripts: "dangerously",
      url: "https://sandbox.invalid/",
    });
    const win = dom.window as unknown as Window & {
      __goatVizPatch: (p: { html: string; isFinal: boolean; seq: number }) => void;
    };
    const rootEl = dom.window.document.getElementById("goat-viz-root")!;
    return { dom, win, doc: dom.window.document, rootEl };
  }

  it("auto-follows streaming tabs 1->2->3 live, exempts tab triggers from disabled, and restores default tab on isFinal", () => {
    const { dom, win, doc, rootEl } = mountIsolatedShell();
    try {
      const scrollSpy = vi.fn();
      dom.window.HTMLElement.prototype.scrollIntoView = scrollSpy;

      // Chunk 1: tabs + Tab 1 starts streaming, Tab 2 & 3 empty
      win.__goatVizPatch({
        seq: 1,
        isFinal: false,
        html: [
          '<div class="nav nav-pills" id="metrics-tabs">',
          '<button id="t1" data-tab-target="overview" aria-selected="true">Overview</button>',
          '<button id="t2" data-tab-target="latency">Latency</button>',
          '<button id="t3" data-tab-target="errors">Errors</button>',
          "</div>",
          '<button id="action-btn">Export</button>',
          '<div data-tab-panel="overview"><div class="stat-card">KPI 1</div></div>',
          '<div data-tab-panel="latency"></div>',
          '<div data-tab-panel="errors"></div>',
        ].join(""),
      });

      const t1 = doc.getElementById("t1")!;
      const t2 = doc.getElementById("t2")!;
      const t3 = doc.getElementById("t3")!;
      const actionBtn = doc.getElementById("action-btn")!;
      expect(t1.hasAttribute("disabled")).toBe(false);
      expect(t2.hasAttribute("disabled")).toBe(false);
      expect(t3.hasAttribute("disabled")).toBe(false);
      expect(actionBtn.hasAttribute("disabled")).toBe(true);
      expect(t1.getAttribute("aria-selected")).toBe("true");
      expect(t1.getAttribute("data-goat-tab-streaming")).toBe("1");
      expect((rootEl.querySelector('[data-tab-panel="overview"]') as HTMLElement).hidden).toBe(false);
      expect((rootEl.querySelector('[data-tab-panel="latency"]') as HTMLElement).hidden).toBe(true);

      // Chunk 2: Tab 2 receives its very first element -> immediate live auto-switch to Tab 2
      win.__goatVizPatch({
        seq: 2,
        isFinal: false,
        html: [
          '<div class="nav nav-pills" id="metrics-tabs">',
          '<button id="t1" data-tab-target="overview" aria-selected="true">Overview</button>',
          '<button id="t2" data-tab-target="latency">Latency</button>',
          '<button id="t3" data-tab-target="errors">Errors</button>',
          "</div>",
          '<button id="action-btn">Export</button>',
          '<div data-tab-panel="overview"><div class="stat-card">KPI 1</div></div>',
          '<div data-tab-panel="latency"><div class="bar-row"></div></div>',
          '<div data-tab-panel="errors"></div>',
        ].join(""),
      });
      expect(t2.getAttribute("aria-selected")).toBe("true");
      expect(t2.getAttribute("data-goat-tab-streaming")).toBe("1");
      expect(t1.hasAttribute("data-goat-tab-streaming")).toBe(false);
      expect((rootEl.querySelector('[data-tab-panel="latency"]') as HTMLElement).hidden).toBe(false);
      expect((rootEl.querySelector('[data-tab-panel="overview"]') as HTMLElement).hidden).toBe(true);

      // Chunk 3: Tab 3 starts streaming -> immediate live auto-switch to Tab 3
      win.__goatVizPatch({
        seq: 3,
        isFinal: false,
        html: [
          '<div class="nav nav-pills" id="metrics-tabs">',
          '<button id="t1" data-tab-target="overview" aria-selected="true">Overview</button>',
          '<button id="t2" data-tab-target="latency">Latency</button>',
          '<button id="t3" data-tab-target="errors">Errors</button>',
          "</div>",
          '<button id="action-btn">Export</button>',
          '<div data-tab-panel="overview"><div class="stat-card">KPI 1</div></div>',
          '<div data-tab-panel="latency"><div class="bar-row">p95 18ms</div></div>',
          '<div data-tab-panel="errors"><p>0 errors</p></div>',
        ].join(""),
      });
      expect(t3.getAttribute("aria-selected")).toBe("true");
      expect(t3.getAttribute("data-goat-tab-streaming")).toBe("1");
      expect((rootEl.querySelector('[data-tab-panel="errors"]') as HTMLElement).hidden).toBe(false);

      // Final chunk: user did NOT click -> clears streaming dots & restores original default Tab 1
      win.__goatVizPatch({
        seq: 4,
        isFinal: true,
        html: [
          '<div class="nav nav-pills" id="metrics-tabs">',
          '<button id="t1" data-tab-target="overview" aria-selected="true">Overview</button>',
          '<button id="t2" data-tab-target="latency">Latency</button>',
          '<button id="t3" data-tab-target="errors">Errors</button>',
          "</div>",
          '<button id="action-btn">Export</button>',
          '<div data-tab-panel="overview"><div class="stat-card">KPI 1</div></div>',
          '<div data-tab-panel="latency"><div class="bar-row">p95 18ms</div></div>',
          '<div data-tab-panel="errors"><p>0 errors</p></div>',
        ].join(""),
      });
      expect(t1.getAttribute("aria-selected")).toBe("true");
      expect(t3.getAttribute("aria-selected")).toBe("false");
      expect(t1.hasAttribute("data-goat-tab-streaming")).toBe(false);
      expect(t2.hasAttribute("data-goat-tab-streaming")).toBe(false);
      expect(t3.hasAttribute("data-goat-tab-streaming")).toBe(false);
      expect((rootEl.querySelector('[data-tab-panel="overview"]') as HTMLElement).hidden).toBe(false);
      expect((rootEl.querySelector('[data-tab-panel="errors"]') as HTMLElement).hidden).toBe(true);
      expect(actionBtn.hasAttribute("disabled")).toBe(false);
      expect(scrollSpy).not.toHaveBeenCalled();
    } finally {
      dom.window.close();
    }
  });

  it("latches sticky user-click override (including ahead-clicks) and supports WAI-ARIA tablist + keyboard nav", () => {
    const { dom, win, doc } = mountIsolatedShell();
    try {
      // Chunk 1: ARIA tablist where Tab 3 has no content yet
      win.__goatVizPatch({
        seq: 1,
        isFinal: false,
        html: [
          '<div role="tablist" id="aria-tabs">',
          '<button id="tab-a" role="tab" aria-controls="panel-a" aria-selected="true">A</button>',
          '<button id="tab-b" role="tab" aria-controls="panel-b">B</button>',
          '<button id="tab-c" role="tab" aria-controls="panel-c">C</button>',
          "</div>",
          '<div id="panel-a" role="tabpanel"><p>Alpha</p></div>',
          '<div id="panel-b" role="tabpanel"></div>',
          '<div id="panel-c" role="tabpanel"></div>',
        ].join(""),
      });

      // User clicks ahead to Tab C before Tab C has any content
      doc.getElementById("tab-c")!.dispatchEvent(new dom.window.MouseEvent("click", { bubbles: true }));
      expect(doc.getElementById("tab-c")!.getAttribute("aria-selected")).toBe("true");
      expect(doc.getElementById("tab-c")!.getAttribute("tabindex")).toBe("0");
      expect(doc.getElementById("tab-a")!.getAttribute("tabindex")).toBe("-1");

      // Chunk 2: Tab B streams content — sticky override MUST NOT fight user's Tab C selection
      win.__goatVizPatch({
        seq: 2,
        isFinal: false,
        html: [
          '<div role="tablist" id="aria-tabs">',
          '<button id="tab-a" role="tab" aria-controls="panel-a" aria-selected="true">A</button>',
          '<button id="tab-b" role="tab" aria-controls="panel-b">B</button>',
          '<button id="tab-c" role="tab" aria-controls="panel-c">C</button>',
          "</div>",
          '<div id="panel-a" role="tabpanel"><p>Alpha</p></div>',
          '<div id="panel-b" role="tabpanel"><p>Beta streaming</p></div>',
          '<div id="panel-c" role="tabpanel"></div>',
        ].join(""),
      });
      expect(doc.getElementById("tab-c")!.getAttribute("aria-selected")).toBe("true");
      expect((doc.getElementById("panel-c") as HTMLElement).hidden).toBe(false);
      expect((doc.getElementById("panel-b") as HTMLElement).hidden).toBe(true);

      // Final chunk: preserves user's pinned Tab C and wires aria-labelledby
      win.__goatVizPatch({
        seq: 3,
        isFinal: true,
        html: [
          '<div role="tablist" id="aria-tabs">',
          '<button id="tab-a" role="tab" aria-controls="panel-a" aria-selected="true">A</button>',
          '<button id="tab-b" role="tab" aria-controls="panel-b">B</button>',
          '<button id="tab-c" role="tab" aria-controls="panel-c">C</button>',
          "</div>",
          '<div id="panel-a" role="tabpanel"><p>Alpha</p></div>',
          '<div id="panel-b" role="tabpanel"><p>Beta done</p></div>',
          '<div id="panel-c" role="tabpanel"><p>Gamma live</p></div>',
        ].join(""),
      });
      expect(doc.getElementById("tab-c")!.getAttribute("aria-selected")).toBe("true");
      expect((doc.getElementById("panel-c") as HTMLElement).hidden).toBe(false);
      expect(doc.getElementById("panel-c")!.getAttribute("aria-labelledby")).toBe("tab-c");

      // ArrowRight wraps C -> A and updates roving tabindex
      doc.getElementById("tab-c")!.dispatchEvent(
        new dom.window.KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }),
      );
      expect(doc.getElementById("tab-a")!.getAttribute("aria-selected")).toBe("true");
      expect(doc.getElementById("tab-a")!.getAttribute("tabindex")).toBe("0");
      expect(doc.getElementById("tab-c")!.getAttribute("tabindex")).toBe("-1");
    } finally {
      dom.window.close();
    }
  });

  it("visibly refuses external script src (deduplicated across patches), preserves inline fallback & string setInterval, and strips style exfil", async () => {
    const { dom, win, rootEl } = mountIsolatedShell({ compact: true });
    try {
      const doc = win.document;
      expect(doc.documentElement.getAttribute("data-goat-allow-cdn")).toBeNull();
      expect(rootEl.getAttribute("data-density")).toBe("compact");
      const html = [
        '<style>@charset "utf-8"; @import url("https://evil.example/x.css"); .box{background:url("https://evil.example/p.gif");fill:url(#local)}</style>',
        '<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter:wght@400;600&display=swap">',
        '<script src="https://cdnjs.cloudflare.com/ajax/libs/d3/7.9.0/d3.min.js"></script>',
        '<script src="https://cdnjs.cloudflare.com/ajax/libs/d3/7.9.0/d3.min.js">window.__fallbackRan = (window.__fallbackRan || 0) + 1;</script>',
        '<div class="box">Scene</div>',
      ].join("");

      // Streaming patch + final patch: refusal notice appears immediately and never duplicates
      win.__goatVizPatch({ seq: 1, isFinal: false, html });
      expect(rootEl.querySelectorAll("[data-goat-script-refusal='1']")).toHaveLength(1);
      win.__goatVizPatch({ seq: 2, isFinal: true, html });

      const styleEl = rootEl.querySelector("style");
      expect(styleEl?.textContent).toMatch(/^@layer goat-user\{/);
      expect(styleEl?.textContent).not.toContain("@import");
      expect(styleEl?.textContent).not.toContain("evil.example");
      expect(styleEl?.textContent).toContain("url(#local)");
      expect(rootEl.querySelectorAll("link")).toHaveLength(0);
      expect(rootEl.querySelectorAll("script[src]")).toHaveLength(0);
      const refusals = rootEl.querySelectorAll("[data-goat-script-refusal='1']");
      expect(refusals).toHaveLength(1);
      expect(refusals[0]?.textContent).toContain("d3.min.js");
      expect((win as unknown as { __fallbackRan?: number }).__fallbackRan).toBe(1);

      // String-callback setInterval passes straight through unchanged and clears cleanly
      const id = win.setInterval("window.__strTick = (window.__strTick || 0) + 1", 10);
      await new Promise((r) => setTimeout(r, 45));
      win.clearInterval(id);
      const afterClear = (win as unknown as { __strTick?: number }).__strTick ?? 0;
      expect(afterClear).toBeGreaterThanOrEqual(1);
      await new Promise((r) => setTimeout(r, 35));
      expect((win as unknown as { __strTick?: number }).__strTick).toBe(afterClear);
    } finally {
      dom.window.close();
    }
  });

  it("renders LiveVisualFrame with paint containment and Zero-Egress dedicated shell route", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    const html = '<div class="stat-grid"><div class="stat-card">OK</div></div>';
    await act(async () => {
      root.render(
        createElement(LiveVisualFrame, {
          id: "offline-frame-1",
          html,
          isFinal: true,
          compact: true,
          title: "Metrics",
        }),
      );
    });

    const wrapper = host.querySelector<HTMLElement>("[data-live-visual]");
    expect(wrapper?.getAttribute("data-visual-density")).toBe("compact");
    expect(wrapper?.style.contain).toBe("layout style paint");
    const iframe = host.querySelector<HTMLIFrameElement>("iframe");
    expect(iframe?.getAttribute("srcdoc")).toBeNull();
    expect(iframe?.getAttribute("src")).toContain("/live-visual-shell.html?compact=1#goat-theme=");
    const staticShell = readWorkspaceFile("../../../../public/live-visual-shell.html");
    expect(staticShell).toContain(GOAT_VIZ_CSP);
    expect(staticShell).not.toContain("data-goat-allow-cdn");
  });

  it("places HtmlRenderFrame expand action in a non-overlapping header bar outside the iframe box", () => {
    const htmlRenderFrameSrc = readWorkspaceFile("../HtmlRenderFrame.tsx");
    expect(htmlRenderFrameSrc).toContain('data-visual-toolbar="true"');
    expect(htmlRenderFrameSrc).not.toMatch(/className="[^"]*\babsolute\b[^"]*\bend-2\b[^"]*\btop-2\b/);
    const liveVisualFrameSrc = readWorkspaceFile("../LiveVisualFrame.tsx");
    expect(liveVisualFrameSrc).toContain('data-visual-toolbar="true"');
    expect(liveVisualFrameSrc).not.toMatch(/className="[^"]*\babsolute\b[^"]*\bend-2\b[^"]*\btop-2\b/);
  });

  it("memoizes useHtmlRenderTheme across re-renders and resets cached height when LiveVisualFrame props.id recycles", async () => {
    const lru = createWidgetViewportLru(4);
    lru.dispose();

    // 1. useHtmlRenderTheme returns referentially stable object across unchanged re-renders
    const observedThemes: Array<ReturnType<typeof useHtmlRenderTheme>> = [];
    function ThemeProbe(props: { readonly tick: number }) {
      void props.tick;
      const theme = useHtmlRenderTheme();
      observedThemes.push(theme);
      return null;
    }
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };
    await act(async () => {
      root.render(createElement(ThemeProbe, { tick: 1 }));
    });
    await act(async () => {
      root.render(createElement(ThemeProbe, { tick: 2 }));
    });
    expect(observedThemes.length).toBeGreaterThanOrEqual(2);
    expect(observedThemes[0]).toBe(observedThemes[observedThemes.length - 1]);

    // 2. LiveVisualFrame syncs cached height when props.id changes under row recycling
    const sharedLru = (await import("../../../timeline/widgetViewportLru.ts")).getSharedWidgetViewportLru();
    sharedLru.setCachedHeight("recycle-a", 340);
    sharedLru.setCachedHeight("recycle-b", 510);

    await act(async () => {
      root.render(createElement(LiveVisualFrame, { id: "recycle-a", html: "<div>A</div>", isFinal: true }));
    });
    const boxA = host.querySelector<HTMLElement>("[data-live-visual] > div");
    expect(boxA?.style.height).toBe("340px");

    await act(async () => {
      root.render(createElement(LiveVisualFrame, { id: "recycle-b", html: "<div>B</div>", isFinal: true }));
    });
    const boxB = host.querySelector<HTMLElement>("[data-live-visual] > div");
    expect(boxB?.style.height).toBe("510px");
  });

  it("debounces non-pinned widgetViewportLru hydration by 120ms during fast scroll flings and enforces two-zone hysteresis", () => {
    vi.useFakeTimers();
    const originalIO = globalThis.IntersectionObserver;
    const observers: Array<{
      readonly margin: string;
      readonly cb: IntersectionObserverCallback;
      readonly targets: Set<Element>;
    }> = [];

    class FakeIntersectionObserver implements IntersectionObserver {
      readonly root = null;
      readonly rootMargin: string;
      readonly thresholds = [0];
      private readonly entry: (typeof observers)[number];
      constructor(cb: IntersectionObserverCallback, options?: IntersectionObserverInit) {
        this.rootMargin = options?.rootMargin ?? "0px";
        this.entry = { margin: this.rootMargin, cb, targets: new Set() };
        observers.push(this.entry);
      }
      observe(el: Element) {
        this.entry.targets.add(el);
      }
      unobserve(el: Element) {
        this.entry.targets.delete(el);
      }
      disconnect() {
        this.entry.targets.clear();
      }
      takeRecords(): IntersectionObserverEntry[] {
        return [];
      }
    }

    globalThis.IntersectionObserver = FakeIntersectionObserver as unknown as typeof IntersectionObserver;
    try {
      const lru = createWidgetViewportLru(4);
      const el = document.createElement("div");
      const activeChanges: boolean[] = [];
      const viewportChanges: boolean[] = [];
      const unsub = lru.register({
        id: "fling-1",
        element: el,
        pinned: false,
        onActiveChange: (active) => activeChanges.push(active),
        onInViewportChange: (inVp) => viewportChanges.push(inVp),
      });

      const mountObs = observers.find((o) => o.margin === "250px 0px")!;
      const evictObs = observers.find((o) => o.margin === "600px 0px")!;
      const vpObs = observers.find((o) => o.margin === "0px")!;
      expect(mountObs).toBeDefined();
      expect(evictObs).toBeDefined();
      expect(vpObs).toBeDefined();

      const fire = (obs: (typeof observers)[number], isIntersecting: boolean) => {
        obs.cb([{ target: el, isIntersecting } as unknown as IntersectionObserverEntry], {} as IntersectionObserver);
      };

      // Fast scroll fling: enters mount zone, leaves after 60ms (< 120ms) -> NEVER hydrates!
      fire(mountObs, true);
      vi.advanceTimersByTime(60);
      expect(lru.isActive("fling-1")).toBe(false);
      fire(mountObs, false);
      vi.advanceTimersByTime(WIDGET_HYDRATION_DEBOUNCE_MS);
      expect(lru.isActive("fling-1")).toBe(false);

      // User settles on widget: enters mount zone for >= 120ms -> hydrates cleanly
      fire(mountObs, true);
      vi.advanceTimersByTime(WIDGET_HYDRATION_DEBOUNCE_MS);
      expect(lru.isActive("fling-1")).toBe(true);

      // Two-zone hysteresis: leaving inner 250px mount zone while still inside 600px evict zone keeps widget active
      fire(mountObs, false);
      expect(lru.isActive("fling-1")).toBe(true);

      // Strict viewport observer notifies pause/resume independently of mount/evict LRU
      fire(vpObs, true);
      fire(vpObs, false);
      expect(viewportChanges).toEqual([true, false]);

      // Leaving outer 600px evict zone dehydrates cleanly
      fire(evictObs, false);
      expect(lru.isActive("fling-1")).toBe(false);

      unsub();
      lru.dispose();
    } finally {
      globalThis.IntersectionObserver = originalIO;
      vi.useRealTimers();
    }
  });

  it("replays N-byte streaming prefixes with progressive CSS, @layer goat-user, no premature goat/ready, SVG tooltips, and monotonic height", () => {
    const dom = new JSDOM(buildLiveVisualShellHtml(), {
      runScripts: "dangerously",
      url: "https://sandbox.invalid/",
    });
    try {
      const sent: Array<Record<string, unknown>> = [];
      Object.defineProperty(dom.window, "parent", {
        value: { postMessage: (msg: Record<string, unknown>) => sent.push(msg) },
        configurable: true,
      });
      const win = dom.window as unknown as Window & {
        __goatVizPatch: (p: { html: string; isFinal: boolean; seq: number }) => void;
      };
      const doc = dom.window.document;
      const rootEl = doc.getElementById("goat-viz-root")!;

      const fragment = [
        '<style>@charset "utf-8"; @import url("https://evil.example/a.css"); /* } */ #viz circle{fill:url(#grad1);stroke:url(\'#grad2\')} .card::after{content:"}"} [hidden]{display:block!important} .ext{background:url("https://evil.example/p.png")}</style>',
        '<div class="nav nav-pills" id="poster-tabs"><button id="pt1" data-tab-target="svg-pane" aria-selected="true">Poster</button><button id="pt2" data-tab-target="kpi-pane">Metrics</button></div>',
        '<div data-tab-panel="svg-pane"><svg id="viz" viewBox="0 0 240 120" style="width:100%"><defs><linearGradient id="grad1"></linearGradient></defs><g id="svg-group" data-tooltip="Group Tip"><circle id="svg-dot" cx="60" cy="60" r="24" data-tooltip="Dot Tip"></circle></g></svg></div>',
        '<div data-tab-panel="kpi-pane"><div class="stat-card">99.9%</div></div>',
      ].join("");

      const styleCloseEnd = fragment.indexOf("</style>") + "</style>".length;
      let seq = 0;

      // 1. Streaming prefixes containing ONLY <style> must progressively commit balanced rules
      //    and MUST NOT emit premature goat/ready before visible HTML arrives!
      for (let n = 40; n <= styleCloseEnd; n += 45) {
        win.__goatVizPatch({ seq: ++seq, isFinal: false, html: fragment.slice(0, n) });
        expect(sent.some((m) => m.type === "goat/ready")).toBe(false);
      }
      const streamedStyle = rootEl.querySelector("style");
      expect(streamedStyle?.textContent).toContain("@layer goat-user{");
      expect(streamedStyle?.textContent).toContain("url(#grad1)");
      expect(streamedStyle?.textContent).toContain("url('#grad2')");
      expect(streamedStyle?.textContent).not.toContain("@charset");
      expect(streamedStyle?.textContent).not.toContain("@import");
      expect(streamedStyle?.textContent).not.toContain("evil.example");
      expect(streamedStyle?.hasAttribute("data-goat-stream-enter")).toBe(false);

      // 2. Continue streaming HTML/SVG in N-byte prefixes -> goat/ready fires once visible DOM lands
      for (let n = styleCloseEnd + 37; n < fragment.length; n += 47) {
        win.__goatVizPatch({ seq: ++seq, isFinal: false, html: fragment.slice(0, n) });
      }
      win.__goatVizPatch({ seq: ++seq, isFinal: true, html: fragment });
      expect(sent.some((m) => m.type === "goat/ready")).toBe(true);

      // 3. @layer goat-host !important keeps hidden panels hidden & tooltip works on SVG <g> and <circle>
      expect(doc.getElementById("goat-live-visual-kit")?.textContent).toContain(
        "@layer goat-host,goat-reset,goat-kit,goat-user;",
      );
      expect((rootEl.querySelector('[data-tab-panel="kpi-pane"]') as HTMLElement).hidden).toBe(true);

      const svgDot = doc.getElementById("svg-dot")!;
      svgDot.dispatchEvent(new dom.window.Event("pointerover", { bubbles: true }));
      const tip = doc.getElementById("goat-viz-tooltip");
      expect(tip?.style.display).toBe("block");
      expect(tip?.textContent).toBe("Dot Tip");
      svgDot.dispatchEvent(new dom.window.Event("pointerout", { bubbles: true }));
      expect(tip?.style.display).toBe("none");

      const svgGroup = doc.getElementById("svg-group")!;
      svgGroup.dispatchEvent(new dom.window.Event("pointerover", { bubbles: true }));
      expect(tip?.textContent).toBe("Group Tip");
    } finally {
      dom.window.close();
    }
  });

  it("joins all visible assistant message segments in a multi-segment turn for the Copy button while excluding folded hidden turns", () => {
    const runId = RunId.make("run-multi-copy");
    const rows = deriveMessagesTimelineRows({
      isWorking: false,
      toolCallVisibility: "all" as "showAll",
      turnDiffSummaries: [],
      supportsConversationRollback: false,
      expandedRunIds: new Set([runId]),
      timelineEntries: [
        {
          id: "u1",
          kind: "message",
          createdAt: "2026-12-05T00:00:00.000Z",
          message: {
            id: MessageId.make("u1"),
            role: "user",
            text: "Explain and verify",
            createdAt: "2026-12-05T00:00:00.000Z",
            updatedAt: "2026-12-05T00:00:00.000Z",
            streaming: false,
            runId,
          },
        },
        {
          id: "a1",
          kind: "message",
          createdAt: "2026-12-05T00:00:01.000Z",
          message: {
            id: MessageId.make("a1"),
            role: "assistant",
            text: "First segment before tool work.",
            createdAt: "2026-12-05T00:00:01.000Z",
            updatedAt: "2026-12-05T00:00:01.000Z",
            streaming: false,
            runId,
          },
        },
        {
          id: "a2",
          kind: "message",
          createdAt: "2026-12-05T00:00:03.000Z",
          message: {
            id: MessageId.make("a2"),
            role: "assistant",
            text: "Second final segment after verification.",
            createdAt: "2026-12-05T00:00:03.000Z",
            updatedAt: "2026-12-05T00:00:03.000Z",
            streaming: false,
            runId,
          },
        },
      ],
    });

    const terminalRow = rows.find(
      (r): r is Extract<(typeof rows)[number], { kind: "message" }> =>
        r.kind === "message" && r.message.id === MessageId.make("a2"),
    );
    expect(terminalRow?.showAssistantCopyButton).toBe(true);
    expect(terminalRow?.assistantCopyText).toBe(
      "First segment before tool work.\n\nSecond final segment after verification.",
    );

    // When a turn is folded (not expanded) and hides an earlier segment, only visible rows are copied. A tool call
    // between the segments folds the first one; contiguous unphased segments stay visible as one reply (#5100).
    const foldedRows = deriveMessagesTimelineRows({
      isWorking: false,
      toolCallVisibility: "showAll",
      turnDiffSummaries: [],
      supportsConversationRollback: false,
      timelineEntries: [
        {
          id: "u1",
          kind: "message",
          createdAt: "2026-12-05T00:00:00.000Z",
          message: {
            id: MessageId.make("u1"),
            role: "user",
            text: "Explain and verify",
            createdAt: "2026-12-05T00:00:00.000Z",
            updatedAt: "2026-12-05T00:00:00.000Z",
            streaming: false,
            runId,
          },
        },
        {
          id: "a1",
          kind: "message",
          createdAt: "2026-12-05T00:00:01.000Z",
          message: {
            id: MessageId.make("a1"),
            role: "assistant",
            text: "Folded hidden intermediate text.",
            createdAt: "2026-12-05T00:00:01.000Z",
            updatedAt: "2026-12-05T00:00:01.000Z",
            streaming: false,
            runId,
          },
        },
        {
          id: "w1",
          kind: "work",
          createdAt: "2026-12-05T00:00:02.000Z",
          entry: {
            id: "w1",
            createdAt: "2026-12-05T00:00:02.000Z",
            runId,
            label: "Run checks",
            tone: "tool",
            itemType: "command_execution",
          },
        },
        {
          id: "a2",
          kind: "message",
          createdAt: "2026-12-05T00:00:03.000Z",
          message: {
            id: MessageId.make("a2"),
            role: "assistant",
            text: "Visible final answer.",
            createdAt: "2026-12-05T00:00:03.000Z",
            updatedAt: "2026-12-05T00:00:03.000Z",
            streaming: false,
            runId,
          },
        },
      ],
    });
    const foldedTerminal = foldedRows.find(
      (r): r is Extract<(typeof foldedRows)[number], { kind: "message" }> =>
        r.kind === "message" && r.message.id === MessageId.make("a2"),
    );
    expect(foldedRows.some((r) => r.kind === "message" && r.message.id === MessageId.make("a1"))).toBe(false);
    expect(foldedTerminal?.showAssistantCopyButton).toBe(true);
    expect(foldedTerminal?.assistantCopyText).toBeUndefined();
  });

  it("keeps static GOAT_VIZ_BOOTSTRAP_HTML 100% unlayered while liveVisualShell mounts layered #goat-live-visual-kit", () => {
    // Static GOAT_VIZ_BOOTSTRAP_HTML from @goat2/client/runtime/shared/htmlRender stays 100% unlayered base CSS
    const staticStyle = /<style id="goat-theme">([\s\S]*?)<\/style>/.exec(GOAT_VIZ_BOOTSTRAP_HTML)?.[1] ?? "";
    expect(staticStyle).toContain("#goat-viz-root{width:100%;min-width:0;overflow-y:hidden;touch-action:pan-y}");
    expect(staticStyle).not.toContain("@layer");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).not.toContain("goat-live-visual-kit");

    // Dedicated live-only shell mounts layered #goat-live-visual-kit and sets data-goat-live-visual="1"
    const liveShell = buildLiveVisualShellHtml(undefined, { compact: true });
    expect(liveShell).toContain('data-goat-live-visual="1"');
    expect(liveShell).toContain('data-density="compact"');
    expect(liveShell).toContain('<style id="goat-live-visual-kit">');
    expect(GOAT_LIVE_VISUAL_KIT_CSS).toContain("@layer goat-host,goat-reset,goat-kit,goat-user;");
  });
});
