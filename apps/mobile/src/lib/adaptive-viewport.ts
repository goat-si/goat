import type { NativeLayoutMetrics } from "./reserved-regions";
import {
  ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
  ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH,
  ANDROID_LARGE_TABLET_MIN_WIDTH,
  SPLIT_DETAIL_MIN_WIDTH,
  SPLIT_SIDEBAR_MIN_WIDTH,
  alignListPaneToHinge,
  deriveLayout,
  type Layout,
} from "./layout";

/**
 * One window, measured once: size class, orientation, fold posture and the regions content may use.
 * Pure and platform-free so the same numbers drive the root stack, the workspace columns and the
 * window-level overlays (Live, sheets). Units are the window's logical points (iOS) or dp (Android).
 */

export interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface EdgeInsets {
  readonly top: number;
  readonly bottom: number;
  readonly left: number;
  readonly right: number;
}

export type WindowSizeClass = "compact" | "medium" | "expanded";
export type WindowOrientation = "portrait" | "landscape";
export type FoldPosture = "flat" | "book" | "tabletop" | "dual-screen";
export type FoldAxis = "vertical" | "horizontal";

/** A display feature in window coordinates (Jetpack WindowManager FoldingFeature or a UIKit division). */
export interface WindowFoldFeature {
  readonly bounds: Rect;
  readonly axis: FoldAxis;
  readonly state: "flat" | "half-opened";
  readonly isSeparating: boolean;
  readonly occlusion: "none" | "full";
}

/** Material 3 window size classes (Apple's regular width starts in the same band on iPad). */
export const WINDOW_COMPACT_MAX_WIDTH = 600;
export const WINDOW_EXPANDED_MIN_WIDTH = 840;
/** Phone landscape and other short windows: chrome tightens below this height. */
export const WINDOW_COMPACT_MAX_HEIGHT = 500;
/** The Android rail beside list and detail once the window is a large tablet. */
export const ANDROID_EXPANDED_WORKSPACE_RAIL_WIDTH = 72;
/** Minimum touch clearance kept between interactive content and a fold. */
export const FOLD_TOUCH_CLEARANCE = 8;
/** A horizontal fold keeps content in one half only when that half can hold header, feed and composer. */
export const FOLD_MIN_SEGMENT_HEIGHT = 240;

export interface AdaptiveViewport {
  readonly width: number;
  readonly height: number;
  readonly usableWidth: number;
  readonly sizeClass: WindowSizeClass;
  readonly orientation: WindowOrientation;
  /** A styling hint only: iPad on iOS, a window whose short side is at least 600 elsewhere. */
  readonly isTablet: boolean;
  readonly compactHeight: boolean;
  /** List and detail can sit side by side in this window (an overlaying sidebar does not count). */
  readonly isSplitPane: boolean;
  readonly posture: FoldPosture;
  readonly axis: FoldAxis | null;
  readonly hingeBounds: Rect | null;
  readonly separating: boolean;
  readonly occluding: boolean;
  readonly safeArea: EdgeInsets;
  readonly safeFrame: Rect;
  /** The safe frame split on each side of a separating fold; one entry when there is none. */
  readonly segments: readonly Rect[];
  /** The Android navigation rail width while the workspace is split, else 0. */
  readonly railWidth: number;
  readonly layout: Layout;
}

export interface AdaptiveViewportInput {
  readonly width: number;
  readonly height: number;
  readonly platform: string;
  readonly isPad?: boolean;
  readonly safeArea?: Partial<EdgeInsets> | null;
  readonly nativeMetrics?: NativeLayoutMetrics | null;
  readonly nativeWorkspace?: boolean;
  readonly fold?: WindowFoldFeature | null;
}

function finiteNonNegative(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? Math.max(0, value) : 0;
}

function normalizeInsets(insets: Partial<EdgeInsets> | null | undefined): EdgeInsets {
  return {
    top: finiteNonNegative(insets?.top),
    bottom: finiteNonNegative(insets?.bottom),
    left: finiteNonNegative(insets?.left),
    right: finiteNonNegative(insets?.right),
  };
}

export function windowSizeClass(usableWidth: number): WindowSizeClass {
  if (!(usableWidth >= WINDOW_COMPACT_MAX_WIDTH)) return "compact";
  return usableWidth < WINDOW_EXPANDED_MIN_WIDTH ? "medium" : "expanded";
}

/**
 * Validates a fold reported by the native observer. Bounds outside the window are clipped; a feature
 * with no length along its axis, non-finite numbers, or one measured for another window size (a late
 * event from before a rotation) is dropped. A zero-thickness crease is kept.
 */
export function normalizeFoldFeature(
  raw: unknown,
  window: { readonly width: number; readonly height: number },
): WindowFoldFeature | null {
  if (typeof raw !== "object" || raw === null) return null;
  const value = raw as Record<string, unknown>;
  const bounds = value.bounds as Record<string, unknown> | undefined;
  if (typeof bounds !== "object" || bounds === null) return null;
  const numbers = [bounds.x, bounds.y, bounds.width, bounds.height];
  if (!numbers.every((n) => typeof n === "number" && Number.isFinite(n))) return null;
  const [x, y, width, height] = numbers as [number, number, number, number];
  if (width < 0 || height < 0) return null;
  const axis = value.axis === "horizontal" ? "horizontal" : value.axis === "vertical" ? "vertical" : null;
  if (axis === null) return null;
  for (const [key, size] of [
    ["windowWidth", window.width],
    ["windowHeight", window.height],
  ] as const) {
    const reported = value[key];
    if (typeof reported === "number" && Number.isFinite(reported) && Math.abs(reported - size) > 2) {
      return null;
    }
  }
  const left = Math.max(0, x);
  const top = Math.max(0, y);
  const right = Math.min(window.width, x + width);
  const bottom = Math.min(window.height, y + height);
  if (right < left || bottom < top) return null;
  const clipped = { x: left, y: top, width: right - left, height: bottom - top };
  if (axis === "vertical" ? clipped.height <= 0 : clipped.width <= 0) return null;
  return {
    bounds: clipped,
    axis,
    state: value.state === "half-opened" || value.state === "HALF_OPENED" ? "half-opened" : "flat",
    isSeparating: value.isSeparating === true,
    occlusion: value.occlusionType === "full" || value.occlusionType === "FULL" || value.occlusion === "full" ? "full" : "none",
  };
}

/** The book-posture hinge older native builds report (window x and width only). */
export function legacyBookFold(
  hinge: { readonly x: number; readonly width: number } | null,
  window: { readonly width: number; readonly height: number },
): WindowFoldFeature | null {
  if (!hinge) return null;
  return normalizeFoldFeature(
    {
      bounds: { x: hinge.x, y: 0, width: hinge.width, height: window.height },
      axis: "vertical",
      state: "half-opened",
      isSeparating: true,
      occlusionType: "none",
    },
    window,
  );
}

/** UIKit reports a dual-screen gap as a full-height "division" reserved region. */
function iosDivisionFold(metrics: NativeLayoutMetrics | null | undefined): WindowFoldFeature | null {
  const division = metrics?.reservedRegions.find(
    (region) => region.kind === "division" && region.height >= metrics.height / 2,
  );
  if (!metrics || !division) return null;
  return normalizeFoldFeature(
    { bounds: division, axis: "vertical", state: "flat", isSeparating: true, occlusionType: "full" },
    metrics,
  );
}

export function foldPosture(feature: WindowFoldFeature | null): FoldPosture {
  if (!feature) return "flat";
  if (feature.occlusion === "full") return "dual-screen";
  if (feature.isSeparating || feature.state === "half-opened") {
    return feature.axis === "vertical" ? "book" : "tabletop";
  }
  return "flat";
}

function splitAlongFold(frame: Rect, hinge: Rect, axis: FoldAxis): Rect[] {
  if (axis === "vertical") {
    const end = frame.x + frame.width;
    const parts = [
      { x: frame.x, y: frame.y, width: Math.min(hinge.x, end) - frame.x, height: frame.height },
      { x: Math.max(frame.x, hinge.x + hinge.width), y: frame.y, width: 0, height: frame.height },
    ];
    parts[1] = { ...parts[1]!, width: end - parts[1]!.x };
    return parts.filter((part) => part.width > 0);
  }
  const end = frame.y + frame.height;
  const top = { x: frame.x, y: frame.y, width: frame.width, height: Math.min(hinge.y, end) - frame.y };
  const bottomY = Math.max(frame.y, hinge.y + hinge.height);
  const bottom = { x: frame.x, y: bottomY, width: frame.width, height: end - bottomY };
  return [top, bottom].filter((part) => part.height > 0);
}

export function deriveAdaptiveViewport(input: AdaptiveViewportInput): AdaptiveViewport {
  const width = finiteNonNegative(input.width);
  const height = finiteNonNegative(input.height);
  const metrics = input.nativeMetrics ?? null;
  const safeArea = normalizeInsets(metrics?.safeArea ?? input.safeArea);
  const usableWidth = Math.max(0, width - safeArea.left - safeArea.right);
  const android = input.platform === "android";
  const rail = usableWidth < ANDROID_LARGE_TABLET_MIN_WIDTH
    ? ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH
    : ANDROID_EXPANDED_WORKSPACE_RAIL_WIDTH;
  const fold = input.fold ?? (input.platform === "ios" ? iosDivisionFold(metrics) : null);
  const posture = foldPosture(fold);
  const separates = posture !== "flat" && fold !== null;
  const baseLayout = deriveLayout({
    width,
    height,
    platform: input.platform,
    leadingWidth: android ? rail : 0,
    horizontalSafeArea: safeArea.left + safeArea.right,
    nativeMetrics: metrics,
    nativeWorkspace: input.nativeWorkspace,
  });
  // UIKit already places its columns on a division; Android aligns the list to a vertical fold here.
  const layout =
    android && separates && fold.axis === "vertical"
      ? alignListPaneToHinge({
          layout: baseLayout,
          hinge: { x: fold.bounds.x, width: fold.bounds.width },
          viewportWidth: width,
          leadingWidth: rail,
          leftInset: safeArea.left,
          rightInset: safeArea.right,
          minSidebarWidth: usableWidth < ANDROID_LARGE_TABLET_MIN_WIDTH ? ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH : SPLIT_SIDEBAR_MIN_WIDTH,
        })
      : baseLayout;
  const safeFrame = {
    x: safeArea.left,
    y: safeArea.top,
    width: usableWidth,
    height: Math.max(0, height - safeArea.top - safeArea.bottom),
  };
  return {
    width,
    height,
    usableWidth,
    sizeClass: windowSizeClass(usableWidth),
    orientation: width > height ? "landscape" : "portrait",
    isTablet: input.platform === "ios" ? input.isPad === true : Math.min(width, height) >= WINDOW_COMPACT_MAX_WIDTH,
    compactHeight: height < WINDOW_COMPACT_MAX_HEIGHT,
    isSplitPane: layout.usesSplitView && !layout.primarySidebarOverlaysContent,
    posture,
    axis: fold?.axis ?? null,
    hingeBounds: separates ? fold.bounds : null,
    separating: separates && (fold.isSeparating || fold.state === "half-opened" || fold.occlusion === "full"),
    occluding: fold?.occlusion === "full",
    safeArea,
    safeFrame,
    segments: separates ? splitAlongFold(safeFrame, fold.bounds, fold.axis) : [safeFrame],
    railWidth: android && layout.usesSplitView ? rail : 0,
    layout,
  };
}

/** The legacy vertical hinge (window x and width) older consumers read from WindowHingeContext. */
export function verticalHingeOf(viewport: AdaptiveViewport): { readonly x: number; readonly width: number } | null {
  return viewport.hingeBounds && viewport.axis === "vertical"
    ? { x: viewport.hingeBounds.x, width: viewport.hingeBounds.width }
    : null;
}

/**
 * Keeps a horizontal span [start, end) off a vertical fold. A span that crosses it moves to the
 * trailing side when that side still holds `minWidth`, else to the wider side.
 */
export function avoidVerticalFold(
  span: { readonly start: number; readonly end: number },
  hinge: Rect | null,
  minWidth: number,
): { readonly start: number; readonly end: number } {
  if (!hinge || span.end <= span.start) return span;
  const hingeEnd = hinge.x + hinge.width;
  const crosses = span.start < Math.max(hingeEnd, hinge.x + 0.001) && span.end > hinge.x;
  if (!crosses) return span;
  const leading = { start: span.start, end: Math.min(span.end, hinge.x) };
  const trailing = { start: Math.max(span.start, hingeEnd), end: span.end };
  const trailingWidth = trailing.end - trailing.start;
  if (trailingWidth >= minWidth) return trailing;
  return leading.end - leading.start > trailingWidth ? leading : trailing;
}

/** The vertical band [top, bottom) content uses beside a horizontal fold: the upper half when it is tall enough. */
export function avoidHorizontalFold(
  band: { readonly top: number; readonly bottom: number },
  hinge: Rect | null,
): { readonly top: number; readonly bottom: number } {
  if (!hinge || band.bottom <= band.top) return band;
  const hingeEnd = hinge.y + hinge.height;
  if (!(band.top < Math.max(hingeEnd, hinge.y + 0.001) && band.bottom > hinge.y)) return band;
  const upper = { top: band.top, bottom: Math.min(band.bottom, hinge.y) };
  const lower = { top: Math.max(band.top, hingeEnd), bottom: band.bottom };
  if (upper.bottom - upper.top >= FOLD_MIN_SEGMENT_HEIGHT) return upper;
  return lower.bottom - lower.top > upper.bottom - upper.top ? lower : upper;
}

/**
 * Where the selected detail sits in the window. It follows the list and rail while they show and
 * never crosses a separating fold: with the list hidden on a spanned dual-screen window the detail
 * still starts after the hinge.
 */
export function deriveDetailFrame(input: {
  readonly viewport: AdaptiveViewport;
  readonly sidebarVisible: boolean;
  readonly inspectorWidth?: number;
}): Rect {
  const { viewport } = input;
  const { layout } = viewport;
  const leading =
    layout.usesSplitView && input.sidebarVisible && !layout.primarySidebarOverlaysContent
      ? viewport.railWidth + (layout.listPaneWidth ?? 0) + (layout.listPaneGap ?? 0)
      : 0;
  const end = Math.max(leading, viewport.width - finiteNonNegative(input.inspectorWidth));
  const vertical = viewport.axis === "vertical" ? viewport.hingeBounds : null;
  const horizontal = viewport.axis === "horizontal" ? viewport.hingeBounds : null;
  const span = avoidVerticalFold({ start: leading, end }, vertical, SPLIT_DETAIL_MIN_WIDTH);
  const band = avoidHorizontalFold({ top: 0, bottom: viewport.height }, horizontal);
  return { x: span.start, y: band.top, width: span.end - span.start, height: band.bottom - band.top };
}

/** Chat reading measure: the outer column (header cards, feed, composer) and the prose inside it. */
export const CHAT_COLUMN_MAX_WIDTH = 760;
export const CHAT_PROSE_MAX_WIDTH = 720;

export function deriveChatColumn(paneWidth: number): { readonly width: number; readonly sideMargin: number } {
  const pane = finiteNonNegative(paneWidth);
  const width = Math.min(pane, CHAT_COLUMN_MAX_WIDTH);
  return { width, sideMargin: (pane - width) / 2 };
}

/** Sheet content width: full width on compact windows, a centered card on wider ones. */
export const SHEET_FORM_MAX_WIDTH = 560;
export const SHEET_DOCUMENT_MAX_WIDTH = 720;
export const SHEET_SIDE_MARGIN = 16;

export function deriveSheetContentWidth(input: {
  readonly paneWidth: number;
  readonly kind?: "form" | "document";
}): number | null {
  const pane = finiteNonNegative(input.paneWidth);
  if (pane < WINDOW_COMPACT_MAX_WIDTH) return null;
  const cap = input.kind === "document" ? SHEET_DOCUMENT_MAX_WIDTH : SHEET_FORM_MAX_WIDTH;
  return Math.max(0, Math.min(cap, pane - 2 * SHEET_SIDE_MARGIN));
}

/**
 * Where a window-wide sheet column goes: centered in the pane, or inside one side of a separating
 * vertical fold when the sheet spans it (a full-screen modal on a spanned dual-screen window).
 * Null keeps the full width (a compact pane without a fold).
 */
export function deriveSheetColumnFrame(input: {
  readonly paneWidth: number;
  readonly kind?: "form" | "document";
  readonly hinge: Rect | null;
}): { readonly left: number; readonly width: number } | null {
  const pane = finiteNonNegative(input.paneWidth);
  const span = avoidVerticalFold({ start: 0, end: pane }, input.hinge, SPLIT_DETAIL_MIN_WIDTH);
  const spanWidth = span.end - span.start;
  const width = deriveSheetContentWidth({ paneWidth: spanWidth, kind: input.kind });
  if (width === null) return span.start === 0 && span.end === pane ? null : { left: span.start, width: spanWidth };
  return { left: span.start + (spanWidth - width) / 2, width };
}

/** The part of the detail the overlay may use: inside the safe frame and on one side of any fold. */
export function overlayRegion(viewport: AdaptiveViewport, detail: Rect | null, minWidth: number): Rect {
  const base = detail ?? { x: 0, y: 0, width: viewport.width, height: viewport.height };
  const safe = viewport.safeFrame;
  const start = Math.max(base.x, safe.x);
  const end = Math.max(start, Math.min(base.x + base.width, safe.x + safe.width));
  const vertical = viewport.axis === "vertical" ? viewport.hingeBounds : null;
  const span = avoidVerticalFold({ start, end }, vertical, minWidth);
  const clearance = (edge: number) =>
    vertical && (Math.abs(edge - vertical.x) < 0.5 || Math.abs(edge - (vertical.x + vertical.width)) < 0.5)
      ? FOLD_TOUCH_CLEARANCE
      : 0;
  const left = span.start + clearance(span.start);
  const right = span.end - clearance(span.end);
  const top = Math.max(base.y, safe.y);
  const bottom = Math.max(top, Math.min(base.y + base.height, safe.y + safe.height));
  const horizontal = viewport.axis === "horizontal" ? viewport.hingeBounds : null;
  const band = avoidHorizontalFold({ top, bottom }, horizontal);
  const near = (edge: number, line: number) => horizontal !== null && Math.abs(edge - line) < 0.5;
  const bandTop = band.top + (horizontal && near(band.top, horizontal.y + horizontal.height) ? FOLD_TOUCH_CLEARANCE : 0);
  const bandBottom = band.bottom - (horizontal && near(band.bottom, horizontal.y) ? FOLD_TOUCH_CLEARANCE : 0);
  return { x: left, y: bandTop, width: Math.max(0, right - left), height: Math.max(0, bandBottom - bandTop) };
}

export const LIVE_PILL_MAX_WIDTH = 340;
export const LIVE_PILL_SIDE_MARGIN = 16;

/** The collapsed call pill: centered in the detail, clear of the split seam and of any fold. */
export function deriveLivePillFrame(input: {
  readonly viewport: AdaptiveViewport;
  readonly detail: Rect | null;
}): { readonly left: number; readonly width: number; readonly regionTop: number; readonly regionBottom: number } {
  const region = overlayRegion(input.viewport, input.detail, LIVE_PILL_MAX_WIDTH + 2 * LIVE_PILL_SIDE_MARGIN);
  const width = Math.max(0, Math.min(LIVE_PILL_MAX_WIDTH, region.width - 2 * LIVE_PILL_SIDE_MARGIN));
  return {
    left: region.x + (region.width - width) / 2,
    width,
    regionTop: region.y,
    regionBottom: region.y + region.height,
  };
}

export const LIVE_PANEL_MAX_WIDTH = 420;
export const LIVE_PANEL_MIN_WIDTH = 320;
export const LIVE_PANEL_MARGIN = 12;

export type LiveSheetPresentation =
  | { readonly kind: "fullscreen" }
  | { readonly kind: "panel"; readonly x: number; readonly y: number; readonly width: number; readonly height: number };

/**
 * The expanded call. Phones keep the full-screen sheet. A tablet, unfolded foldable or spanned
 * dual-screen window gets a non-modal panel at the trailing edge of the detail, on one side of any
 * fold, so the list and the thread stay usable during the call. Whenever a fold separates the window
 * the call never crosses it: when no trailing panel fits, it fills the detail's side of the fold.
 */
export function deriveLiveSheetPresentation(input: {
  readonly viewport: AdaptiveViewport;
  readonly detail: Rect | null;
}): LiveSheetPresentation {
  const { viewport } = input;
  const folded = viewport.separating && viewport.hingeBounds !== null;
  if (!folded && (!viewport.isTablet || viewport.sizeClass === "compact")) return { kind: "fullscreen" };
  const region = overlayRegion(viewport, input.detail, LIVE_PANEL_MIN_WIDTH + 2 * LIVE_PANEL_MARGIN);
  const width = Math.min(LIVE_PANEL_MAX_WIDTH, region.width - 2 * LIVE_PANEL_MARGIN);
  const height = region.height - 2 * LIVE_PANEL_MARGIN;
  if (viewport.isTablet && viewport.sizeClass !== "compact" && width >= LIVE_PANEL_MIN_WIDTH && height >= LIVE_PANEL_MIN_WIDTH) {
    return {
      kind: "panel",
      x: region.x + region.width - LIVE_PANEL_MARGIN - width,
      y: region.y + LIVE_PANEL_MARGIN,
      width,
      height,
    };
  }
  if (!folded) return { kind: "fullscreen" };
  return { kind: "panel", x: region.x, y: region.y, width: region.width, height: region.height };
}

/**
 * Android lays the detail out with flex beside the rail and list. When that slot would cross a
 * separating vertical fold (the list hidden on a book fold or a spanned dual-screen window), returns
 * the width the detail keeps and whether it anchors to the slot's end; null when nothing moves.
 */
export function deriveHingeSafeContentPlacement(input: {
  readonly contentStart: number;
  readonly contentEnd: number;
  readonly hinge: Rect | null;
}): { readonly width: number; readonly anchorEnd: boolean } | null {
  const span = { start: input.contentStart, end: input.contentEnd };
  const safe = avoidVerticalFold(span, input.hinge, SPLIT_DETAIL_MIN_WIDTH);
  if (safe.start === span.start && safe.end === span.end) return null;
  return { width: Math.max(0, safe.end - safe.start), anchorEnd: safe.start > span.start };
}
