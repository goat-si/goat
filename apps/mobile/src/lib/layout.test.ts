import { describe, expect, it } from "vite-plus/test";

import {
  ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
  ANDROID_FOLDABLE_SIDEBAR_MAX_WIDTH,
  ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH,
  ANDROID_LARGE_TABLET_MIN_WIDTH,
  ANDROID_SPLIT_LAYOUT_MIN_HEIGHT,
  ANDROID_SPLIT_LAYOUT_MIN_WIDTH,
  SPLIT_DETAIL_MIN_WIDTH,
  alignListPaneToHinge,
  deriveLayout,
  deriveThreadFeedInitialContentInset,
  deriveThreadArrangementSizing,
  deriveThreadWorkLogSizing,
  deriveWorkspacePaneLayout,
  isPrimarySidebarPinned,
} from "./layout";

describe("thread arrangement text sizing", () => {
  it("fits two title lines and section labels with combined app and system text scaling", () => {
    const sizing = deriveThreadArrangementSizing({ baseFontSize: 22, fontScale: 1.3 });
    expect(sizing.rowHeight).toBeGreaterThanOrEqual(2 * 32 * 1.3 + 10);
    expect(sizing.headerHeight).toBeGreaterThanOrEqual(26 * 1.3 + 24);
    expect(deriveThreadArrangementSizing({ baseFontSize: 16, fontScale: 1 })).toEqual({
      rowHeight: 56,
      headerHeight: 48,
    });
  });
});

describe("thread work-log text sizing", () => {
  it.each([
    { baseFontSize: 16, fontScale: 1.25, estimatedRowHeight: 28 },
    { baseFontSize: 22, fontScale: 2, estimatedRowHeight: 52 },
  ])(
    "measures accessibility text instead of locking it to the estimate: %j",
    ({ estimatedRowHeight, ...settings }) => {
      expect(deriveThreadWorkLogSizing(settings)).toMatchObject({
        estimatedRowHeight,
        fixedRowHeight: undefined,
      });
    },
  );

  it("invalidates native text measurements even when the minimum row height is unchanged", () => {
    const original = deriveThreadWorkLogSizing({ baseFontSize: 16, fontScale: 1 });
    for (const settings of [
      { baseFontSize: 16, fontScale: 1.1 },
      { baseFontSize: 17, fontScale: 1 },
    ]) {
      const resized = deriveThreadWorkLogSizing(settings);
      expect(resized.estimatedRowHeight).toBe(original.estimatedRowHeight);
      expect(resized.textSizeKey).not.toBe(original.textSizeKey);
    }
  });
});

describe("deriveThreadFeedInitialContentInset", () => {
  // regression: #5585 land the first thread open above the composer on Android
  it("does not double native iOS insets", () => {
    expect(
      deriveThreadFeedInitialContentInset({
        platform: "ios",
        usesNativeAutomaticInsets: true,
        bottomContentInset: 174,
      }),
    ).toBeUndefined();
  });
});

describe("native workspace sizing", () => {
  it.each([
    { width: 669, height: 951, hasHinge: true, nativeWorkspace: true, overlay: true },
    { width: 951, height: 669, hasHinge: true, nativeWorkspace: true, overlay: false },
    { width: 669, height: 951, hasHinge: false, nativeWorkspace: true, overlay: false },
    { width: 669, height: 951, hasHinge: true, nativeWorkspace: false, overlay: false },
  ])(
    "overlays only a native unfolded portrait Duo sidebar: %j",
    ({ overlay, nativeWorkspace, ...size }) => {
      const nativeMetrics = {
        ...size,
        horizontalSizeClass: "regular" as const,
        verticalBarEdge: "none" as const,
        safeArea: { top: 24, bottom: 20, left: 0, right: 0 },
        reservedRegions: [],
      };
      const layout = deriveLayout({ ...size, nativeMetrics, nativeWorkspace });
      expect(layout.primarySidebarOverlaysContent).toBe(overlay);
      if (overlay) expect(layout.listPaneWidth).toBe(300);
      for (const primarySidebarPreferredVisible of [true, false]) {
        expect(
          deriveWorkspacePaneLayout({
            layout,
            viewportWidth: size.width,
            primarySidebarPreferredVisible,
            auxiliaryPanePreferredVisible: false,
          }).contentPaneWidth,
        ).toBe(
          !overlay && primarySidebarPreferredVisible
            ? size.width - (layout.listPaneWidth ?? 0)
            : size.width,
        );
      }
    },
  );

  it("keeps the detail mounted in a narrow iPad window while UIKit still has two columns", () => {
    const nativeMetrics = {
      width: 715,
      height: 1013.5,
      hasHinge: false,
      horizontalSizeClass: "regular" as const,
      verticalBarEdge: "none" as const,
      safeArea: { top: 32, bottom: 20, left: 0, right: 0 },
      reservedRegions: [],
    };
    expect(deriveLayout({ ...nativeMetrics, nativeMetrics, nativeWorkspace: true })).toMatchObject({
      usesSplitView: true,
      listPaneWidth: 280,
    });
  });

  it.each([
    { width: 600, horizontalSizeClass: "regular" as const, split: true },
    { width: 599, horizontalSizeClass: "regular" as const, split: false },
    { width: 715, horizontalSizeClass: "compact" as const, split: false },
  ])("respects UIKit collapse and native column minimums: %j", ({ split, ...size }) => {
    const nativeMetrics = {
      ...size,
      height: 800,
      verticalBarEdge: "none" as const,
      safeArea: { top: 32, bottom: 20, left: 0, right: 0 },
      reservedRegions: [],
    };
    expect(
      deriveLayout({ ...nativeMetrics, nativeMetrics, nativeWorkspace: true }).usesSplitView,
    ).toBe(split);
  });
});

describe("isPrimarySidebarPinned", () => {
  // regression: #20406 sidebar toggle works on iPad and iPhone Duo
  it("keeps compact native roots pinned so search cannot hide the sidebar for a later split", () => {
    expect(
      isPrimarySidebarPinned({ pathname: "/", nativeWorkspace: true, usesSplitView: false }),
    ).toBe(true);
  });
});

describe("deriveWorkspacePaneLayout", () => {
  it("reserves the native safe area and inspector width before showing the sidebar", () => {
    const layout = deriveLayout({ width: 951, height: 669 });
    expect(
      deriveWorkspacePaneLayout({
        layout,
        viewportWidth: 951,
        horizontalSafeArea: 76,
        nativeWorkspace: true,
        nativeInspectorWidth: 280,
        primarySidebarPreferredVisible: true,
        auxiliaryPanePreferredVisible: true,
        auxiliaryPaneRole: "inspector",
      }),
    ).toMatchObject({ primarySidebarVisible: false, primarySidebarSuppressedByAuxiliary: true });
    expect(
      deriveWorkspacePaneLayout({
        layout,
        viewportWidth: 951,
        horizontalSafeArea: 0,
        nativeWorkspace: true,
        nativeInspectorWidth: 280,
        primarySidebarPreferredVisible: true,
        auxiliaryPanePreferredVisible: true,
        auxiliaryPaneRole: "inspector",
      }),
    ).toMatchObject({ primarySidebarVisible: true, primarySidebarSuppressedByAuxiliary: false });
  });
  it("lets UIKit keep the sidebar independent of the inspector in landscape", () => {
    const layout = deriveLayout({ width: 1_194, height: 834 });
    for (const primarySidebarPreferredVisible of [true, false]) {
      expect(
        deriveWorkspacePaneLayout({
          layout,
          viewportWidth: 1_194,
          nativeWorkspace: true,
          primarySidebarPreferredVisible,
          auxiliaryPanePreferredVisible: true,
          auxiliaryPaneRole: "inspector",
        }),
      ).toMatchObject({
        primarySidebarVisible: primarySidebarPreferredVisible,
        primarySidebarSuppressedByAuxiliary: false,
        auxiliaryPaneVisible: true,
      });
    }
  });

  it("sizes the Android inspector against the workspace and steps the sidebar aside for it", () => {
    const width = 1_210;
    const layout = deriveLayout({ width, height: 800 });
    const panes = (auxiliaryPanePreferredWidth?: number) =>
      deriveWorkspacePaneLayout({
        layout,
        viewportWidth: width,
        primarySidebarPreferredVisible: true,
        auxiliaryPanePreferredVisible: true,
        auxiliaryPaneRole: "inspector",
        auxiliaryPanePreferredWidth,
      });

    expect(panes()).toMatchObject({ auxiliaryPaneWidth: 484, primarySidebarVisible: true });
    expect(panes(10_000)).toMatchObject({
      auxiliaryPaneWidth: width * 0.6,
      primarySidebarVisible: false,
      primarySidebarSuppressedByAuxiliary: true,
    });
  });

  it("keeps an explicitly hidden thread sidebar hidden when the file inspector is visible", () => {
    const layout = deriveLayout({ width: 1_024, height: 1_366 });

    expect(
      deriveWorkspacePaneLayout({
        layout,
        viewportWidth: 1_024,
        primarySidebarPreferredVisible: false,
        auxiliaryPanePreferredVisible: true,
        auxiliaryPaneRole: "inspector",
      }),
    ).toMatchObject({
      primarySidebarVisible: false,
      primarySidebarSuppressedByAuxiliary: false,
      auxiliaryPaneVisible: true,
    });
  });
});

describe("alignListPaneToHinge", () => {
  const layout = deriveLayout({ width: 852, height: 880 });

  it("keeps the default split when either side of the hinge would be too narrow", () => {
    const narrowList = {
      layout,
      hinge: { x: 300, width: 0 },
      viewportWidth: 852,
      leadingWidth: 96,
    };
    const narrowDetail = {
      layout,
      hinge: { x: 600, width: 0 },
      viewportWidth: 852,
      leadingWidth: 0,
    };
    expect(alignListPaneToHinge(narrowList)).toBe(layout);
    expect(alignListPaneToHinge(narrowDetail)).toBe(layout);
  });

  it("aligns a centered Galaxy Z Fold4 hinge with the 52dp compact rail and 204dp foldable floor", () => {
    const fold4Layout = deriveLayout({
      width: 690,
      height: 829,
      platform: "android",
      leadingWidth: ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
    });
    expect(fold4Layout.usesSplitView).toBe(true);
    expect(fold4Layout.listPaneWidth).toBe(207);
    // Centered crease at 345dp with 52dp rail gives 293dp list and 345dp detail.
    expect(
      alignListPaneToHinge({
        layout: fold4Layout,
        hinge: { x: 345, width: 0 },
        viewportWidth: 690,
        leadingWidth: ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
        minSidebarWidth: ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH,
      }),
    ).toMatchObject({ listPaneWidth: 293, listPaneGap: 0 });
    // Even a narrower 640dp foldable with centered 320dp crease snaps under the 204dp foldable floor
    // (320 - 52 = 268dp >= 204dp) while the default 280dp tablet/iOS floor rejects it.
    const narrowFoldLayout = deriveLayout({
      width: 640,
      height: 800,
      platform: "android",
      leadingWidth: ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
    });
    expect(
      alignListPaneToHinge({
        layout: narrowFoldLayout,
        hinge: { x: 320, width: 0 },
        viewportWidth: 640,
        leadingWidth: ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
      }),
    ).toBe(narrowFoldLayout);
    expect(
      alignListPaneToHinge({
        layout: narrowFoldLayout,
        hinge: { x: 320, width: 0 },
        viewportWidth: 640,
        leadingWidth: ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
        minSidebarWidth: ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH,
      }),
    ).toMatchObject({ listPaneWidth: 268, listPaneGap: 0 });
  });

  it("keeps physical hinge alignment in root coordinates while enforcing left/right inset eligibility", () => {
    const foldLayout = deriveLayout({
      width: 690,
      height: 829,
      platform: "android",
      leadingWidth: ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
      horizontalSafeArea: 20,
    });
    // Left inset 20dp, physical hinge x=345, rail=52: listPaneWidth stays 345 - 52 = 293 so rail+list === 345.
    const leftInsetAligned = alignListPaneToHinge({
      layout: foldLayout,
      hinge: { x: 345, width: 0 },
      viewportWidth: 690,
      leadingWidth: ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
      leftInset: 20,
      rightInset: 0,
      minSidebarWidth: ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH,
    });
    expect(leftInsetAligned.listPaneWidth).toBe(293);
    expect(ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH + (leftInsetAligned.listPaneWidth ?? 0)).toBe(345);

    // Asymmetric right inset 30dp shrinks usable detail to 690 - 30 - 345 = 315 < 320 -> ineligible fallback.
    expect(
      alignListPaneToHinge({
        layout: foldLayout,
        hinge: { x: 345, width: 0 },
        viewportWidth: 690,
        leadingWidth: ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
        leftInset: 10,
        rightInset: 30,
        minSidebarWidth: ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH,
      }),
    ).toBe(foldLayout);
  });
});

describe("iPhone Duo & Android cutout coordinate parity", () => {
  it("sizes landscape iPhone Duo from usableWidth under the vertical bar and preserves division precedence", () => {
    const landscapeDuoMetrics = {
      width: 951,
      height: 669,
      hasHinge: true,
      horizontalSizeClass: "regular" as const,
      verticalBarEdge: "right" as const,
      safeArea: { top: 0, bottom: 20, left: 0, right: 84 },
      reservedRegions: [],
    };
    // usableWidth = 951 - 84 = 867 -> round(867 * 0.32) = 277 -> clamped to 280 (not raw 951 * 0.32 = 304).
    expect(
      deriveLayout({
        width: 951,
        height: 669,
        nativeMetrics: landscapeDuoMetrics,
        nativeWorkspace: true,
      }),
    ).toMatchObject({ usesSplitView: true, primarySidebarOverlaysContent: false, listPaneWidth: 280 });

    // A qualifying division region continues to take precedence on Duo.
    const withDivision = {
      ...landscapeDuoMetrics,
      reservedRegions: [{ kind: "division" as const, x: 312, y: 0, width: 12, height: 669 }],
    };
    expect(
      deriveLayout({
        width: 951,
        height: 669,
        nativeMetrics: withDivision,
        nativeWorkspace: true,
      }),
    ).toMatchObject({ usesSplitView: true, listPaneWidth: 312, listPaneGap: 12 });
  });

  it("accounts for Android display cutout horizontalSafeArea at the 840dp tablet boundary", () => {
    // 840dp raw minus 20dp cutout = 820dp usable -> stays compact foldable (204-212dp sidebar).
    const cutoutFoldable = deriveLayout({
      width: 840,
      height: 700,
      platform: "android",
      leadingWidth: ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH,
      horizontalSafeArea: 20,
    });
    expect(cutoutFoldable).toMatchObject({ usesSplitView: true, listPaneWidth: 212 });

    // 860dp raw minus 20dp cutout = 840dp usable -> crosses into large tablet (>= 280dp sidebar).
    const cutoutTablet = deriveLayout({
      width: 860,
      height: 700,
      platform: "android",
      leadingWidth: 72,
      horizontalSafeArea: 20,
    });
    expect(cutoutTablet).toMatchObject({ usesSplitView: true, listPaneWidth: 286 });
  });
});

describe("Android foldable split-view geometry (Z Fold4-Fold8 & One UI)", () => {
  it.each([
    { label: "cover screen", width: 344, height: 882, split: false },
    { label: "50/50 multi-window", width: 345, height: 829, split: false },
    { label: "599dp", width: 599, height: 829, split: false },
    { label: "600dp foldable floor", width: 600, height: 480, split: true, expectedList: 204 },
    { label: "600dp short height", width: 600, height: 479, split: false },
    { label: "640dp foldable", width: 640, height: 800, split: true, expectedList: 204 },
    { label: "zoomed Fold7/8", width: 670, height: 745, split: true, expectedList: 204 },
    { label: "unfolded Fold4/5", width: 690, height: 829, split: true, expectedList: 207 },
    { label: "unfolded Fold6", width: 707, height: 823, split: true, expectedList: 212 },
    { label: "unfolded Fold7/8", width: 749, height: 832, split: true, expectedList: 212 },
    { label: "landscape Fold4", width: 829, height: 690, split: true, expectedList: 212 },
    { label: "large tablet 840dp", width: 840, height: 1024, split: true, expectedList: 286 },
    { label: "large tablet 1024dp", width: 1024, height: 768, split: true, expectedList: 348 },
  ])(
    "derives slim foldable vs tablet proportions at $label ($width x $height)",
    ({ width, height, split, expectedList }) => {
      const compactFoldable = width < ANDROID_LARGE_TABLET_MIN_WIDTH;
      const leadingWidth = compactFoldable ? ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH : 72;
      const layout = deriveLayout({ width, height, platform: "android", leadingWidth });
      expect(layout.usesSplitView).toBe(split);
      if (split) {
        expect(width).toBeGreaterThanOrEqual(ANDROID_SPLIT_LAYOUT_MIN_WIDTH);
        expect(height).toBeGreaterThanOrEqual(ANDROID_SPLIT_LAYOUT_MIN_HEIGHT);
        expect(layout.listPaneWidth).toBe(expectedList);
        const listWidth = layout.listPaneWidth ?? 0;
        if (compactFoldable) {
          expect(listWidth).toBeGreaterThanOrEqual(ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH);
          expect(listWidth).toBeLessThanOrEqual(ANDROID_FOLDABLE_SIDEBAR_MAX_WIDTH);
        } else {
          expect(listWidth).toBeGreaterThanOrEqual(280);
        }
        expect(width - leadingWidth - listWidth).toBeGreaterThanOrEqual(SPLIT_DETAIL_MIN_WIDTH);
      }
    },
  );

  it("preserves iOS compact behavior at 690x829 without nativeMetrics", () => {
    expect(deriveLayout({ width: 690, height: 829 }).usesSplitView).toBe(false);
    expect(deriveLayout({ width: 690, height: 829, platform: "ios" }).usesSplitView).toBe(false);
  });
});
