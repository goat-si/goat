import { describe, expect, it } from "vitest";
import {
  FOLDABLE_MIN_PT,
  FOLDABLE_PANE_KEYS,
  lensTransitionMs,
  resolveFoldableLayout,
  terminalRenderTier,
} from "./foldableLayout.ts";

describe("foldable 2-pane", () => {
  it("starts at 769pt; narrower keeps the lens", () => {
    expect(FOLDABLE_MIN_PT).toBe(769);
    expect(resolveFoldableLayout({ widthPt: 768, hinge: null, terminalOpen: true })).toEqual({ mode: "lens" });
  });

  it("stays on the lens while no terminal is open", () => {
    expect(resolveFoldableLayout({ widthPt: 900, hinge: null, terminalOpen: false })).toEqual({ mode: "lens" });
  });

  it("snaps the split to a vertical hinge so no pane sits under it", () => {
    expect(resolveFoldableLayout({ widthPt: 884, hinge: { x: 438, width: 8 }, terminalOpen: true })).toEqual({
      mode: "two-pane",
      snapped: true,
      chat: { x: 0, width: 438 },
      terminal: { x: 446, width: 438 },
    });
  });

  it("splits by weight when there is no hinge, or the hinge would leave a pane under its minimum", () => {
    expect(resolveFoldableLayout({ widthPt: 1000, hinge: null, terminalOpen: true })).toEqual({
      mode: "two-pane", snapped: false, chat: { x: 0, width: 500 }, terminal: { x: 500, width: 500 },
    });
    expect(resolveFoldableLayout({ widthPt: 1000, hinge: { x: 100, width: 0 }, terminalOpen: true })).toMatchObject({ snapped: false });
  });

  it("keeps the same pane keys in every mode, so fold and unfold never remount a PTY view", () => {
    expect(FOLDABLE_PANE_KEYS).toEqual({ chat: "lens-chat", terminal: "lens-terminal" });
  });
});

describe("render tiers and reduced motion", () => {
  it("live when shown and focused, throttled when shown beside the focus, paused when hidden or backgrounded", () => {
    expect(terminalRenderTier({ visible: true, focused: true, appActive: true })).toBe("live");
    expect(terminalRenderTier({ visible: true, focused: false, appActive: true })).toBe("throttled");
    expect(terminalRenderTier({ visible: false, focused: true, appActive: true })).toBe("paused");
    expect(terminalRenderTier({ visible: true, focused: true, appActive: false })).toBe("paused");
  });

  it("drops lens transitions to 0ms under reduced motion", () => {
    expect(lensTransitionMs(true)).toBe(0);
    expect(lensTransitionMs(false)).toBeGreaterThan(0);
  });
});
