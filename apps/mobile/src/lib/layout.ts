import { scaledTypographyLineHeight } from "./appearancePreferences";
import { MOBILE_TYPOGRAPHY } from "./typography";
import type { NativeLayoutMetrics } from "./reserved-regions";

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

export const SPLIT_LAYOUT_MIN_WIDTH = 720;
export const SPLIT_LAYOUT_MIN_HEIGHT = 600;
/**
 * Android unfolded foldables (e.g. Galaxy Z Fold4/5 690x829dp, Fold6 707x823dp, Fold7/8 749x832dp)
 * use a slimmer 52dp navigation rail and 204-212dp sidebar below the 840dp large-tablet breakpoint
 * so the active chat pane keeps generous reading/writing space (>= 344dp at 600dp, ~431dp on Fold4).
 */
export const ANDROID_SPLIT_LAYOUT_MIN_WIDTH = 600;
export const ANDROID_SPLIT_LAYOUT_MIN_HEIGHT = 480;
export const ANDROID_LARGE_TABLET_MIN_WIDTH = 840;
export const ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH = 52;
export const ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH = 204;
export const ANDROID_FOLDABLE_SIDEBAR_MAX_WIDTH = 212;
export const SPLIT_DETAIL_MIN_WIDTH = 320;

export const SPLIT_SIDEBAR_MIN_WIDTH = 280;
const SPLIT_SIDEBAR_DEFAULT_MAX_WIDTH = 380;

const DUO_PORTRAIT_SIDEBAR_WIDTH = 300;

export const AUXILIARY_PANE_MIN_CONTENT_WIDTH = 960;
/**
 * The chat column (feed, cards, composer) on every platform and window: 760 outer, which leaves a
 * 720 prose measure inside the split feed's 20 side padding. Narrower panes use their full width.
 */
export const CHAT_CONTENT_MAX_WIDTH = 760;
// Limit Android reading width on wide foldables and tablets for comfortable desktop-parity prose lines.
export const ANDROID_READING_MAX_WIDTH = 760;
// min-h-8 uses the 14px rem configured in metro.config.js.
export const THREAD_WORK_ROW_MIN_HEIGHT = 28;

export function deriveThreadArrangementSizing(input: {
  readonly baseFontSize: number;
  readonly fontScale: number;
}) {
  const bodyLineHeight = scaledTypographyLineHeight(MOBILE_TYPOGRAPHY.body, input.baseFontSize);
  const headerLineHeight = scaledTypographyLineHeight(
    MOBILE_TYPOGRAPHY.footnote,
    input.baseFontSize,
  );
  return {
    rowHeight: Math.max(56, Math.ceil(2 * bodyLineHeight * input.fontScale) + 10),
    headerHeight: Math.max(48, Math.ceil(headerLineHeight * input.fontScale) + 24),
  };
}

export function deriveThreadWorkLogSizing(input: {
  readonly baseFontSize: number;
  readonly fontScale: number;
}) {
  const lineHeight = scaledTypographyLineHeight(MOBILE_TYPOGRAPHY.footnote, input.baseFontSize);
  return {
    textSizeKey: `${input.baseFontSize}:${input.fontScale}`,
    estimatedRowHeight: Math.max(
      THREAD_WORK_ROW_MIN_HEIGHT,
      Math.ceil(lineHeight * input.fontScale),
    ),
    // Accessibility scaling can exceed authored line heights; leave those rows measured.
    fixedRowHeight:
      input.fontScale <= 1 && lineHeight <= THREAD_WORK_ROW_MIN_HEIGHT
        ? THREAD_WORK_ROW_MIN_HEIGHT
        : undefined,
  };
}

export const AUXILIARY_PANE_MIN_WIDTH = 260;
const AUXILIARY_PANE_DEFAULT_MAX_WIDTH = 320;
const FILE_INSPECTOR_MIN_VIEWPORT_WIDTH = 820;
// The inspector keeps its own width, so the sidebar steps aside only when the page would get
// narrower than this: landscape 11" and 13" iPads keep three columns, portrait ones don't.
export const INSPECTOR_MIN_MAIN_WIDTH = 320;

export type LayoutVariant = "compact" | "split";

export interface Layout {
  readonly variant: LayoutVariant;
  readonly usesSplitView: boolean;
  readonly primarySidebarOverlaysContent: boolean;
  readonly listPaneWidth: number | null;
  readonly listPaneGap?: number;
  readonly shellPadding: number;
}

export interface WorkspacePaneLayout {
  readonly primarySidebarVisible: boolean;
  /** Whether the sidebar shows once a collapsed split expands; independent of the current width. */
  readonly primarySidebarWhenExpanded: boolean;
  readonly primarySidebarSuppressedByAuxiliary: boolean;
  readonly contentPaneWidth: number;
  readonly supportsAuxiliaryPane: boolean;
  readonly auxiliaryPaneVisible: boolean;
  readonly auxiliaryPaneWidth: number | null;
}

export interface FileInspectorPaneLayout {
  readonly supported: boolean;
  readonly width: number | null;
}

export function deriveThreadFeedInitialContentInset(input: {
  readonly platform: string;
  readonly usesNativeAutomaticInsets: boolean;
  readonly bottomContentInset: number;
}): { readonly bottom: number } | undefined {
  if (input.platform !== "android" || input.usesNativeAutomaticInsets) {
    return undefined;
  }

  return { bottom: Math.max(0, input.bottomContentInset) };
}

export type WorkspaceAuxiliaryPaneRole = "supplementary" | "inspector";

export function deriveLayout(input: {
  readonly width: number;
  readonly height: number;
  readonly platform?: string;
  readonly leadingWidth?: number;
  readonly horizontalSafeArea?: number;
  readonly nativeMetrics?: NativeLayoutMetrics | null;
  readonly nativeWorkspace?: boolean;
}): Layout {
  const { width, height } = input;
  const metrics = input.nativeMetrics;
  const resolvedHorizontalSafeArea = metrics
    ? metrics.safeArea.left + metrics.safeArea.right
    : Math.max(0, input.horizontalSafeArea ?? 0);
  const usableWidth = Math.max(0, width - resolvedHorizontalSafeArea);
  const isAndroidFoldablePath = !metrics && input.platform === "android";
  const leadingWidth = input.leadingWidth ?? 0;
  // UIKit retains split columns below the generic tablet breakpoint. Native
  // columns follow its size class while reserving room for both column minimums.
  // Unfolded in portrait, the inner display reports neither a side bar nor a
  // fold, only its hinge.
  const hasDuoGeometry =
    metrics &&
    (metrics.hasHinge === true ||
      metrics.verticalBarEdge !== "none" ||
      metrics.reservedRegions.some((region) => region.kind === "division"));
  const wideEnoughForSplit =
    metrics && (input.nativeWorkspace || hasDuoGeometry)
      ? metrics.horizontalSizeClass === "regular" &&
        usableWidth >= SPLIT_SIDEBAR_MIN_WIDTH + SPLIT_DETAIL_MIN_WIDTH &&
        (input.nativeWorkspace || height >= 400)
      : isAndroidFoldablePath
        ? usableWidth >= ANDROID_SPLIT_LAYOUT_MIN_WIDTH &&
          height >= ANDROID_SPLIT_LAYOUT_MIN_HEIGHT &&
          usableWidth - leadingWidth >= ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH + SPLIT_DETAIL_MIN_WIDTH
        : width >= SPLIT_LAYOUT_MIN_WIDTH && height >= SPLIT_LAYOUT_MIN_HEIGHT;

  if (!wideEnoughForSplit) {
    return {
      variant: "compact",
      usesSplitView: false,
      primarySidebarOverlaysContent: false,
      listPaneWidth: null,
      shellPadding: 0,
    };
  }

  const division = metrics?.reservedRegions.find(
    (region) =>
      region.kind === "division" &&
      region.height >= height / 2 &&
      region.x - metrics.safeArea.left >= SPLIT_SIDEBAR_MIN_WIDTH &&
      width - region.x - region.width - metrics.safeArea.right >= SPLIT_DETAIL_MIN_WIDTH,
  );
  const portraitDuo =
    input.nativeWorkspace === true && metrics?.hasHinge === true && width < height;
  const isCompactAndroidFoldable =
    isAndroidFoldablePath && usableWidth < ANDROID_LARGE_TABLET_MIN_WIDTH;
  const minSidebar = isCompactAndroidFoldable
    ? ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH
    : SPLIT_SIDEBAR_MIN_WIDTH;
  const maxSidebar = isCompactAndroidFoldable
    ? Math.max(
        minSidebar,
        Math.min(
          ANDROID_FOLDABLE_SIDEBAR_MAX_WIDTH,
          usableWidth - leadingWidth - SPLIT_DETAIL_MIN_WIDTH,
        ),
      )
    : isAndroidFoldablePath
      ? Math.max(
          minSidebar,
          Math.min(
            SPLIT_SIDEBAR_DEFAULT_MAX_WIDTH,
            usableWidth - leadingWidth - SPLIT_DETAIL_MIN_WIDTH,
          ),
        )
      : SPLIT_SIDEBAR_DEFAULT_MAX_WIDTH;
  const sidebarRatio = isCompactAndroidFoldable ? 0.3 : isAndroidFoldablePath ? 0.34 : 0.32;
  const isDuoLandscape =
    metrics?.hasHinge === true && metrics.verticalBarEdge !== "none" && width > height;
  return {
    variant: "split",
    usesSplitView: true,
    primarySidebarOverlaysContent: portraitDuo,
    listPaneWidth:
      division?.x ??
      (portraitDuo
        ? Math.min(DUO_PORTRAIT_SIDEBAR_WIDTH, usableWidth - INSPECTOR_MIN_MAIN_WIDTH)
        : clamp(
            Math.round(
              (isAndroidFoldablePath || isDuoLandscape ? usableWidth : width) * sidebarRatio,
            ),
            minSidebar,
            maxSidebar,
          )),
    ...(division ? { listPaneGap: division.width } : {}),
    shellPadding: 0,
  };
}

export interface VerticalHinge {
  readonly x: number;
  readonly width: number;
}

/**
 * Moves the list/detail split onto a book-posture hinge so neither pane straddles the crease.
 * `leadingWidth` is chrome left of the list pane, such as the Android navigation rail.
 */
export function alignListPaneToHinge(input: {
  readonly layout: Layout;
  readonly hinge: VerticalHinge | null;
  readonly viewportWidth: number;
  readonly leadingWidth: number;
  readonly leftInset?: number;
  readonly rightInset?: number;
  readonly minSidebarWidth?: number;
}): Layout {
  const { layout, hinge } = input;
  if (!hinge || !layout.usesSplitView) return layout;
  const minSidebarWidth = input.minSidebarWidth ?? SPLIT_SIDEBAR_MIN_WIDTH;
  const leftInset = Math.max(0, input.leftInset ?? 0);
  const rightInset = Math.max(0, input.rightInset ?? 0);
  // Keep listPaneWidth in the measured root coordinate system so leadingWidth + listPaneWidth === hinge.x.
  const listPaneWidth = hinge.x - input.leadingWidth;
  const usableListWidth = hinge.x - Math.max(input.leadingWidth, leftInset);
  const usableDetailWidth = input.viewportWidth - rightInset - hinge.x - hinge.width;
  if (
    listPaneWidth < minSidebarWidth ||
    usableListWidth < minSidebarWidth ||
    usableDetailWidth < SPLIT_DETAIL_MIN_WIDTH
  ) {
    return layout;
  }
  return { ...layout, listPaneWidth, listPaneGap: hinge.width };
}

/**
 * Whether the workspace root must keep the primary sidebar open. Native split
 * columns keep a sidebar toggle in the empty detail header, so only they may
 * collapse it there. Compact layouts stay pinned so a reveal request (such as
 * focusing search) cannot flip the saved preference for a later split view.
 */
/** Home's list, or the Settings list in its place, with no detail selected. */
export function isWorkspaceListPath(pathname: string): boolean {
  return pathname === "/" || pathname === "/settings";
}

export function isPrimarySidebarPinned(input: {
  readonly pathname: string;
  readonly nativeWorkspace: boolean;
  readonly usesSplitView: boolean;
}): boolean {
  return isWorkspaceListPath(input.pathname) && !(input.nativeWorkspace && input.usesSplitView);
}

export function deriveWorkspacePaneLayout(input: {
  readonly layout: Layout;
  readonly viewportWidth: number;
  readonly horizontalSafeArea?: number;
  readonly nativeInspectorWidth?: number;
  readonly nativeWorkspace?: boolean;
  readonly primarySidebarPreferredVisible: boolean;
  readonly auxiliaryPanePreferredVisible: boolean;
  readonly auxiliaryPaneRole?: WorkspaceAuxiliaryPaneRole;
  readonly auxiliaryPanePreferredWidth?: number;
}): WorkspacePaneLayout {
  const viewportWidth = Math.max(0, input.viewportWidth);
  const auxiliaryPaneRole = input.auxiliaryPaneRole ?? "supplementary";
  const preferredPrimarySidebarVisible =
    input.layout.usesSplitView && input.primarySidebarPreferredVisible;
  const preferredPrimarySidebarWidth =
    preferredPrimarySidebarVisible && !input.layout.primarySidebarOverlaysContent
      ? (input.layout.listPaneWidth ?? 0) + (input.layout.listPaneGap ?? 0)
      : 0;

  if (auxiliaryPaneRole === "inspector") {
    const fileInspector = deriveFileInspectorPaneLayout({
      layout: input.layout,
      viewportWidth,
      preferredWidth: input.auxiliaryPanePreferredWidth,
    });
    const auxiliaryPaneVisible = fileInspector.supported && input.auxiliaryPanePreferredVisible;
    const inspectorWidth = input.nativeWorkspace
      ? (input.nativeInspectorWidth ?? fileInspector.width)
      : fileInspector.width;
    const primarySidebarSuppressedByAuxiliary =
      preferredPrimarySidebarVisible &&
      !input.layout.primarySidebarOverlaysContent &&
      auxiliaryPaneVisible &&
      inspectorWidth !== null &&
      input.layout.listPaneWidth !== null &&
      viewportWidth -
        (input.nativeWorkspace ? (input.horizontalSafeArea ?? 0) : 0) -
        input.layout.listPaneWidth -
        (input.layout.listPaneGap ?? 0) -
        inspectorWidth <
        INSPECTOR_MIN_MAIN_WIDTH;
    const primarySidebarVisible =
      preferredPrimarySidebarVisible && !primarySidebarSuppressedByAuxiliary;
    const primarySidebarWidth = primarySidebarVisible ? preferredPrimarySidebarWidth : 0;

    return {
      primarySidebarVisible,
      primarySidebarWhenExpanded: input.primarySidebarPreferredVisible,
      primarySidebarSuppressedByAuxiliary,
      contentPaneWidth: Math.max(0, viewportWidth - primarySidebarWidth),
      supportsAuxiliaryPane: fileInspector.supported,
      auxiliaryPaneVisible,
      auxiliaryPaneWidth: fileInspector.width,
    };
  }

  const contentPaneWidth = Math.max(0, viewportWidth - preferredPrimarySidebarWidth);
  const supportsAuxiliaryPane =
    input.layout.usesSplitView && contentPaneWidth >= AUXILIARY_PANE_MIN_CONTENT_WIDTH;
  const auxiliaryPaneVisible = supportsAuxiliaryPane && input.auxiliaryPanePreferredVisible;
  const defaultAuxiliaryPaneWidth = clamp(
    Math.round(contentPaneWidth * 0.28),
    AUXILIARY_PANE_MIN_WIDTH,
    AUXILIARY_PANE_DEFAULT_MAX_WIDTH,
  );

  return {
    primarySidebarVisible: preferredPrimarySidebarVisible,
    primarySidebarWhenExpanded: input.primarySidebarPreferredVisible,
    primarySidebarSuppressedByAuxiliary: false,
    contentPaneWidth,
    supportsAuxiliaryPane,
    auxiliaryPaneVisible,
    auxiliaryPaneWidth: supportsAuxiliaryPane
      ? constrainAuxiliaryPaneWidth({
          preferredWidth: input.auxiliaryPanePreferredWidth ?? defaultAuxiliaryPaneWidth,
          viewportWidth: contentPaneWidth,
        })
      : null,
  };
}

export function nativeInspectorColumnWidth(input: {
  readonly viewportWidth: number;
  readonly horizontalSafeArea: number;
  readonly fraction: number;
}) {
  const maxWidth = Math.min(
    input.viewportWidth * 0.6,
    input.viewportWidth - input.horizontalSafeArea - INSPECTOR_MIN_MAIN_WIDTH,
  );
  return Math.max(260, Math.min(maxWidth, input.viewportWidth * input.fraction));
}

export function deriveFileInspectorPaneLayout(input: {
  readonly layout: Layout;
  readonly viewportWidth: number;
  readonly preferredWidth?: number;
}): FileInspectorPaneLayout {
  const viewportWidth = Math.max(0, input.viewportWidth);
  const supported =
    input.layout.usesSplitView && viewportWidth >= FILE_INSPECTOR_MIN_VIEWPORT_WIDTH;

  return {
    supported,
    width: supported
      ? constrainAuxiliaryPaneWidth({
          preferredWidth: input.preferredWidth ?? viewportWidth * 0.4,
          viewportWidth,
        })
      : null,
  };
}

/**
 * Sized against the whole workspace, like the iOS inspector: the sidebar steps aside when the
 * page would get too narrow, so the sidebar never caps how wide the inspector can grow.
 */
export function constrainAuxiliaryPaneWidth(input: {
  readonly preferredWidth: number;
  readonly viewportWidth: number;
}): number {
  const safePreferredWidth = Number.isFinite(input.preferredWidth)
    ? input.preferredWidth
    : AUXILIARY_PANE_MIN_WIDTH;
  const viewportWidth = Number.isFinite(input.viewportWidth) ? Math.max(0, input.viewportWidth) : 0;
  const maxWidth = Math.max(
    AUXILIARY_PANE_MIN_WIDTH,
    Math.min(viewportWidth * 0.6, viewportWidth - INSPECTOR_MIN_MAIN_WIDTH),
  );
  return clamp(Math.round(safePreferredWidth), AUXILIARY_PANE_MIN_WIDTH, maxWidth);
}

export function deriveCenteredContentHorizontalPadding(input: {
  readonly viewportWidth: number;
  readonly maxContentWidth: number | null;
  readonly minimumPadding: number;
}): number {
  const viewportWidth = Number.isFinite(input.viewportWidth) ? Math.max(0, input.viewportWidth) : 0;
  const minimumPadding = Number.isFinite(input.minimumPadding)
    ? Math.max(0, input.minimumPadding)
    : 0;

  if (
    input.maxContentWidth === null ||
    !Number.isFinite(input.maxContentWidth) ||
    input.maxContentWidth <= 0
  ) {
    return minimumPadding;
  }

  return minimumPadding + Math.max(0, (viewportWidth - input.maxContentWidth) / 2);
}
