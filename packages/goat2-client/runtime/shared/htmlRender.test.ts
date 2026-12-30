import { describe, expect, it } from "vitest";

import {
  goatVizBootstrapHtml,
  buildLiveVisualShellHtml,
  htmlRenderFrameHeight,
  stepLiveVisualHeight,
} from "./htmlRender.ts";
import {
  GOAT_VIZ_CSP,
  LIVE_VISUAL_HEIGHT_STEP_PX,
  WIDGET_STREAM_MAX_BYTES,
  extractCompleteCssPrefix,
  goatVizPatchMessage,
  goatVizThemeMessage,
  htmlRenderFileName,
  htmlRenderReferencesEqual,
  htmlRenderTheme,
  parseLiveHtmlFenceMeta,
  readGoatVizError,
  readGoatVizFollowUp,
  readGoatVizOpenLink,
  readGoatVizReady,
  readGoatVizResize,
  readHtmlRenderImageRequest,
  readHtmlRenderKeyDown,
  readHtmlRenderLinkRequest,
  readHtmlRenderReference,
  trimIncompleteHtmlTail,
  truncateWidgetHtmlToBudget,
} from "@goat2/client/html-render";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "@goat2/client/theme-palettes";
import { htmlRenderFromToolItem } from "@goat2/client/runtime/shared/toolOutput";

const DEFAULT_PALETTES = { dark: GOAT_DARK_THEME_COLORS, light: GOAT_LIGHT_THEME_COLORS };
const GOAT_VIZ_BOOTSTRAP_HTML = goatVizBootstrapHtml(DEFAULT_PALETTES);

const reference = { attachmentId: "thread-abc-123.html", title: "Chart", height: 420 };

describe("htmlRenderFileName", () => {
  it("never ends on half of an emoji at the length limit", () => {
    const fits = "a".repeat(118);
    const crosses = "a".repeat(119);
    expect(htmlRenderFileName(`${fits}🚀 report`)).toBe(`${fits}🚀.html`);
    expect(htmlRenderFileName(`${crosses}🚀 report`)).toBe(`${crosses}.html`);
  });
});

describe("readHtmlRenderReference & htmlRenderFrameHeight", () => {
  it("accepts optional height and mode (inline | wide) without legacy heights matrix", () => {
    expect(
      readHtmlRenderReference({
        attachmentId: "att-1",
        title: "Latency Flamechart",
        mode: "wide",
      }),
    ).toEqual({
      attachmentId: "att-1",
      title: "Latency Flamechart",
      mode: "wide",
    });

    const ref = readHtmlRenderReference({ attachmentId: "att-2", title: "KPI", height: 320 });
    expect(ref).toEqual({ attachmentId: "att-2", title: "KPI", height: 320 });
    expect(htmlRenderFrameHeight(ref!, 728)).toBe(320);
    expect(htmlRenderFrameHeight(ref!, 728, 415.2)).toBe(416);
    expect(
      htmlRenderReferencesEqual(
        { attachmentId: "a", title: "T", height: 200, mode: "inline" },
        { attachmentId: "a", title: "T", height: 200 },
      ),
    ).toBe(true);
  });
});

describe("buildLiveVisualShellHtml & GOAT_VIZ_CSP", () => {
  it("embeds strict zero-egress CSP, goat-viz-root, and zero t3-* legacy strings", () => {
    const theme = htmlRenderTheme(GOAT_DARK_THEME_COLORS, "dark", undefined, {
      highContrast: true,
      reducedMotion: true,
      fontScale: 1.15,
    });
    const shell = buildLiveVisualShellHtml(theme, DEFAULT_PALETTES);
    expect(shell).toContain("<!doctype html>");
    expect(shell).toContain(`content="${GOAT_VIZ_CSP}"`);
    expect(shell).toContain('data-high-contrast="true"');
    expect(shell).toContain('data-reduced-motion="true"');
    expect(shell).toContain('<div id="goat-viz-root"></div>');
    expect(shell).not.toMatch(/\bt3-/);
    expect(shell).not.toMatch(/\bt3\//);
    expect(GOAT_VIZ_BOOTSTRAP_HTML).not.toMatch(/\bt3-/);
  });
});

describe("streaming helpers", () => {
  it("steps height monotonically during streaming and snaps on isFinal", () => {
    const h1 = stepLiveVisualHeight(0, 95, false);
    expect(h1).toBe(LIVE_VISUAL_HEIGHT_STEP_PX * 2);
    expect(stepLiveVisualHeight(h1, 60, false)).toBe(h1);
    expect(stepLiveVisualHeight(h1, 130, true)).toBe(130);
  });

  it("trims incomplete tags and progressively commits balanced rules from unclosed style tags while streaming", () => {
    expect(trimIncompleteHtmlTail("<div>ok</div><p cl", false)).toBe("<div>ok</div>");
    expect(trimIncompleteHtmlTail("<div>ok</div><style>body{color:red", false)).toBe("<div>ok</div>");
    expect(trimIncompleteHtmlTail("<style>.a{color:var(--accent)} .b{background:", false)).toBe("<style>.a{color:var(--accent)}</style>");
    expect(trimIncompleteHtmlTail("<div>ok</div><style", false)).toBe("<div>ok</div>");
    expect(trimIncompleteHtmlTail("<div>ok</div><!-- pending comment", false)).toBe("<div>ok</div>");
    expect(trimIncompleteHtmlTail("<div>ok</div><script>const x = 1", false)).toBe("<div>ok</div>");
    expect(trimIncompleteHtmlTail("<div>ok</div><style>body{color:red}</style>", true)).toBe("<div>ok</div><style>body{color:red}</style>");
    expect(extractCompleteCssPrefix('/* } */ .a::after{content:"}"} @media (max-width:480px){.b{gap:4px}} .unfinished{color:')).toBe('/* } */ .a::after{content:"}"} @media (max-width:480px){.b{gap:4px}}');
    expect(extractCompleteCssPrefix(".only-open{padding:8px")).toBe("");
  });

  it("truncates oversized fragments cleanly on UTF-8 byte boundary without splitting surrogates", () => {
    const huge = "🚀".repeat(WIDGET_STREAM_MAX_BYTES / 4 + 10);
    const result = truncateWidgetHtmlToBudget(huge, WIDGET_STREAM_MAX_BYTES);
    expect(result.truncated).toBe(true);
    expect(new TextEncoder().encode(result.html).byteLength).toBeLessThanOrEqual(WIDGET_STREAM_MAX_BYTES);
    expect(result.html.isWellFormed()).toBe(true);
  });

  it("parses live-html fence meta", () => {
    expect(parseLiveHtmlFenceMeta("wide title=\"Chart\"")).toEqual({ mode: "wide", title: "Chart" });
    expect(parseLiveHtmlFenceMeta("inline")).toEqual({ mode: "inline", title: null });
  });
});

describe("canonical goat/* protocol parsers", () => {
  it("builds and reads patch, theme, ready, resize/size, error, open-link and follow-up", () => {
    expect(goatVizPatchMessage("<p>hi</p>", false, 3)).toEqual({
      type: "goat/patch",
      html: "<p>hi</p>",
      isFinal: false,
      seq: 3,
    });
    const theme = htmlRenderTheme(GOAT_DARK_THEME_COLORS, "dark", undefined, {
      highContrast: true,
      reducedMotion: false,
      fontScale: 1.1,
    });
    expect(goatVizThemeMessage(theme)).toMatchObject({
      type: "goat/theme",
      mode: "dark",
      highContrast: true,
      reducedMotion: false,
      fontScale: 1.1,
    });

    expect(readGoatVizReady({ type: "goat/ready", height: 48 })).toEqual({
      type: "goat/ready",
      height: 48,
    });
    expect(readGoatVizResize({ type: "goat/size", height: 240, isFinal: false })).toEqual({
      type: "goat/size",
      height: 240,
      isFinal: false,
    });
    expect(readGoatVizResize({ type: "goat/resize", height: 240, isFinal: true })).toEqual({
      type: "goat/resize",
      height: 240,
      isFinal: true,
    });
    expect(
      readGoatVizError({ type: "goat/error", kind: "promise", message: "boom", line: 12 }),
    ).toEqual({
      type: "goat/error",
      kind: "promise",
      message: "boom",
      line: 12,
    });
    expect(
      readGoatVizOpenLink({ type: "goat/open-link", href: "https://example.com", metaKey: true }),
    ).toEqual({
      type: "goat/open-link",
      href: "https://example.com",
      metaKey: true,
      ctrlKey: false,
    });
    expect(
      readGoatVizOpenLink({ type: "goat/open-link", href: "javascript:alert(1)" }),
    ).toBeUndefined();
    expect(
      readGoatVizFollowUp({ type: "goat/follow-up", prompt: "Explain spike", title: "Spike" }),
    ).toEqual({
      type: "goat/follow-up",
      prompt: "Explain spike",
      title: "Spike",
    });
  });
});

describe("readHtmlRenderLinkRequest", () => {
  it("accepts only http(s) URLs in an MCP Apps ui/open-link request", () => {
    const link = (url: unknown, modifiers = {}) => ({
      jsonrpc: "2.0",
      id: 1,
      method: "ui/open-link",
      params: { url, ...modifiers },
    });
    expect(readHtmlRenderLinkRequest(link("https://example.com/a"))).toEqual({
      id: 1,
      url: "https://example.com/a",
      metaKey: false,
      ctrlKey: false,
    });
    expect(
      readHtmlRenderLinkRequest(link("https://example.com/a", { metaKey: true, ctrlKey: "yes" })),
    ).toEqual({ id: 1, url: "https://example.com/a", metaKey: true, ctrlKey: false });
    expect(readHtmlRenderLinkRequest(link("javascript:alert(1)"))).toBeUndefined();
    expect(readHtmlRenderLinkRequest(link("file:///etc/passwd"))).toBeUndefined();
    expect(readHtmlRenderLinkRequest(link("/settings"))).toBeUndefined();
    expect(readHtmlRenderLinkRequest(link(" #hash"))).toBeUndefined();
    expect(readHtmlRenderLinkRequest(link("\tjavascript:alert(1)"))).toBeUndefined();
    expect(readHtmlRenderLinkRequest(link("https:/path"))).toBeUndefined();
    expect(readHtmlRenderLinkRequest(link("https://user:pass@example.com"))).toBeUndefined();
    expect(readHtmlRenderLinkRequest(link("https://example.com/a\u0000b"))).toBeUndefined();
    expect(readHtmlRenderLinkRequest(link("https://example.com/a\u007fb"))).toBeUndefined();
    expect(readHtmlRenderLinkRequest(link(`https://example.com/${"x".repeat(32 * 1024)}`))).toBeUndefined();
    expect(readHtmlRenderLinkRequest(link("\u2003https://example.com"))).toBeUndefined();
    expect(
      readHtmlRenderLinkRequest(link("https://app.goat.test/settings"), {
        currentOrigin: "https://app.goat.test",
      }),
    ).toBeUndefined();
  });
});

describe("readHtmlRenderImageRequest", () => {
  it("accepts inline image URLs in goat/notifications/open-image only", () => {
    const image = (params: unknown) => ({
      jsonrpc: "2.0",
      method: "goat/notifications/open-image",
      params,
    });
    expect(
      readHtmlRenderImageRequest(image({ src: "data:image/png;base64,AA", name: " Chart " })),
    ).toEqual({ images: [{ src: "data:image/png;base64,AA", name: "Chart" }], index: 0 });
    expect(readHtmlRenderImageRequest(image({ src: "data:image/svg+xml;base64,AA" }))).toEqual({
      images: [{ src: "data:image/svg+xml;base64,AA", name: "Image" }],
      index: 0,
    });
    // Legacy t3/ namespace is rejected (Clean-Slate)
    expect(
      readHtmlRenderImageRequest({
        jsonrpc: "2.0",
        method: "t3/notifications/open-image",
        params: { src: "data:image/png;base64,AA" },
      }),
    ).toBeUndefined();
    const boundaryImage = readHtmlRenderImageRequest(
      image({ src: "data:image/png;base64,AA", name: "a".repeat(199) + "😀" }),
    );
    expect(boundaryImage?.images[0]?.name.isWellFormed()).toBe(true);
    expect(boundaryImage?.images[0]?.name).toBe("a".repeat(199));
    expect(readHtmlRenderImageRequest(image({ src: "javascript:alert(1)" }))).toBeUndefined();
    expect(readHtmlRenderImageRequest(image({ src: "data:text/html,<p>" }))).toBeUndefined();
    expect(readHtmlRenderImageRequest(image({ src: "blob:null/1" }))).toBeUndefined();
  });

  it("never lets a page make the app fetch a remote image", () => {
    const image = (params: unknown) => ({
      jsonrpc: "2.0",
      method: "goat/notifications/open-image",
      params,
    });
    for (const src of [
      "https://example.com/a.png",
      "http://example.com/a.png",
      "HTTPS://example.com/a.png",
      "//example.com/a.png",
      " https://example.com/a.png",
      "http://127.0.0.1:1/a.png",
    ]) {
      expect(readHtmlRenderImageRequest(image({ src }))).toBeUndefined();
      expect(readHtmlRenderImageRequest({ type: "goat/open-image", src })).toBeUndefined();
    }
    // A remote gallery entry is dropped even when the clicked image is inline.
    const inline = { src: "data:image/png;base64,AA", name: "Inline" };
    expect(
      readHtmlRenderImageRequest(
        image({ ...inline, images: [{ src: "https://example.com/a.png", name: "A" }, inline], index: 1 }),
      ),
    ).toEqual({ images: [inline], index: 0 });
  });

  it("keeps the page's other images, dropping unsafe ones, around the clicked image", () => {
    const b = { src: "data:image/png;base64,Qg==", name: "B" };
    const params = {
      ...b,
      images: [{ src: "data:image/png;base64,QQ==", name: "A" }, { src: "blob:null/1" }, b, null],
      index: 2,
    };
    const request = (overrides: object) =>
      readHtmlRenderImageRequest({
        jsonrpc: "2.0",
        method: "goat/notifications/open-image",
        params: { ...params, ...overrides },
      });
    expect(request({})).toEqual({
      images: [{ src: "data:image/png;base64,QQ==", name: "A" }, b],
      index: 1,
    });
    expect(request({ index: 0 })).toEqual({ images: [b], index: 0 });
    expect(request({ index: -1 })).toEqual({ images: [b], index: 0 });
  });

  it("accepts canonical goat/open-image and goat/keydown payloads from Rust html_bootstrap.html", () => {
    expect(
      readHtmlRenderImageRequest({
        type: "goat/open-image",
        src: "data:image/png;base64,AA",
        name: "Sparkline",
        images: [{ src: "data:image/png;base64,AA", name: "Sparkline" }],
        index: 0,
      }),
    ).toEqual({
      images: [{ src: "data:image/png;base64,AA", name: "Sparkline" }],
      index: 0,
    });
    expect(
      readHtmlRenderImageRequest({
        type: "goat/open-image",
        src: "javascript:alert(1)",
      }),
    ).toBeUndefined();
    expect(
      readHtmlRenderKeyDown({
        type: "goat/keydown",
        key: "k",
        code: "KeyK",
        metaKey: true,
        ctrlKey: false,
        shiftKey: false,
        altKey: false,
        repeat: false,
      }),
    ).toEqual({
      key: "k",
      code: "KeyK",
      metaKey: true,
      ctrlKey: false,
      shiftKey: false,
      altKey: false,
      repeat: false,
    });
    expect(
      readHtmlRenderKeyDown({
        jsonrpc: "2.0",
        method: "t3/notifications/key-down",
        params: { key: "k", code: "KeyK" },
      }),
    ).toBeUndefined();
  });
});

describe("htmlRenderFromToolItem", () => {
  const result = { htmlRender: reference, message: "Rendered above your reply." };

  it("reads the reference from each provider's result envelope", () => {
    for (const [toolName, output] of [
      ["mcp__goat__html_render", result],
      ["goat.html_render", result],
      ["goat-thread_1_html_render", result],
      ["html_render", result],
      ["execute", JSON.stringify(result)],
    ] as const) {
      expect(htmlRenderFromToolItem({ toolName, output })).toEqual(reference);
    }
  });

  it("reads a page rendered through goat_call, whose result is goat_call's envelope", () => {
    const output = { status: "ok", value: result };
    for (const path of ["html.render", "goat_html_render", "html_render"])
      expect(
        htmlRenderFromToolItem({
          toolName: "mcp__goat__goat_call",
          input: { path, args: { title: "Chart" } },
          output,
        }),
        path,
      ).toEqual(reference);
    expect(
      htmlRenderFromToolItem({
        toolName: "mcp__goat__goat_call",
        input: { path: "thread.send", args: {} },
        output,
      }),
    ).toBeUndefined();
  });

  it("does not accept a failed Grok result or a different tool as a page", () => {
    const output = { type: "MCP", output: { OkayOutput: JSON.stringify(result) } };
    expect(
      htmlRenderFromToolItem({
        toolName: "goat.html_render",
        output: { ...output, isError: true },
      }),
    ).toBeUndefined();
    expect(htmlRenderFromToolItem({ toolName: "other.tool", output })).toBeUndefined();
  });
});
