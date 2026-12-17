import { describe, expect, it } from "vite-plus/test";

import { boardFooterMaxHeight } from "../features/board/boardPresentation";
import {
  FOLD_TOUCH_CLEARANCE,
  LIVE_PANEL_CONTROLS_MIN_HEIGHT,
  LIVE_PANEL_TOP_BAR_CLEARANCE,
  commandPaletteSideInsets,
  deriveAdaptiveViewport,
  deriveBoardSheetFrame,
  deriveDetailFrame,
  deriveFoldWorkspaceBand,
  deriveFullScreenSidePadding,
  deriveLivePillFrame,
  deriveLiveSheetPresentation,
  deriveOverlayBand,
  deriveOverlaySpan,
  deriveReadableSidePadding,
  foldBandKeyboardOffset,
  normalizeFoldFeature,
  type Rect,
  type WindowFoldFeature,
} from "./adaptive-viewport";
import type { NativeLayoutMetrics } from "./reserved-regions";

/** PR 2 of the adaptive layout: the surfaces beyond the thread, and the PR 1 follow-ups. */

const ZERO = { top: 0, bottom: 0, left: 0, right: 0 };

function iosMetrics(width: number, height: number, safeArea = ZERO): NativeLayoutMetrics {
  return { width, height, horizontalSizeClass: "regular", verticalBarEdge: "none", safeArea, reservedRegions: [] };
}

function iPad(width: number, height: number, safeArea = { top: 24, bottom: 20, left: 0, right: 0 }) {
  return deriveAdaptiveViewport({
    width,
    height,
    platform: "ios",
    isPad: true,
    nativeWorkspace: true,
    nativeMetrics: iosMetrics(width, height, safeArea),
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

const duoHinge = { x: 540, y: 0, width: 34, height: 720 };
const duo = () => android(1114, 720, fold(duoHinge, "vertical", { occlusion: "full", isSeparating: true }));
const tabletop = () =>
  android(841, 717, fold({ x: 0, y: 358, width: 841, height: 0 }, "horizontal", { state: "half-opened" }), {
    ...ZERO,
    top: 24,
  });

describe("rail without a list (Android Settings, Inbox, Library)", () => {
  it("starts the detail after the rail, so the Live pill centers in what is left", () => {
    const fold717 = android(717, 841);
    const settings = deriveDetailFrame({ viewport: fold717, sidebarVisible: false, railVisible: true });
    expect([settings.x, settings.width]).toEqual([52, 665]);
    expect(deriveLivePillFrame({ viewport: fold717, detail: settings }).left).toBe(52 + (665 - 340) / 2);

    const tablet = android(1280, 800);
    const inbox = deriveDetailFrame({ viewport: tablet, sidebarVisible: false, railVisible: true });
    expect([inbox.x, inbox.width]).toEqual([72, 1208]);
    expect(deriveLivePillFrame({ viewport: tablet, detail: inbox }).left).toBe(72 + (1208 - 340) / 2);
  });

  it("keeps the list-visible frame and iOS (no rail) as they were", () => {
    expect(deriveDetailFrame({ viewport: android(1280, 800), sidebarVisible: true }).x).toBe(72 + 380);
    expect(deriveDetailFrame({ viewport: android(1280, 800), sidebarVisible: false }).x).toBe(0);
    expect(deriveDetailFrame({ viewport: iPad(1366, 1024), sidebarVisible: false, railVisible: true }).x).toBe(0);
  });
});

describe("flat, separating, non-FULL vertical fold", () => {
  it("is a book fold the detail keeps to one side of", () => {
    const window = { width: 717, height: 841 };
    const feature = normalizeFoldFeature(
      {
        bounds: { x: 358, y: 0, width: 0, height: 841 },
        axis: "vertical",
        state: "flat",
        isSeparating: true,
        occlusionType: "none",
        windowWidth: 717,
        windowHeight: 841,
      },
      window,
    );
    const viewport = android(717, 841, feature);
    expect([viewport.posture, viewport.separating, viewport.occluding]).toEqual(["book", true, false]);
    const detail = deriveDetailFrame({ viewport, sidebarVisible: false, railVisible: true });
    expect([detail.x, detail.width]).toEqual([358, 359]);
  });
});

describe("horizontal fold: the workspace in one half", () => {
  it("keeps the workspace above a tabletop fold and lifts the composer only past that half", () => {
    const band = deriveFoldWorkspaceBand(tabletop());
    expect(band).toEqual({ paddingTop: 0, paddingBottom: 717 - 358 + FOLD_TOUCH_CLEARANCE, safeTop: 24, safeBottom: 0 });
    const foldGap = band?.paddingBottom ?? 0;
    // A keyboard inside the lower half leaves the composer where it is (opened offset = keyboard).
    expect(foldBandKeyboardOffset({ bottomInset: 12, foldGap, keyboardHeight: 300 })).toBe(300);
    // A taller keyboard lifts it only by what reaches above the half.
    expect(420 - foldBandKeyboardOffset({ bottomInset: 12, foldGap, keyboardHeight: 420 })).toBe(420 - (12 + foldGap));
    expect(foldBandKeyboardOffset({ bottomInset: 12, foldGap, keyboardHeight: 0 })).toBe(12);
    // Without a band the offset is the bottom inset, as before.
    expect(foldBandKeyboardOffset({ bottomInset: 12, foldGap: 0, keyboardHeight: 300 })).toBe(12);
  });

  it("moves to the larger lower half when the upper one cannot hold header, feed and composer", () => {
    const low = android(720, 1114, fold({ x: 0, y: 200, width: 720, height: 34 }, "horizontal", { occlusion: "full" }), {
      ...ZERO,
      top: 24,
    });
    expect(deriveFoldWorkspaceBand(low)).toEqual({ paddingTop: 234 + FOLD_TOUCH_CLEARANCE, paddingBottom: 0, safeTop: 0, safeBottom: 0 });
  });

  it("does nothing without a horizontal fold", () => {
    expect(deriveFoldWorkspaceBand(android(1280, 800))).toBeNull();
    expect(deriveFoldWorkspaceBand(duo())).toBeNull();
  });
});

describe("Live panel: top bar and keyboard", () => {
  it("starts below the detail's top bar in landscape and portrait", () => {
    for (const pad of [iPad(1366, 1024), iPad(1024, 1366)]) {
      const live = deriveLiveSheetPresentation({ viewport: pad, detail: deriveDetailFrame({ viewport: pad, sidebarVisible: true }) });
      expect(live.kind).toBe("panel");
      if (live.kind !== "panel") continue;
      // 24 status bar + 50 iPad navigation bar end at 74; the panel starts below the bar's reserve.
      expect(live.y).toBe(24 + LIVE_PANEL_TOP_BAR_CLEARANCE + 12);
      expect(live.y).toBeGreaterThan(24 + 50);
      expect(live.x + live.width).toBe(pad.width - 12);
    }
  });

  it("ends above the soft keyboard without changing its presentation", () => {
    const pad = iPad(1366, 1024);
    const detail = deriveDetailFrame({ viewport: pad, sidebarVisible: true });
    const open = deriveLiveSheetPresentation({ viewport: pad, detail, keyboardHeight: 400 });
    expect(open).toEqual({ kind: "panel", x: 934, y: 100, width: 420, height: 1024 - 400 - 12 - 100 });
    if (open.kind === "panel") expect(open.y + open.height).toBeLessThanOrEqual(1024 - 400);
    // A tall keyboard: the panel grows up into the top bar's room so the header and controls still fit.
    const tall = deriveLiveSheetPresentation({ viewport: pad, detail, keyboardHeight: 750 });
    expect(tall).toEqual({ kind: "panel", x: 934, y: 1024 - 750 - 12 - LIVE_PANEL_CONTROLS_MIN_HEIGHT, width: 420, height: LIVE_PANEL_CONTROLS_MIN_HEIGHT });
    // A short tablet window (960 x 600): even from the safe top the controls get less than they need,
    // so the panel stays above the keyboard and below the status bar, and the sheet drops the words.
    const short = android(960, 600, null, { ...ZERO, top: 24 });
    const squeezed = deriveLiveSheetPresentation({ viewport: short, detail: null, keyboardHeight: 400 });
    expect(squeezed).toMatchObject({ kind: "panel", y: 24 + 12, height: 600 - 400 - 12 - 36 });
    if (squeezed.kind === "panel") expect(squeezed.height).toBeLessThan(LIVE_PANEL_CONTROLS_MIN_HEIGHT);
    // The Duo's side-of-the-fold panel also stops at the keyboard.
    const duoPanel = deriveLiveSheetPresentation({ viewport: duo(), detail: null, keyboardHeight: 300 });
    expect(duoPanel.kind).toBe("panel");
    if (duoPanel.kind === "panel") expect(duoPanel.y + duoPanel.height).toBeLessThanOrEqual(720 - 300);
  });
});

describe("Board sheet frame", () => {
  it("keeps the phone sheet as it was: full width, 62% of the safe height", () => {
    const phone = deriveAdaptiveViewport({ width: 390, height: 844, platform: "ios", isPad: false, safeArea: { top: 47, bottom: 34, left: 0, right: 0 } });
    expect(deriveBoardSheetFrame(phone)).toEqual({ left: 0, width: 390, height: Math.round(763 * 0.62), topInset: 55, bottomInset: 0 });
    // The sheet's own insets and window height win over native metrics that differ from them (on an
    // iPhone they report no insets): the phone sheet stays exactly where it was.
    const bare = deriveAdaptiveViewport({ width: 390, height: 900, platform: "ios", isPad: false, nativeMetrics: iosMetrics(390, 900) });
    expect(deriveBoardSheetFrame(bare, { top: 47, bottom: 34, height: 844 })).toMatchObject({ height: Math.round(763 * 0.62), topInset: 55 });
  });

  it("centers an 880 card on an iPad in both orientations", () => {
    expect(deriveBoardSheetFrame(iPad(1366, 1024))).toEqual({ left: 243, width: 880, height: Math.round(980 * 0.85), topInset: 32, bottomInset: 0 });
    expect(deriveBoardSheetFrame(iPad(1024, 1366))).toMatchObject({ left: 72, width: 880, height: Math.round(1322 * 0.85) });
  });

  it("uses a short window's height, stays on one side of a gap and above a tabletop fold", () => {
    expect(deriveBoardSheetFrame(android(1280, 480))).toMatchObject({ height: 472, width: 880, left: 200 });
    const spanned = deriveBoardSheetFrame(duo());
    expect([spanned.left, spanned.width]).toEqual([574, 540]);
    const table = deriveBoardSheetFrame(tabletop());
    expect(table).toEqual({ left: 16, width: 809, height: 717 - 32 - 367, topInset: 32, bottomInset: 367 });
    // The card's bottom edge stays above the fold by the touch clearance.
    expect(717 - table.bottomInset).toBe(358 - FOLD_TOUCH_CLEARANCE);
    const low = android(720, 1114, fold({ x: 0, y: 200, width: 720, height: 34 }, "horizontal", { occlusion: "full" }));
    expect(deriveBoardSheetFrame(low)).toMatchObject({ topInset: 234 + FOLD_TOUCH_CLEARANCE + 8, bottomInset: 0 });
  });

  it("caps the footer under the split by the split's height", () => {
    expect([boardFooterMaxHeight(0), boardFooterMaxHeight(900), boardFooterMaxHeight(400)]).toEqual([240, 240, 160]);
  });
});

describe("overlay cards, full-screen modals and readable lists", () => {
  it("keeps a window-wide overlay card on one side of a spanned gap", () => {
    expect(deriveOverlaySpan(duo(), 1114)).toEqual({ left: 574, width: 540 });
    expect(deriveOverlaySpan(iPad(1366, 1024), 1366)).toEqual({ left: 0, width: 1366 });
    expect(deriveOverlaySpan(null, 390)).toEqual({ left: 0, width: 390 });
  });

  it("keeps a window-wide overlay card in one half of a horizontal fold", () => {
    // Tabletop: the upper half holds it, clear of the crease.
    expect(deriveOverlayBand(tabletop())).toEqual({ top: 0, bottom: 717 - 358 + FOLD_TOUCH_CLEARANCE });
    // A short upper half on a dual-screen window held sideways: the lower one.
    const low = android(720, 1114, fold({ x: 0, y: 200, width: 720, height: 34 }, "horizontal", { occlusion: "full" }));
    expect(deriveOverlayBand(low)).toEqual({ top: 234 + FOLD_TOUCH_CLEARANCE, bottom: 0 });
    expect(deriveOverlayBand(duo())).toEqual({ top: 0, bottom: 0 });
    expect(deriveOverlayBand(null)).toEqual({ top: 0, bottom: 0 });
  });

  it("pads a full-screen modal for side safe areas and a spanned gap", () => {
    expect(deriveFullScreenSidePadding({ viewport: duo(), width: 1114, insets: ZERO })).toEqual({ paddingLeft: 574, paddingRight: 0 });
    expect(deriveFullScreenSidePadding({ viewport: iPad(1366, 1024), width: 1366, insets: ZERO })).toEqual({ paddingLeft: 0, paddingRight: 0 });
    expect(deriveFullScreenSidePadding({ viewport: android(915, 412), width: 915, insets: { left: 48, right: 0 } })).toEqual({ paddingLeft: 48, paddingRight: 0 });
  });

  it("pads a virtualized list into the 720 readable column", () => {
    expect(deriveReadableSidePadding({ paneWidth: 986, padding: 20, maxWidth: 720 })).toBe(20 + 133);
    expect(deriveReadableSidePadding({ paneWidth: 390, padding: 20, maxWidth: 720 })).toBe(20);
  });

  it("keeps the command palette on one side of a fold without stacking two sides' insets", () => {
    // UIKit already chose the leading side of a 960-wide window's division (insets 8 and 504); the
    // adaptive span would pick the trailing side. iOS keeps UIKit's choice and the card keeps width.
    const uikit = commandPaletteSideInsets({ platform: "ios", native: { left: 8, right: 504 }, span: { left: 504, width: 456 }, width: 960 });
    expect(uikit).toEqual({ left: 8, right: 504 });
    expect(960 - 32 - uikit.left - uikit.right).toBeGreaterThan(0);
    // Android's native metrics know no fold: the palette takes the span's side of a Duo gap.
    expect(commandPaletteSideInsets({ platform: "android", native: { left: 0, right: 0 }, span: deriveOverlaySpan(duo(), 1114), width: 1114 })).toEqual({ left: 574, right: 0 });
  });
});
