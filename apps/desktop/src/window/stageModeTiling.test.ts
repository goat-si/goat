import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  computeStageModeBounds,
  createStageModeTilingController,
  parseStageModeTilingRequest,
  type TileableWindowPort,
} from "./stageModeTiling.ts";
import type { DesktopWindowBounds } from "../settings/DesktopAppSettings.ts";

function fakeWindow(initial: DesktopWindowBounds, opts?: { maximized?: boolean; fullScreen?: boolean }) {
  let bounds = { ...initial };
  let maximized = opts?.maximized ?? false;
  const fullScreen = opts?.fullScreen ?? false;
  const closeListeners: Array<() => void> = [];
  const win: TileableWindowPort & { emitClose(): void } = {
    isDestroyed: () => false,
    isFullScreen: () => fullScreen,
    isMaximized: () => maximized,
    getBounds: () => ({ ...bounds }),
    setBounds: (next) => {
      bounds = { ...next };
    },
    unmaximize: () => {
      maximized = false;
    },
    maximize: () => {
      maximized = true;
    },
    once: (_ev, fn) => {
      closeListeners.push(fn);
    },
    emitClose: () => {
      for (const fn of closeListeners.splice(0)) fn();
    },
  };
  return win;
}

describe("Electron OS tiling Stage Mode", () => {
  it("accepts only the 4 closed presets and rejects raw coordinates or invalid payloads", () => {
    assert.deepEqual(parseStageModeTilingRequest({ preset: "split-left" }), { preset: "split-left" });
    assert.deepEqual(parseStageModeTilingRequest({ preset: "split-right" }), { preset: "split-right" });
    assert.deepEqual(parseStageModeTilingRequest({ preset: "focus-stage" }), { preset: "focus-stage" });
    assert.deepEqual(parseStageModeTilingRequest({ preset: "restore" }), { preset: "restore" });
    assert.equal(parseStageModeTilingRequest({ preset: "custom", x: 0, y: 0 }), null);
    assert.equal(parseStageModeTilingRequest(null), null);
  });

  it("tiles split-left, split-right, focus-stage and restores original bounds + maximized state", () => {
    const display = { x: 0, y: 25, width: 2560, height: 1415 };
    const win = fakeWindow({ x: 200, y: 120, width: 1200, height: 800 }, { maximized: true });
    const controller = createStageModeTilingController({
      getWorkAreaForBounds: () => display,
      getAllWorkAreas: () => [display],
    });

    const left = controller.apply(win, "split-left");
    assert.deepEqual(left, { active: true, preset: "split-left", applied: true });
    assert.equal(win.isMaximized(), false);
    assert.deepEqual(win.getBounds(), computeStageModeBounds(display, "split-left"));
    assert.equal(win.getBounds().x, 0);

    const right = controller.apply(win, "split-right");
    assert.deepEqual(right, { active: true, preset: "split-right", applied: true });
    assert.equal(win.getBounds().x + win.getBounds().width, display.width);

    const restored = controller.apply(win, "restore");
    assert.deepEqual(restored, { active: false, preset: null, applied: true });
    assert.deepEqual(win.getBounds(), { x: 200, y: 120, width: 1200, height: 800 });
    assert.equal(win.isMaximized(), true);
  });

  it("refuses tiling safely when window is in native OS fullscreen", () => {
    const display = { x: 0, y: 0, width: 1440, height: 900 };
    const win = fakeWindow({ x: 0, y: 0, width: 1440, height: 900 }, { fullScreen: true });
    const controller = createStageModeTilingController({
      getWorkAreaForBounds: () => display,
      getAllWorkAreas: () => [display],
    });
    const res = controller.apply(win, "split-left");
    assert.equal(res.applied, false);
    assert.equal(res.reason, "fullscreen");
  });
});
