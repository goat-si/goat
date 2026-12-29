// Lifted from GOAT v1 apps/desktop/src/window/mainWindowPlacement.test.ts; @effect/vitest assert rewritten as node:assert,
// cases and values unchanged.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as DesktopAppSettings from "../settings/DesktopAppSettings.ts";
import { sanitizeDisplayWorkAreas } from "./linuxChromePolicy.ts";
import * as DesktopWindow from "./mainWindowPlacement.ts";

describe("main window placement", () => {
  it("restores bounds when the window fits within a display or spans contiguous displays", () => {
    const persistedBounds = { x: 2040, y: 80, width: 1320, height: 880 };
    const spanningHorizontalBounds = { x: 1400, y: 80, width: 1100, height: 780 };
    const spanningVerticalBounds = { x: 120, y: 760, width: 1100, height: 780 };
    const displays = [
      { x: 0, y: 0, width: 1920, height: 1080 },
      { x: 1920, y: 0, width: 2560, height: 1440 },
    ];
    const verticalDisplays = [
      { x: 0, y: 0, width: 1920, height: 1080 },
      { x: 0, y: 1080, width: 1920, height: 1080 },
    ];

    assert.deepEqual(
      DesktopWindow.resolveInitialMainWindowBounds(persistedBounds, displays),
      persistedBounds,
    );
    assert.deepEqual(
      DesktopWindow.resolveInitialMainWindowBounds(spanningHorizontalBounds, displays),
      spanningHorizontalBounds,
    );
    assert.deepEqual(
      DesktopWindow.resolveInitialMainWindowBounds(spanningVerticalBounds, verticalDisplays),
      spanningVerticalBounds,
    );
  });

  it("clamps bounds across a gap or dead space between displays while preserving size", () => {
    const spanningBounds = { x: 1400, y: 80, width: 1100, height: 780 };
    const gappedDisplays = [
      { x: 0, y: 0, width: 1920, height: 1080 },
      { x: 2120, y: 0, width: 1920, height: 1080 },
    ];
    assert.deepEqual(DesktopWindow.resolveInitialMainWindowBounds(spanningBounds, gappedDisplays), {
      x: 820,
      y: 80,
      width: 1100,
      height: 780,
    });

    const deadSpaceBounds = { x: 1400, y: 300, width: 1320, height: 900 };
    const staggeredDisplays = [
      { x: 0, y: 0, width: 1920, height: 1080 },
      { x: 1920, y: 0, width: 2560, height: 1440 },
    ];
    assert.deepEqual(
      DesktopWindow.resolveInitialMainWindowBounds(deadSpaceBounds, staggeredDisplays),
      { x: 1920, y: 300, width: 1320, height: 900 },
    );
  });

  it("preserves and clamps saved size when an external display is disconnected", () => {
    const primaryDisplay = { x: 0, y: 0, width: 1920, height: 1080 };

    assert.deepEqual(
      DesktopWindow.resolveInitialMainWindowBounds({ x: 2040, y: 80, width: 1320, height: 880 }, [
        primaryDisplay,
      ]),
      { x: 600, y: 80, width: 1320, height: 880 },
    );
    assert.deepEqual(
      DesktopWindow.resolveInitialMainWindowBounds({ x: 2040, y: 80, width: 2200, height: 1200 }, [
        primaryDisplay,
      ]),
      { x: 0, y: 0, width: 1920, height: 1080 },
    );
    assert.deepEqual(
      DesktopWindow.resolveInitialMainWindowBounds(
        { x: 2040, y: 80, width: 1320, height: 880 },
        [],
      ),
      DesktopAppSettings.DEFAULT_MAIN_WINDOW_SIZE,
    );
  });
});

it("fits first launch and recovery into scaled work areas, even below the usual minimum", () => {
  for (const [width, height] of [[1280, 680], [1366, 728], [1024, 536], [800, 432]] as const) {
    const area = { x: -width, y: 40, width, height };
    const size = { width: Math.min(1100, width), height };
    const first = DesktopWindow.resolveInitialMainWindowBounds(null, [area]);
    assert.deepEqual(first, { ...size, x: area.x + Math.floor((width - size.width) / 2), y: area.y });
    const saved = { x: -width, y: 0, width: 1100, height: 780 };
    assert.deepEqual(DesktopWindow.resolveInitialMainWindowBounds(saved, [area]), { ...area, ...size });
  }
});

it("preserves DIP coordinates under fractional HiDPI scaling and falls back when workArea is degenerate", () => {
  const areas = sanitizeDisplayWorkAreas([
    { workArea: { x: 0.4, y: 27.6, width: 1535.8, height: 836.2 }, bounds: { x: 0, y: 0, width: 1536, height: 864 }, scaleFactor: 1.25 },
    { workArea: { x: 0, y: 0, width: 0, height: 0 }, bounds: { x: 1536, y: 0, width: 1920, height: 1080 }, scaleFactor: 1.5 },
    { workArea: { x: Number.NaN, y: 0, width: 100, height: 100 }, bounds: { x: 0, y: 0, width: 0, height: 0 }, scaleFactor: 2 },
  ]);
  assert.deepEqual(areas, [
    { x: 0, y: 28, width: 1536, height: 836 },
    { x: 1536, y: 0, width: 1920, height: 1080 },
  ]);
});
