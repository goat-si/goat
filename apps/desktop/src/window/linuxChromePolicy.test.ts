// Cross-OS unit tests for Linux Wayland/X11 chrome policy, HiDPI DIP work areas, and live surface sync.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  applyNonMacMenuBarPolicy,
  resolvePopoutWindowChromeOptions,
  sanitizeDisplayWorkAreas,
  syncWindowSurfaceAppearance,
} from "./linuxChromePolicy.ts";

describe("applyNonMacMenuBarPolicy", () => {
  it("hides native menu bar with autoHideMenuBar on win32 and linux, and leaves darwin untouched", () => {
    const calls: string[] = [];
    const win = {
      isDestroyed: () => false,
      setAutoHideMenuBar: (value: boolean) => calls.push(`autoHide:${String(value)}`),
      setMenuBarVisibility: (value: boolean) => calls.push(`visible:${String(value)}`),
    };
    applyNonMacMenuBarPolicy(win, "darwin");
    assert.deepEqual(calls, []);

    applyNonMacMenuBarPolicy(win, "win32");
    applyNonMacMenuBarPolicy(win, "linux");
    assert.deepEqual(calls, ["autoHide:true", "visible:false", "autoHide:true", "visible:false"]);

    const destroyed = { ...win, isDestroyed: () => true };
    applyNonMacMenuBarPolicy(destroyed, "linux");
    assert.equal(calls.length, 4);
  });
});

describe("resolvePopoutWindowChromeOptions", () => {
  it("keeps macOS hiddenInset traffic lights and Windows WCO titleBarOverlay", () => {
    const mac = resolvePopoutWindowChromeOptions({ platform: "darwin", env: {}, shouldUseDarkColors: true });
    assert.equal(mac.titleBarStyle, "hiddenInset");
    assert.ok(mac.trafficLightPosition);

    const win = resolvePopoutWindowChromeOptions({ platform: "win32", env: {}, shouldUseDarkColors: false });
    assert.equal(win.titleBarStyle, "hidden");
    assert.equal(typeof win.titleBarOverlay, "object");
  });

  it("uses WCO titleBarOverlay on GNOME/KDE Wayland & X11, and falls back to native frame on tiling WMs or opt-out env", () => {
    const gnomeWayland = resolvePopoutWindowChromeOptions({
      platform: "linux",
      env: { XDG_SESSION_TYPE: "wayland", WAYLAND_DISPLAY: "wayland-0", XDG_CURRENT_DESKTOP: "GNOME" },
      shouldUseDarkColors: true,
    });
    assert.equal(gnomeWayland.titleBarStyle, "hidden");
    assert.equal(typeof gnomeWayland.titleBarOverlay, "object");

    const kdeX11WithStaleWayland = resolvePopoutWindowChromeOptions({
      platform: "linux",
      env: { XDG_SESSION_TYPE: "x11", WAYLAND_DISPLAY: "wayland-0", DISPLAY: ":0", XDG_CURRENT_DESKTOP: "KDE" },
      shouldUseDarkColors: false,
    });
    assert.equal(kdeX11WithStaleWayland.titleBarStyle, "hidden");

    for (const env of [
      { GOAT2_LINUX_NATIVE_FRAME: "1", XDG_CURRENT_DESKTOP: "GNOME" },
      { XDG_CURRENT_DESKTOP: "Hyprland", HYPRLAND_INSTANCE_SIGNATURE: "abc" },
      { XDG_CURRENT_DESKTOP: "sway", SWAYSOCK: "/run/user/1000/sway.sock" },
      { DESKTOP_SESSION: "i3", I3SOCK: "/run/user/1000/i3.sock" },
    ]) {
      const fallback = resolvePopoutWindowChromeOptions({ platform: "linux", env, shouldUseDarkColors: true });
      assert.deepEqual(fallback, {}, JSON.stringify(env));
    }
  });
});

describe("syncWindowSurfaceAppearance", () => {
  it("syncs window backgroundColor and non-macOS titleBarOverlay symbolColor without overwriting color/height", () => {
    const bg: string[] = [];
    const overlays: Array<Record<string, unknown>> = [];
    const win = {
      isDestroyed: () => false,
      setBackgroundColor: (color: string) => bg.push(color),
      setTitleBarOverlay: (opts: Record<string, unknown>) => overlays.push(opts),
    };

    assert.equal(syncWindowSurfaceAppearance(win, "#0d0f12", "win32"), true);
    assert.equal(syncWindowSurfaceAppearance(win, "#ffffff", "linux"), true);
    assert.equal(syncWindowSurfaceAppearance(win, "#0d0f12", "darwin"), true);
    assert.equal(syncWindowSurfaceAppearance(win, null, "linux"), false);
    assert.equal(syncWindowSurfaceAppearance(win, "not-a-hex", "linux"), false);

    assert.deepEqual(bg, ["#0d0f12", "#ffffff", "#0d0f12"]);
    assert.deepEqual(overlays, [{ symbolColor: "#f8fafc" }, { symbolColor: "#1f2937" }]);
  });

  it("ignores setTitleBarOverlay throws on Linux native-frame windows while still updating backgroundColor", () => {
    const bg: string[] = [];
    const win = {
      isDestroyed: () => false,
      setBackgroundColor: (color: string) => bg.push(color),
      setTitleBarOverlay: () => {
        throw new Error("overlay not enabled");
      },
    };
    assert.equal(syncWindowSurfaceAppearance(win, "#0d0f12", "linux"), true);
    assert.deepEqual(bg, ["#0d0f12"]);
  });
});

describe("sanitizeDisplayWorkAreas", () => {
  it("preserves DIP coordinates under fractional HiDPI scaling and falls back to bounds when workArea is degenerate", () => {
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
});
