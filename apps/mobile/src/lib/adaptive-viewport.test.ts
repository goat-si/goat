import { describe, expect, it } from "vite-plus/test";
import {
  CHAT_COLUMN_MAX_WIDTH,
  FOLD_TOUCH_CLEARANCE,
  deriveAdaptiveViewport,
  deriveChatColumn,
  deriveDetailFrame,
  deriveHingeSafeContentPlacement,
  deriveLivePillFrame,
  deriveLiveSheetPresentation,
  deriveSheetColumnFrame,
  deriveSheetContentWidth,
  foldPosture,
  legacyBookFold,
  normalizeFoldFeature,
  verticalHingeOf,
  windowSizeClass,
  type AdaptiveViewport,
  type Rect,
  type WindowFoldFeature,
} from "./adaptive-viewport";
import type { NativeLayoutMetrics } from "./reserved-regions";

const ZERO = { top: 0, bottom: 0, left: 0, right: 0 };

function iosMetrics(
  width: number,
  height: number,
  horizontalSizeClass: "compact" | "regular",
  safeArea = ZERO,
): NativeLayoutMetrics {
  return { width, height, horizontalSizeClass, verticalBarEdge: "none", safeArea, reservedRegions: [] };
}

function iPad(width: number, height: number, sizeClass: "compact" | "regular" = "regular") {
  return deriveAdaptiveViewport({
    width,
    height,
    platform: "ios",
    isPad: true,
    nativeWorkspace: true,
    nativeMetrics: iosMetrics(width, height, sizeClass),
  });
}

function android(width: number, height: number, fold: WindowFoldFeature | null = null, safeArea = ZERO) {
  return deriveAdaptiveViewport({ width, height, platform: "android", safeArea, fold });
}

function fold(
  bounds: Rect,
  axis: "vertical" | "horizontal",
  options: Partial<Pick<WindowFoldFeature, "state" | "isSeparating" | "occlusion">> = {},
): WindowFoldFeature {
  return { bounds, axis, state: "flat", isSeparating: false, occlusion: "none", ...options };
}

/** Rail, list, gap and detail widths left to right, the way the columns render. */
function columns(viewport: AdaptiveViewport) {
  const { layout } = viewport;
  if (!layout.usesSplitView) return [viewport.width];
  const list = layout.listPaneWidth ?? 0;
  const gap = layout.listPaneGap ?? 0;
  const detail = viewport.width - viewport.railWidth - list - gap;
  return [viewport.railWidth, list, gap, detail].filter((part) => part > 0);
}

function overlaps(a: { start: number; end: number }, hinge: Rect) {
  return a.start < hinge.x + hinge.width && a.end > hinge.x;
}

describe("deriveAdaptiveViewport: the ten window cases", () => {
  it("iPhone portrait and landscape stay one column; landscape is a short window", () => {
    const portrait = deriveAdaptiveViewport({
      width: 390,
      height: 844,
      platform: "ios",
      isPad: false,
      nativeMetrics: iosMetrics(390, 844, "compact", { top: 47, bottom: 34, left: 0, right: 0 }),
    });
    expect([portrait.sizeClass, portrait.orientation, portrait.isTablet, portrait.compactHeight]).toEqual([
      "compact",
      "portrait",
      false,
      false,
    ]);
    expect(columns(portrait)).toEqual([390]);

    const landscape = deriveAdaptiveViewport({
      width: 844,
      height: 390,
      platform: "ios",
      isPad: false,
      nativeMetrics: iosMetrics(844, 390, "compact", { top: 0, bottom: 21, left: 47, right: 47 }),
    });
    expect(landscape.orientation).toBe("landscape");
    expect(landscape.compactHeight).toBe(true);
    expect(landscape.usableWidth).toBe(750);
    expect(landscape.isSplitPane).toBe(false);
    expect(columns(landscape)).toEqual([844]);
  });

  it("iPad 11-inch keeps list and detail in portrait (820) and landscape (1180)", () => {
    const portrait = iPad(820, 1180);
    expect([portrait.sizeClass, portrait.orientation, portrait.isSplitPane]).toEqual(["medium", "portrait", true]);
    expect(columns(portrait)).toEqual([280, 540]);
    const landscape = iPad(1180, 820);
    expect([landscape.sizeClass, landscape.orientation]).toEqual(["expanded", "landscape"]);
    expect(columns(landscape)).toEqual([378, 802]);
    expect(deriveChatColumn(802)).toEqual({ width: CHAT_COLUMN_MAX_WIDTH, sideMargin: 21 });
  });

  it("iPad Pro 13-inch centers a 760 chat column in landscape and keeps the split in portrait", () => {
    const landscape = iPad(1366, 1024);
    expect(columns(landscape)).toEqual([380, 986]);
    expect(deriveChatColumn(986)).toEqual({ width: 760, sideMargin: 113 });
    const portrait = iPad(1024, 1366);
    expect(columns(portrait)).toEqual([328, 696]);
    expect(deriveChatColumn(696)).toEqual({ width: 696, sideMargin: 0 });
  });

  it("iPad Split View and Stage Manager follow the window, not the device", () => {
    const twoThirds = iPad(678, 1024);
    expect([twoThirds.sizeClass, twoThirds.isSplitPane]).toEqual(["medium", true]);
    expect(columns(twoThirds)).toEqual([280, 398]);
    const narrow = iPad(430, 900, "compact");
    expect([narrow.sizeClass, narrow.isTablet, narrow.isSplitPane]).toEqual(["compact", true, false]);
    expect(columns(narrow)).toEqual([430]);
    // UIKit compact trait wins even when the window is wide.
    expect(iPad(700, 1000, "compact").isSplitPane).toBe(false);
  });

  it("Z Fold unfolded portrait: flat keeps the slim rail split, a book fold moves the split onto the crease", () => {
    const flat = android(717, 841);
    expect([flat.sizeClass, flat.isTablet, flat.posture]).toEqual(["medium", true, "flat"]);
    expect(columns(flat)).toEqual([52, 212, 453]);
    const book = android(717, 841, fold({ x: 358, y: 0, width: 0, height: 841 }, "vertical", { state: "half-opened", isSeparating: true }));
    expect([book.posture, book.axis, book.separating]).toEqual(["book", "vertical", true]);
    expect(columns(book)).toEqual([52, 306, 359]);
    expect(book.segments.map((s) => [s.x, s.width])).toEqual([[0, 358], [358, 359]]);
  });

  it("Z Fold unfolded landscape and tabletop keep content above a horizontal fold", () => {
    const flat = android(841, 717);
    expect([flat.sizeClass, flat.orientation]).toEqual(["expanded", "landscape"]);
    expect(columns(flat)).toEqual([72, 286, 483]);
    const tabletop = android(841, 717, fold({ x: 0, y: 358, width: 841, height: 0 }, "horizontal", { state: "half-opened" }));
    expect([tabletop.posture, tabletop.axis]).toEqual(["tabletop", "horizontal"]);
    expect(columns(tabletop)).toEqual([72, 286, 483]);
    const detail = deriveDetailFrame({ viewport: tabletop, sidebarVisible: true });
    expect([detail.y, detail.height]).toEqual([0, 358]);
  });

  it("Surface Duo spanned (double portrait): FULL hinge at 540, detail starts at 574 even with the list hidden", () => {
    const duo = android(1114, 720, fold({ x: 540, y: 0, width: 34, height: 720 }, "vertical", { occlusion: "full", isSeparating: true }));
    expect([duo.posture, duo.occluding, duo.sizeClass]).toEqual(["dual-screen", true, "expanded"]);
    expect(columns(duo)).toEqual([72, 468, 34, 540]);
    expect(deriveDetailFrame({ viewport: duo, sidebarVisible: true }).x).toBe(574);
    const hidden = deriveDetailFrame({ viewport: duo, sidebarVisible: false });
    expect([hidden.x, hidden.width]).toEqual([574, 540]);
    expect(overlaps({ start: hidden.x, end: hidden.x + hidden.width }, duo.hingeBounds!)).toBe(false);
    // Older native builds report only x and width, still as a book fold at the same place.
    const legacy = android(1114, 720, legacyBookFold({ x: 540, width: 34 }, { width: 1114, height: 720 }));
    expect(columns(legacy)).toEqual([72, 468, 34, 540]);
  });

  it("Surface Duo spanned double landscape and tabletop: a FULL horizontal hinge splits top and bottom", () => {
    const duo = android(720, 1114, fold({ x: 0, y: 540, width: 720, height: 34 }, "horizontal", { occlusion: "full", isSeparating: true, state: "half-opened" }));
    expect([duo.posture, duo.axis, duo.occluding]).toEqual(["dual-screen", "horizontal", true]);
    expect(duo.segments.map((s) => [s.y, s.height])).toEqual([[0, 540], [574, 540]]);
    const detail = deriveDetailFrame({ viewport: duo, sidebarVisible: false });
    expect([detail.y, detail.height]).toEqual([0, 540]);
    // A short upper half is skipped for the larger lower one.
    const low = android(720, 1114, fold({ x: 0, y: 200, width: 720, height: 34 }, "horizontal", { occlusion: "full" }));
    expect(deriveDetailFrame({ viewport: low, sidebarVisible: false }).y).toBe(234);
  });

  it("Android tablet: rail, list and detail in landscape; slim rail in portrait", () => {
    const landscape = android(1280, 800);
    expect(columns(landscape)).toEqual([72, 380, 828]);
    expect(deriveChatColumn(828).sideMargin).toBe(34);
    const portrait = android(800, 1280);
    expect([portrait.sizeClass, portrait.isTablet]).toEqual(["medium", true]);
    expect(columns(portrait)).toEqual([52, 212, 536]);
  });
});

describe("window boundaries", () => {
  it("classifies width at 600 and 840 and treats non-finite input as an empty compact window", () => {
    expect([599.9, 600, 839.9, 840].map(windowSizeClass)).toEqual(["compact", "medium", "medium", "expanded"]);
    const empty = deriveAdaptiveViewport({ width: Number.NaN, height: -4, platform: "android" });
    expect([empty.width, empty.height, empty.sizeClass, empty.layout.usesSplitView]).toEqual([0, 0, "compact", false]);
  });

  it("splits Android only from 480dp of height and subtracts safe area before classifying", () => {
    expect(android(700, 479).layout.usesSplitView).toBe(false);
    expect(android(700, 480).layout.usesSplitView).toBe(true);
    const inset = android(860, 600, null, { top: 0, bottom: 0, left: 21, right: 0 });
    expect([inset.usableWidth, inset.sizeClass]).toEqual([839, "medium"]);
    expect(android(860, 600, null, { top: 0, bottom: 0, left: 20, right: 0 }).sizeClass).toBe("expanded");
  });

  it("treats a square window as portrait", () => {
    expect(android(802, 802).orientation).toBe("portrait");
  });
});

describe("normalizeFoldFeature", () => {
  const window = { width: 1114, height: 720 };

  it("accepts the bridge payload, keeps a zero-width crease and clips to the window", () => {
    expect(
      normalizeFoldFeature(
        { bounds: { x: 540, y: -10, width: 34, height: 740 }, axis: "vertical", state: "FLAT", isSeparating: true, occlusionType: "FULL", windowWidth: 1114, windowHeight: 720 },
        window,
      ),
    ).toEqual({ bounds: { x: 540, y: 0, width: 34, height: 720 }, axis: "vertical", state: "flat", isSeparating: true, occlusion: "full" });
    expect(normalizeFoldFeature({ bounds: { x: 557, y: 0, width: 0, height: 720 }, axis: "vertical", state: "HALF_OPENED" }, window)?.bounds.width).toBe(0);
  });

  it("drops non-finite, negative, zero-length and stale-window features", () => {
    expect(normalizeFoldFeature({ bounds: { x: Number.NaN, y: 0, width: 0, height: 720 }, axis: "vertical" }, window)).toBeNull();
    expect(normalizeFoldFeature({ bounds: { x: 540, y: 0, width: -1, height: 720 }, axis: "vertical" }, window)).toBeNull();
    expect(normalizeFoldFeature({ bounds: { x: 540, y: 0, width: 34, height: 0 }, axis: "vertical" }, window)).toBeNull();
    expect(normalizeFoldFeature({ bounds: { x: 2000, y: 0, width: 34, height: 720 }, axis: "vertical" }, window)).toBeNull();
    expect(
      normalizeFoldFeature({ bounds: { x: 540, y: 0, width: 34, height: 720 }, axis: "vertical", windowWidth: 720, windowHeight: 1114 }, window),
    ).toBeNull();
    expect(normalizeFoldFeature(null, window)).toBeNull();
    expect(normalizeFoldFeature({ bounds: { x: 0, y: 0, width: 1, height: 1 }, axis: "diagonal" }, window)).toBeNull();
  });

  it("orders posture: FULL, then separating or half-opened by axis, else flat", () => {
    const bounds = { x: 0, y: 0, width: 10, height: 10 };
    expect(foldPosture(fold(bounds, "horizontal", { occlusion: "full", state: "half-opened" }))).toBe("dual-screen");
    expect(foldPosture(fold(bounds, "vertical", { state: "half-opened" }))).toBe("book");
    expect(foldPosture(fold(bounds, "horizontal", { isSeparating: true }))).toBe("tabletop");
    expect(foldPosture(fold(bounds, "vertical"))).toBe("flat");
    expect(foldPosture(null)).toBe("flat");
  });

  it("projects only a vertical fold onto the legacy window hinge", () => {
    const vertical = android(717, 841, fold({ x: 358, y: 0, width: 0, height: 841 }, "vertical", { state: "half-opened" }));
    expect(verticalHingeOf(vertical)).toEqual({ x: 358, width: 0 });
    const tabletop = android(841, 717, fold({ x: 0, y: 358, width: 841, height: 0 }, "horizontal", { state: "half-opened" }));
    expect(verticalHingeOf(tabletop)).toBeNull();
    // A flat, non-separating fold reports no hinge at all, so a wide flat Fold splits by width alone.
    expect(android(717, 841, fold({ x: 358, y: 0, width: 0, height: 841 }, "vertical")).hingeBounds).toBeNull();
  });

  it("reads a UIKit dual-screen division as a FULL vertical fold", () => {
    const metrics: NativeLayoutMetrics = {
      ...iosMetrics(1114, 720, "regular"),
      hasHinge: true,
      reservedRegions: [{ kind: "division", x: 540, y: 0, width: 34, height: 720 }],
    };
    const viewport = deriveAdaptiveViewport({ width: 1114, height: 720, platform: "ios", isPad: false, nativeMetrics: metrics, nativeWorkspace: true });
    expect([viewport.posture, viewport.occluding]).toEqual(["dual-screen", true]);
    expect(viewport.layout.listPaneWidth).toBe(540);
  });
});

describe("window-level overlays", () => {
  it("centers the Live pill in the detail and never on a fold or the split seam", () => {
    const pad = iPad(1366, 1024);
    const detail = deriveDetailFrame({ viewport: pad, sidebarVisible: true });
    expect(deriveLivePillFrame({ viewport: pad, detail })).toMatchObject({ left: 703, width: 340 });

    const duo = android(1114, 720, fold({ x: 540, y: 0, width: 34, height: 720 }, "vertical", { occlusion: "full" }));
    for (const sidebarVisible of [true, false]) {
      const pill = deriveLivePillFrame({ viewport: duo, detail: deriveDetailFrame({ viewport: duo, sidebarVisible }) });
      expect(pill.left).toBeGreaterThanOrEqual(574 + FOLD_TOUCH_CLEARANCE);
      expect(overlaps({ start: pill.left, end: pill.left + pill.width }, duo.hingeBounds!)).toBe(false);
    }

    // With no registered detail, a window-wide pill still steps off a zero-width crease.
    const book = android(717, 841, fold({ x: 358, y: 0, width: 0, height: 841 }, "vertical", { state: "half-opened" }));
    const pill = deriveLivePillFrame({ viewport: book, detail: null });
    expect(pill.left).toBeGreaterThanOrEqual(358 + FOLD_TOUCH_CLEARANCE);
    expect(pill.left + pill.width).toBeLessThanOrEqual(717);

    const phone = deriveAdaptiveViewport({ width: 390, height: 844, platform: "ios", isPad: false });
    expect(deriveLivePillFrame({ viewport: phone, detail: null })).toMatchObject({ left: 25, width: 340 });
  });

  it("opens Live as a trailing non-modal panel on tablets and full screen on phones", () => {
    const pad = deriveAdaptiveViewport({
      width: 1366,
      height: 1024,
      platform: "ios",
      isPad: true,
      nativeWorkspace: true,
      nativeMetrics: iosMetrics(1366, 1024, "regular", { top: 24, bottom: 20, left: 0, right: 0 }),
    });
    const panel = deriveLiveSheetPresentation({ viewport: pad, detail: deriveDetailFrame({ viewport: pad, sidebarVisible: true }) });
    // Below the status bar and the detail's top bar (PR 2), down to the bottom safe area.
    expect(panel).toEqual({ kind: "panel", x: 934, y: 100, width: 420, height: 892 });

    const duo = android(1114, 720, fold({ x: 540, y: 0, width: 34, height: 720 }, "vertical", { occlusion: "full" }));
    const duoPanel = deriveLiveSheetPresentation({ viewport: duo, detail: deriveDetailFrame({ viewport: duo, sidebarVisible: false }) });
    expect(duoPanel.kind).toBe("panel");
    if (duoPanel.kind === "panel") expect(duoPanel.x).toBeGreaterThanOrEqual(574);

    expect(deriveLiveSheetPresentation({ viewport: deriveAdaptiveViewport({ width: 390, height: 844, platform: "ios" }), detail: null })).toEqual({ kind: "fullscreen" });
    expect(deriveLiveSheetPresentation({ viewport: iPad(430, 900, "compact"), detail: null })).toEqual({ kind: "fullscreen" });
    // An Android phone in landscape is wide but not a tablet.
    expect(deriveLiveSheetPresentation({ viewport: android(915, 412), detail: null })).toEqual({ kind: "fullscreen" });
  });

  it("caps sheet content at 560 (forms) and 720 (documents) beside 16 of margin", () => {
    expect(deriveSheetContentWidth({ paneWidth: 390 })).toBeNull();
    expect(deriveSheetContentWidth({ paneWidth: 610 })).toBe(560);
    expect(deriveSheetContentWidth({ paneWidth: 1366 })).toBe(560);
    expect(deriveSheetContentWidth({ paneWidth: 1366, kind: "document" })).toBe(720);
    expect(deriveSheetContentWidth({ paneWidth: 700, kind: "document" })).toBe(668);
  });
});

describe("deriveHingeSafeContentPlacement", () => {
  const duoHinge = { x: 540, y: 0, width: 34, height: 720 };
  it("anchors the detail after the hinge when the list hides", () => {
    expect(deriveHingeSafeContentPlacement({ contentStart: 0, contentEnd: 1114, hinge: duoHinge })).toEqual({ width: 540, anchorEnd: true });
    expect(deriveHingeSafeContentPlacement({ contentStart: 0, contentEnd: 717, hinge: { x: 358, y: 0, width: 0, height: 841 } })).toEqual({ width: 359, anchorEnd: true });
  });
  it("leaves a detail already beside the hinge, or without one, alone", () => {
    expect(deriveHingeSafeContentPlacement({ contentStart: 574, contentEnd: 1114, hinge: duoHinge })).toBeNull();
    expect(deriveHingeSafeContentPlacement({ contentStart: 0, contentEnd: 1114, hinge: null })).toBeNull();
  });
  it("keeps the wider leading side when the trailing side cannot hold a detail", () => {
    expect(deriveHingeSafeContentPlacement({ contentStart: 0, contentEnd: 700, hinge: { x: 500, y: 0, width: 0, height: 800 } })).toEqual({ width: 500, anchorEnd: false });
  });
});

describe("Android rail width", () => {
  it("matches the rail the workspace draws on large tablets", async () => {
    const { ANDROID_WORKSPACE_RAIL_WIDTH } = await import("../features/workspace/AndroidWorkspaceNavigation");
    const { ANDROID_EXPANDED_WORKSPACE_RAIL_WIDTH } = await import("./adaptive-viewport");
    expect(ANDROID_WORKSPACE_RAIL_WIDTH).toBe(ANDROID_EXPANDED_WORKSPACE_RAIL_WIDTH);
  });
});

describe("review round 1: folds always win over the tablet gate", () => {
  it("keeps Live on one side of a UIKit dual-screen gap on a phone-class device", () => {
    const metrics: NativeLayoutMetrics = {
      ...iosMetrics(1114, 720, "regular"),
      hasHinge: true,
      reservedRegions: [{ kind: "division", x: 540, y: 0, width: 34, height: 720 }],
    };
    const viewport = deriveAdaptiveViewport({ width: 1114, height: 720, platform: "ios", isPad: false, nativeMetrics: metrics, nativeWorkspace: true });
    const live = deriveLiveSheetPresentation({ viewport, detail: deriveDetailFrame({ viewport, sidebarVisible: true }) });
    expect(live.kind).toBe("panel");
    if (live.kind === "panel") {
      expect(live.x).toBeGreaterThanOrEqual(574 + FOLD_TOUCH_CLEARANCE);
      expect(live.x + live.width).toBeLessThanOrEqual(1114);
    }
  });

  it("keeps Live above a tabletop fold even when the upper half is too short for a trailing panel", () => {
    const tabletop = android(841, 717, fold({ x: 0, y: 358, width: 841, height: 0 }, "horizontal", { state: "half-opened" }), {
      top: 24,
      bottom: 0,
      left: 0,
      right: 0,
    });
    const live = deriveLiveSheetPresentation({ viewport: tabletop, detail: deriveDetailFrame({ viewport: tabletop, sidebarVisible: true }) });
    // It leaves the detail's top bar (PR 2) since the controls still fit below it.
    expect(live).toEqual({ kind: "panel", x: 358, y: 24 + 64, width: 483, height: 358 - FOLD_TOUCH_CLEARANCE - 24 - 64 });
  });

  it("places a window-wide sheet column inside one side of a spanned gap", () => {
    const hinge = { x: 540, y: 0, width: 34, height: 720 };
    expect(deriveSheetColumnFrame({ paneWidth: 1114, hinge })).toEqual({ left: 574, width: 540 });
    expect(deriveSheetColumnFrame({ paneWidth: 1366, hinge: null })).toEqual({ left: 403, width: 560 });
    expect(deriveSheetColumnFrame({ paneWidth: 390, hinge: null })).toBeNull();
    // A wide flat window with a zero-width book crease keeps the column on the trailing half.
    expect(deriveSheetColumnFrame({ paneWidth: 1400, hinge: { x: 700, y: 0, width: 0, height: 900 } })).toEqual({ left: 770, width: 560 });
  });
});
