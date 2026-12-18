// The window's first colour, painted before the page loads: GOAT 2's own background, or the kept theme's when the
// page reported one (did-change-theme-color) in an earlier run and it fits the window's light or dark look.
import assert from "node:assert/strict";
import type * as Electron from "electron";
import { EventEmitter } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";

import {
  DEFAULT_DARK_WINDOW_BACKGROUND,
  DEFAULT_LIGHT_WINDOW_BACKGROUND,
  getInitialWindowBackgroundColor,
  getWindowTitleBarOptions,
  isDarkWindowBackground,
  macosWindowButtonPosition,
  normalizeWindowBackground,
  readWindowBackground,
  rememberWindowBackground,
  syncMacosWindowButtons,
  syncTitleBarOverlay,
  writeWindowBackground,
} from "./DesktopWindowAppearance.ts";

const folders: string[] = [];
function scratchFile(): string {
  const folder = mkdtempSync(join(tmpdir(), "goat2-window-background-"));
  folders.push(folder);
  return join(folder, "window-background.json");
}

afterEach(() => {
  for (const folder of folders.splice(0)) rmSync(folder, { recursive: true, force: true });
});

describe("getInitialWindowBackgroundColor", () => {
  it("paints GOAT 2's shell background (--goat2-bg) by default", () => {
    assert.equal(DEFAULT_DARK_WINDOW_BACKGROUND, "#0B0B0D");
    assert.equal(DEFAULT_LIGHT_WINDOW_BACKGROUND, "#F1F2F4");
    assert.equal(getInitialWindowBackgroundColor(true), "#0B0B0D");
    assert.equal(getInitialWindowBackgroundColor(false), "#F1F2F4");
    assert.equal(getInitialWindowBackgroundColor(true, null), "#0B0B0D");
  });

  it("paints the kept palette background while the OS look is the one it was kept under", () => {
    assert.equal(getInitialWindowBackgroundColor(true, { color: "#202631", dark: true }), "#202631");
    assert.equal(getInitialWindowBackgroundColor(false, { color: "#fdf6e3", dark: false }), "#fdf6e3");
  });

  it("falls back to the default when the OS look changed or the kept colour is malformed", () => {
    assert.equal(getInitialWindowBackgroundColor(false, { color: "#202631", dark: true }), "#F1F2F4");
    assert.equal(getInitialWindowBackgroundColor(true, { color: "#fdf6e3", dark: false }), "#0B0B0D");
    assert.equal(getInitialWindowBackgroundColor(true, { color: "red", dark: true }), "#0B0B0D");
    assert.equal(getInitialWindowBackgroundColor(true, { color: "#20263", dark: true }), "#0B0B0D");
  });
});

describe("normalizeWindowBackground", () => {
  it("keeps #rrggbb only", () => {
    assert.equal(normalizeWindowBackground("#AABBCC"), "#aabbcc");
    assert.equal(normalizeWindowBackground(" #202631 "), "#202631");
    for (const raw of [null, undefined, 42, "", "#abc", "#aabbccdd", "rgb(1, 2, 3)", "url(x)", "#gggggg"]) {
      assert.equal(normalizeWindowBackground(raw), null, String(raw));
    }
  });
});

describe("window-background.json", () => {
  it("round-trips the kept background", () => {
    const file = scratchFile();
    assert.equal(readWindowBackground(file), null);
    writeWindowBackground(file, { color: "#202631", dark: true });
    assert.deepEqual(readWindowBackground(file), { color: "#202631", dark: true });
    writeWindowBackground(file, { color: "#0e1117", dark: true });
    assert.deepEqual(readWindowBackground(file), { color: "#0e1117", dark: true });
  });

  it("reads a malformed or hostile file as nothing kept", () => {
    const file = scratchFile();
    for (const body of [
      "{not json",
      "[]",
      "null",
      JSON.stringify({ backgroundColor: "url(x)", dark: true }),
      JSON.stringify({ backgroundColor: 7, dark: true }),
      JSON.stringify({ backgroundColor: "#202631" }),
    ]) {
      writeFileSync(file, body);
      assert.equal(readWindowBackground(file), null, body);
    }
  });

  it("follows the page's theme colour and writes only when it changes", () => {
    const file = scratchFile();
    const contents = new EventEmitter();
    let dark = true;
    rememberWindowBackground(contents, file, () => dark);
    contents.emit("did-change-theme-color", {}, "#202631");
    assert.deepEqual(readWindowBackground(file), { color: "#202631", dark: true });
    writeFileSync(file, JSON.stringify({ backgroundColor: "#202631", dark: true, marker: 1 }));
    contents.emit("did-change-theme-color", {}, "#202631");
    assert.equal((JSON.parse(readFileSync(file, "utf8")) as { marker?: number }).marker, 1);
    dark = false;
    contents.emit("did-change-theme-color", {}, "#202631");
    assert.deepEqual(readWindowBackground(file), { color: "#202631", dark: false });
    // Electron reports null at every navigation or reload; a page that then crashes or starts in safe mode never sets
    // its colour again, and the next window must still get the kept one.
    contents.emit("did-change-theme-color", {}, null);
    contents.emit("did-change-theme-color", {}, "not a colour");
    assert.deepEqual(readWindowBackground(file), { color: "#202631", dark: false });
    // The default look reports its own background, which replaces the kept palette colour.
    contents.emit("did-change-theme-color", {}, "#0e1117");
    assert.deepEqual(readWindowBackground(file), { color: "#0e1117", dark: false });
  });
});

describe("isDarkWindowBackground & syncTitleBarOverlay", () => {
  it("classifies dark and light #rrggbb backgrounds via WCAG relative luminance", () => {
    assert.equal(isDarkWindowBackground("#0e1117"), true);
    assert.equal(isDarkWindowBackground("#202631"), true);
    assert.equal(isDarkWindowBackground("#f5f5f5"), false);
    assert.equal(isDarkWindowBackground("#fdf6e3"), false);
    assert.equal(isDarkWindowBackground(null), null);
    assert.equal(isDarkWindowBackground("not-a-color"), null);
  });

  it("syncs 40px titleBarOverlay symbolColor on Windows and Linux, ignores macOS and throwing/destroyed windows", () => {
    const calls: unknown[] = [];
    const fakeWin = {
      isDestroyed: () => false,
      setTitleBarOverlay: (overlay: unknown) => calls.push(overlay),
    } as unknown as import("electron").BrowserWindow;

    assert.equal(syncTitleBarOverlay(fakeWin, true, "win32"), true);
    assert.equal(syncTitleBarOverlay(fakeWin, false, "linux"), true);
    assert.equal(syncTitleBarOverlay(fakeWin, true, "darwin"), false);
    assert.deepEqual(calls, [
      { color: "#01000000", height: 40, symbolColor: "#f8fafc" },
      { color: "#01000000", height: 40, symbolColor: "#1f2937" },
    ]);

    const destroyed = {
      isDestroyed: () => true,
      setTitleBarOverlay: () => {
        throw new Error("should not be called");
      },
    } as unknown as import("electron").BrowserWindow;
    assert.equal(syncTitleBarOverlay(destroyed, true, "win32"), false);

    const throwing = {
      isDestroyed: () => false,
      setTitleBarOverlay: () => {
        throw new Error("Titlebar overlay is not enabled");
      },
    } as unknown as import("electron").BrowserWindow;
    assert.equal(syncTitleBarOverlay(throwing, true, "linux"), false);
  });
});

describe("macOS traffic lights in the zoomed top bar", () => {
  function fakeWindow(zoomFactor: number, fullScreen = false) {
    const positions: Array<{ x: number; y: number }> = [];
    const win = {
      isDestroyed: () => false,
      isFullScreen: () => fullScreen,
      setWindowButtonPosition: (position: { x: number; y: number }) => positions.push(position),
      webContents: { getZoomFactor: () => zoomFactor },
    };
    return { win: win as unknown as Electron.BrowserWindow, positions };
  }

  it("starts the buttons at x 16 and centres them in the 40 px top bar", () => {
    assert.deepEqual(getWindowTitleBarOptions(false, "darwin"), {
      titleBarStyle: "hiddenInset",
      trafficLightPosition: { x: 16, y: 13 },
    });
  });

  it("keeps x at 16 window points at every zoom and centres y in the zoomed bar", () => {
    for (const [zoom, y] of [[0.75, 8], [0.8, 9], [0.9, 11], [1, 13], [1.25, 18]] as const) {
      const { win, positions } = fakeWindow(zoom);
      syncMacosWindowButtons(win);
      assert.deepEqual(positions, [{ x: 16, y }], "zoom " + zoom);
    }
  });

  it("never asks for a y above the window's top edge at a very small zoom", () => {
    const { win, positions } = fakeWindow(0.25);
    syncMacosWindowButtons(win);
    assert.deepEqual(positions, [{ x: 16, y: 0 }]);
    assert.deepEqual(macosWindowButtonPosition(Number.NaN), { x: 16, y: 13 });
  });

  it("leaves the buttons alone in full screen, where macOS hides them", () => {
    const { win, positions } = fakeWindow(1, true);
    syncMacosWindowButtons(win);
    assert.deepEqual(positions, []);
  });
});

