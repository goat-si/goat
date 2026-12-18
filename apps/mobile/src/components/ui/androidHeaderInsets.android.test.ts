import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  useWindowDimensions: () => ({ width: 915, height: 412, fontScale: 1 }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));

import { resolveHorizontalSafeAreaPadding } from "./androidHeaderInsets.android";

describe("resolveHorizontalSafeAreaPadding", () => {
  it("pads both edges for full-width landscape headers overlapping left and right cutouts", () => {
    expect(
      resolveHorizontalSafeAreaPadding({
        x: 0,
        width: 915,
        windowWidth: 915,
        insetLeft: 44,
        insetRight: 24,
      }),
    ).toEqual({ left: 44, right: 24 });
  });

  it("pads only the outer right edge for a split-view detail pane starting past the left cutout", () => {
    expect(
      resolveHorizontalSafeAreaPadding({
        x: 332,
        width: 583,
        windowWidth: 915,
        insetLeft: 44,
        insetRight: 36,
      }),
    ).toEqual({ left: 0, right: 36 });
  });

  it("pads only the overlapping portion of a left sidebar beside a navigation rail", () => {
    expect(
      resolveHorizontalSafeAreaPadding({
        x: 52,
        width: 260,
        windowWidth: 915,
        insetLeft: 44,
        insetRight: 36,
      }),
    ).toEqual({ left: 0, right: 0 });
    expect(
      resolveHorizontalSafeAreaPadding({
        x: 20,
        width: 260,
        windowWidth: 915,
        insetLeft: 44,
        insetRight: 36,
      }),
    ).toEqual({ left: 24, right: 0 });
  });

  it("returns zero padding for centered sheets that stay inside the safe horizontal band", () => {
    expect(
      resolveHorizontalSafeAreaPadding({
        x: 120,
        width: 600,
        windowWidth: 840,
        insetLeft: 44,
        insetRight: 44,
      }),
    ).toEqual({ left: 0, right: 0 });
  });
});
