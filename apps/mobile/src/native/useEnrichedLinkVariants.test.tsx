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
vi.mock("../lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({}) }));
vi.mock("../lib/markdownLinkIcons", () => ({ markdownLinkIcon: () => null }));
vi.mock("../lib/contextChipIcons.generated", () => ({
  CONTEXT_CHIP_ICON_SOURCES: new Proxy({}, { get: (_target, name) => ({ uri: `chip:${String(name)}` }) }),
}));
vi.mock("../lib/markdownFileIcons.generated", () => ({
  MARKDOWN_FILE_ICON_SOURCES: new Proxy({}, { get: (_target, name) => ({ uri: `file:${String(name)}` }) }),
}));

import { enrichedLinkVariantPattern } from "../lib/enrichedLinkPresentation";
import type { SelectableMarkdownTextProps } from "./SelectableMarkdownText.types";
import { enrichedThreadLinkCustomization, useEnrichedLinkVariants } from "./useEnrichedLinkVariants";

const THREAD = "goat-thread://v1/thr_mobile_first_screen";
const FONT_SIZE = 16;
// The feed's text column: its side padding, and the indent of a bullet nested one level (IMG_3446's "◦").
const FEED_SIDE_PADDING = 16;
const NESTED_BULLET_INDENT = 2 * 24;
// "(" before a pill and "):" after it: line breaking keeps both on the pill's line (UAX #14 LB13, LB14),
// so a pill that fills the line pushes them onto lines of their own.
const GLUED_PUNCTUATION = 3 * FONT_SIZE;

const props = {
  markdown: `- 첫 화면\n  - 모바일 첫 화면 봇 로딩 끊김·실패 깜빡임 ([Fix mobile first-screen bot load timeout, premature failure flash and missing retry](${THREAD})): 호스트 타임아웃은 그대로`,
  linkCustomization: enrichedThreadLinkCustomization,
  textStyle: {
    color: "ink",
    strongColor: "ink",
    mutedColor: "muted",
    linkColor: "link",
    inlineCodeColor: "code",
    codeColor: "code",
    codeBackgroundColor: "well",
    codeBlockBackgroundColor: "well",
    fileTextColor: "file",
    quoteMarkerColor: "quote",
    dividerColor: "divider",
    fontSize: FONT_SIZE,
    lineHeight: 22,
    fontFamily: "body",
    headingFontFamily: "heading",
    boldFontFamily: "bold",
  },
} as unknown as SelectableMarkdownTextProps;

let root: ReturnType<typeof createRoot> | null = null;

function linkPresentation(windowWidth: number) {
  mocks.windowWidth = windowWidth;
  let result: ReturnType<typeof useEnrichedLinkVariants> | null = null;
  function Probe() {
    result = useEnrichedLinkVariants([THREAD], props, new Set());
    return null;
  }
  root = createRoot(document.createElement("div"));
  act(() => root!.render(<Probe />));
  act(() => root?.unmount());
  root = null;
  const variant = result!.linkVariants?.[enrichedLinkVariantPattern(THREAD)];
  return { pill: variant?.pill as LinkPillStyle | undefined, content: result!.linkPillContent[THREAD] };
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

  it("keeps the thread chip's icon and neutral pill frame", () => {
    const { pill, content } = linkPresentation(402);
    expect(content?.iconUri).toBe("chip:messages-square");
    expect(pill?.borderWidth).toBe(1);
    expect(content?.label).toBeUndefined();
  });
});

