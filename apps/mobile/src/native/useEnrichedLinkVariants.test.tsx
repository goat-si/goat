// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import type { LinkPillStyle } from "react-native-enriched-markdown";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({ windowWidth: 402 }));

vi.mock("react-native", () => ({
  Platform: { OS: "ios", select: (options: { ios?: unknown; default?: unknown }) => options.ios ?? options.default },
  Image: { resolveAssetSource: (source: { uri?: string }) => ({ uri: source?.uri ?? "asset" }) },
  useWindowDimensions: () => ({ width: mocks.windowWidth, height: 874, scale: 3, fontScale: 1 }),
}));
vi.mock("../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({
    "--color-screen": "#ffffff",
    "--color-user-bubble": "#f0f0f0",
    "--color-user-bubble-foreground": "#111111",
    "--color-thread-canvas": "#ffffff",
    "--color-md-body": "#111111",
    "--color-composer-surface": "#ffffff",
    "--color-foreground": "#111111",
  }),
}));
vi.mock("../lib/markdownLinkIcons", () => ({ markdownLinkIcon: () => null }));
vi.mock("../lib/contextChipIcons.generated", () => ({
  CONTEXT_CHIP_ICON_SOURCES: new Proxy({}, { get: (_target, name) => ({ uri: `chip:${String(name)}` }) }),
}));
vi.mock("../lib/markdownFileIcons.generated", () => ({
  MARKDOWN_FILE_ICON_SOURCES: new Proxy({}, { get: (_target, name) => ({ uri: `file:${String(name)}` }) }),
}));

import { MarkdownImageAvailableWidthContext } from "../components/markdown/markdownMediaContext";
import { enrichedLinkVariantPattern } from "../lib/enrichedLinkPresentation";
import type { SelectableMarkdownTextProps } from "./SelectableMarkdownText.types";
import { enrichedThreadLinkCustomization, useEnrichedLinkVariants } from "./useEnrichedLinkVariants";

// IMG_3446: "◦ 모바일 첫 화면 봇 로딩 끊김·실패 깜빡임 ([Fix mobile first-screen bot load timeout, premature…](goat-thread://v1/…)): …"
const THREAD = "goat-thread://v1/thr_mobile_first_screen";
const FILE = "apps/mobile/src/native/useEnrichedLinkVariants.ts:150";
const FONT_SIZE = 16;
// The feed's text column: its side padding, and the indent of a bullet nested one level (IMG_3446's "◦").
const FEED_SIDE_PADDING = 16;
const NESTED_BULLET_INDENT = 2 * 24;
// "(" before a pill and "):" after it: line breaking keeps both on the pill's line (UAX #14 LB13, LB14),
// so a pill that fills the line pushes them onto lines of their own.
const GLUED_PUNCTUATION = 3 * FONT_SIZE;

const props = {
  linkCustomization: enrichedThreadLinkCustomization,
  textStyle: {
    color: "#111111",
    strongColor: "#111111",
    mutedColor: "#6b6b6b",
    linkColor: "#0a66c2",
    inlineCodeColor: "#111111",
    codeColor: "#111111",
    codeBackgroundColor: "#f2f2f2",
    codeBlockBackgroundColor: "#f2f2f2",
    fileTextColor: "#0a66c2",
    quoteMarkerColor: "#d0d0d0",
    dividerColor: "#e0e0e0",
    fontSize: FONT_SIZE,
    lineHeight: 22,
    fontFamily: "body",
    headingFontFamily: "heading",
    boldFontFamily: "bold",
  },
} as unknown as SelectableMarkdownTextProps;

let root: ReturnType<typeof createRoot> | null = null;

function linkPresentation(windowWidth: number, columnWidth = 0, url = THREAD) {
  mocks.windowWidth = windowWidth;
  let result: ReturnType<typeof useEnrichedLinkVariants> | null = null;
  function Probe() {
    result = useEnrichedLinkVariants([url], props, new Set());
    return null;
  }
  root = createRoot(document.createElement("div"));
  act(() =>
    root!.render(
      <MarkdownImageAvailableWidthContext value={columnWidth}>
        <Probe />
      </MarkdownImageAvailableWidthContext>,
    ),
  );
  act(() => root?.unmount());
  root = null;
  const variant = result!.linkVariants?.[enrichedLinkVariantPattern(url)];
  return { pill: variant?.pill as LinkPillStyle | undefined, content: result!.linkPillContent[url] };
}

beforeEach(() => vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true));
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.unstubAllGlobals();
});

describe("useEnrichedLinkVariants thread pills", () => {
  it("leaves room on the pill's line for the parentheses around a long thread title", () => {
    for (const windowWidth of [320, 375, 402, 440, 744, 1024, 1366]) {
      const { pill } = linkPresentation(windowWidth);
      const textColumn = windowWidth - 2 * FEED_SIDE_PADDING - NESTED_BULLET_INDENT;
      expect(pill?.maxWidth, `window ${windowWidth}`).toBeGreaterThan(0);
      expect(pill!.maxWidth! + GLUED_PUNCTUATION, `window ${windowWidth}`).toBeLessThanOrEqual(textColumn);
      // Web caps a thread chip at 24rem (ContextChip.tsx, the neutral pill).
      expect(pill!.maxWidth, `window ${windowWidth}`).toBeLessThanOrEqual(384);
    }
  });

  it("sizes the pill by the feed's text column when it is narrower than the window", () => {
    // An iPad main pane beside the file inspector (INSPECTOR_MIN_MAIN_WIDTH), or a user bubble.
    for (const columnWidth of [240, 280, 320]) {
      const { pill } = linkPresentation(1024, columnWidth);
      const textColumn = columnWidth - NESTED_BULLET_INDENT;
      expect(pill?.maxWidth, `column ${columnWidth}`).toBeGreaterThan(0);
      expect(pill!.maxWidth! + GLUED_PUNCTUATION, `column ${columnWidth}`).toBeLessThanOrEqual(textColumn);
    }
  });

  it("keeps the thread chip's icon and neutral pill frame", () => {
    const { pill, content } = linkPresentation(402);
    expect(content?.iconUri).toBe("chip:messages-square");
    expect(pill?.borderWidth).toBe(1);
    expect(content?.label).toBeUndefined();
  });

  it("leaves other chips at the text width, as web caps only the thread chip", () => {
    const { pill } = linkPresentation(402, 0, FILE);
    expect(pill).toBeDefined();
    expect(pill?.maxWidth).toBeUndefined();
  });
});
