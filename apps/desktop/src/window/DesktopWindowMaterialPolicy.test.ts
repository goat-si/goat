import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  DEFAULT_DARK_WINDOW_BACKGROUND,
  DEFAULT_LIGHT_WINDOW_BACKGROUND,
} from "./DesktopWindowAppearance.ts";
import {
  createDesktopWindowMaterialController,
  DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE,
  prepareMainWindowMaterial,
  resolveDesktopWindowMaterial,
  type DesktopWindowMaterialResolveInput,
  type DesktopWindowMaterialState,
  type DesktopWindowMaterialWindowLike,
} from "./DesktopWindowMaterialPolicy.ts";

class FakeMaterialWindow implements DesktopWindowMaterialWindowLike {
  destroyed = false;
  throwOnVibrancy = false;
  throwOnBackgroundMaterial = false;
  readonly backgrounds: string[] = [];
  readonly vibrancies: Array<unknown> = [];
  readonly backgroundMaterials: Array<string> = [];
  readonly overlays: Array<unknown> = [];

  isDestroyed(): boolean {
    return this.destroyed;
  }
  setBackgroundColor(backgroundColor: string): void {
    this.backgrounds.push(backgroundColor);
  }
  setVibrancy(type: unknown): void {
    if (this.throwOnVibrancy && type !== null) {
      throw new Error("vibrancy failed");
    }
    this.vibrancies.push(type);
  }
  setBackgroundMaterial(material: "auto" | "none" | "mica" | "acrylic" | "tabbed"): void {
    if (this.throwOnBackgroundMaterial && material !== "none") {
      throw new Error("mica failed");
    }
    this.backgroundMaterials.push(material);
  }
  setTitleBarOverlay(options: unknown): void {
    this.overlays.push(options);
  }
}

describe("DesktopWindowMaterialPolicy", () => {
  const mac = { supported: true, material: "macos-glass" } as const;
  const windows = { supported: true, material: "windows-mica" } as const;
  const glass = { desktopSystemMaterialEnabled: true, appearancePreset: "liquid-glass", glassOpacity: 80 } as const;

  it("blocks glass in safe mode, for accessibility and until the window is ready", () => {
    const preference = { ...glass, desktopSystemMaterialEnabled: false };
    const resolve = (overrides: Partial<DesktopWindowMaterialResolveInput>) =>
      resolveDesktopWindowMaterial({
        capability: mac, preference, safeMode: false, reducedTransparency: false, highContrast: false,
        restartRequired: false, revealed: true, fullscreen: false, ...overrides,
      });
    assert.deepEqual(resolve({}), { applied: "macos-glass", reason: "active", allowCssBackdropBlur: false });
    for (const [overrides, reason] of [
      [{ preference: DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE }, "off"],
      [{ safeMode: true }, "off"],
      [{ reducedTransparency: true }, "accessibility"],
      [{ highContrast: true }, "accessibility"],
      [{ preference: { ...preference, glassOpacity: 100 } }, "opaque"],
      [{ restartRequired: true }, "restart"],
      [{ revealed: false }, "unrevealed"],
      [{ fullscreen: true }, "fullscreen"],
    ] as const) {
      assert.deepEqual(resolve(overrides), { applied: "none", reason, allowCssBackdropBlur: false });
    }
  });

  it("manages per-window lifecycle transitions and safely reverts to solid #0B0B0D / #F1F2F4 on fallback or failure", () => {
    const win = new FakeMaterialWindow();
    const published: DesktopWindowMaterialState[] = [];
    const controller = createDesktopWindowMaterialController({
      win,
      platform: "darwin",
      capability: mac,
      safeMode: false,
      initialShouldUseDarkColors: true,
      initialRevealed: false,
    });
    const unsubscribe = controller.subscribe((next) => published.push(next));

    // Opaque by default even after reveal
    assert.equal(controller.getState().applied, "none");
    assert.equal(controller.isTranslucentActive(), false);
    controller.setRevealed(true);
    assert.equal(controller.getState().applied, "none");

    // Explicit opt-in activates macOS vibrancy
    controller.setPreference(glass);
    assert.equal(controller.getState().applied, "macos-glass");
    assert.equal(controller.getState().reason, "active");
    assert.equal(controller.getState().allowCssBackdropBlur, false);
    assert.equal(controller.isTranslucentActive(), true);
    assert.deepEqual(win.vibrancies, ["under-window"]);
    assert.deepEqual(win.backgrounds, ["#00000000"]);

    // Fullscreen reverts to solid #0B0B0D and clears vibrancy
    controller.setFullscreen(true);
    assert.equal(controller.getState().applied, "none");
    assert.equal(controller.getState().reason, "fullscreen");
    assert.equal(controller.isTranslucentActive(), false);
    assert.equal(win.vibrancies.at(-1), null);
    assert.equal(win.backgrounds.at(-1), DEFAULT_DARK_WINDOW_BACKGROUND);

    // Leaving fullscreen re-applies; reduced transparency reverts to solid #F1F2F4 when OS switches to light
    controller.setFullscreen(false);
    assert.equal(controller.getState().applied, "macos-glass");
    controller.setAccessibility({
      reducedTransparency: true,
      highContrast: false,
      shouldUseDarkColors: false,
    });
    assert.equal(controller.getState().applied, "none");
    assert.equal(controller.getState().reason, "accessibility");
    assert.equal(win.backgrounds.at(-1), DEFAULT_LIGHT_WINDOW_BACKGROUND);

    // Native API throw falls back to solid background and reports native-failed
    win.throwOnVibrancy = true;
    controller.setAccessibility({
      reducedTransparency: false,
      highContrast: false,
      shouldUseDarkColors: true,
    });
    assert.equal(controller.getState().applied, "none");
    assert.equal(controller.getState().reason, "native-failed");
    assert.equal(win.backgrounds.at(-1), DEFAULT_DARK_WINDOW_BACKGROUND);

    assert.ok(published.length >= 4);
    unsubscribe();
  });

  it("restores Windows titleBarOverlay contrast when Mica fails or deactivates", () => {
    const win = new FakeMaterialWindow();
    const controller = createDesktopWindowMaterialController({
      win,
      platform: "win32",
      capability: windows,
      safeMode: false,
      initialShouldUseDarkColors: true,
      initialRevealed: true,
    });

    controller.setPreference({ ...glass, appearancePreset: "default" });
    assert.equal(controller.getState().applied, "windows-mica");
    assert.equal(controller.isTranslucentActive(), false);
    assert.deepEqual(win.backgroundMaterials, ["mica"]);

    // Opting back out clears Mica, restores solid #0B0B0D, and syncs WCO dark overlay
    controller.setPreference(DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE);
    assert.equal(controller.getState().applied, "none");
    assert.equal(win.backgroundMaterials.at(-1), "none");
    assert.equal(win.backgrounds.at(-1), DEFAULT_DARK_WINDOW_BACKGROUND);
    assert.deepEqual(win.overlays.at(-1), { color: "#01000000", height: 40, symbolColor: "#f8fafc" });

    // Throwing Mica falls back safely with native-failed
    win.throwOnBackgroundMaterial = true;
    controller.setPreference(glass);
    assert.equal(controller.getState().applied, "none");
    assert.equal(controller.getState().reason, "native-failed");
    assert.equal(win.backgrounds.at(-1), DEFAULT_DARK_WINDOW_BACKGROUND);
  });

  it("reads nativeTheme.prefersReducedTransparency cross-platform and survives throwing getUserDefault", () => {
    const themeListeners: Array<() => void> = [];
    const nativeThemeState = {
      shouldUseDarkColors: true,
      shouldUseHighContrastColors: false,
      prefersReducedTransparency: true,
      on(_event: "updated", listener: () => void) {
        themeListeners.push(listener);
      },
      removeListener(_event: "updated", listener: () => void) {
        const idx = themeListeners.indexOf(listener);
        if (idx >= 0) themeListeners.splice(idx, 1);
      },
    };
    const throwingPrefs = {
      getUserDefault: () => {
        throw new Error("getUserDefault unavailable");
      },
    };
    const prepared = prepareMainWindowMaterial({
      platform: "darwin",
      browserWindowProto: { setVibrancy: () => undefined },
      getSystemVersion: () => "15.2.0",
      nativeTheme: nativeThemeState,
      systemPreferences: throwingPrefs,
      keptBackground: null,
      safeMode: false,
    });
    assert.deepEqual(prepared.constructorOptions, { backgroundColor: DEFAULT_DARK_WINDOW_BACKGROUND });

    const win = new FakeMaterialWindow();
    const winListeners = new Map<string, Array<() => void>>();
    const attached = prepared.attach(
      Object.assign(win, {
        on(event: "enter-full-screen" | "leave-full-screen", listener: () => void) {
          winListeners.set(event, [...(winListeners.get(event) ?? []), listener]);
        },
        once(event: "ready-to-show" | "closed", listener: () => void) {
          winListeners.set(event, [...(winListeners.get(event) ?? []), listener]);
        },
        webContents: {
          on() {
            return undefined;
          },
        },
      }),
    );
    // Reveal and opt in while prefersReducedTransparency is true -> stays blocked with accessibility
    for (const fn of winListeners.get("ready-to-show") ?? []) fn();
    attached.setPreference(glass);
    assert.equal(attached.getState().applied, "none");
    assert.equal(attached.getState().reason, "accessibility");
    assert.equal(attached.getState().reducedTransparency, true);

    // Clearing prefersReducedTransparency via nativeTheme updated activates vibrancy
    nativeThemeState.prefersReducedTransparency = false;
    for (const fn of [...themeListeners]) fn();
    assert.equal(attached.getState().applied, "macos-glass");
    assert.equal(attached.getState().reason, "active");

    // Closing removes the nativeTheme listener
    for (const fn of winListeners.get("closed") ?? []) fn();
    assert.equal(themeListeners.length, 0);
  });
});
