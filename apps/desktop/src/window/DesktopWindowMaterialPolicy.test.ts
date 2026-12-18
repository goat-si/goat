import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  DEFAULT_DARK_WINDOW_BACKGROUND,
  DEFAULT_LIGHT_WINDOW_BACKGROUND,
} from "./DesktopWindowAppearance.ts";
import {
  createDesktopWindowMaterialController,
  DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE,
  getWindowMaterialConstructorOptions,
  isDesktopWindowMaterialRequested,
  prepareMainWindowMaterial,
  probeDesktopWindowMaterialCapability,
  probeRuntimeWindowMaterialCapability,
  resolveDesktopWindowMaterial,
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

describe("DesktopWindowMaterialPolicy (Recessed Precision opaque default + gated opt-in)", () => {
  it("defaults to 100% opaque with liquid-glass OFF and solid #0B0B0D / #F1F2F4 backgrounds", () => {
    assert.equal(DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE.desktopSystemMaterialEnabled, false);
    assert.equal(DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE.appearancePreset, "default");
    assert.equal(isDesktopWindowMaterialRequested(DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE), false);

    const macCap = probeDesktopWindowMaterialCapability({
      platform: "darwin",
      macOSMajor: 15,
      windowsBuild: null,
      hasVibrancyApi: true,
      hasBackgroundMaterialApi: false,
    });
    assert.deepEqual(macCap, { supported: true, material: "macos-glass" });

    const defaultResolution = resolveDesktopWindowMaterial({
      capability: macCap,
      preference: DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE,
      safeMode: false,
      reducedTransparency: false,
      highContrast: false,
      restartRequired: false,
      revealed: true,
      fullscreen: false,
    });
    assert.deepEqual(defaultResolution, {
      applied: "none",
      reason: "off",
      allowCssBackdropBlur: false,
    });

    const darkOpts = getWindowMaterialConstructorOptions({
      shouldUseDarkColors: true,
      keptBackground: null,
      capability: macCap,
      preference: DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE,
      safeMode: false,
      reducedTransparency: false,
      highContrast: false,
    });
    assert.deepEqual(darkOpts, { backgroundColor: DEFAULT_DARK_WINDOW_BACKGROUND });
    assert.equal("vibrancy" in darkOpts, false);
    assert.equal("backgroundMaterial" in darkOpts, false);

    const lightOpts = getWindowMaterialConstructorOptions({
      shouldUseDarkColors: false,
      keptBackground: null,
      capability: macCap,
      preference: DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE,
      safeMode: false,
      reducedTransparency: false,
      highContrast: false,
    });
    assert.deepEqual(lightOpts, { backgroundColor: DEFAULT_LIGHT_WINDOW_BACKGROUND });
  });

  it("gates macOS vibrancy and Windows Mica strictly on OS version + API capability", () => {
    // macOS supported on Sonoma (14+) with setVibrancy
    assert.deepEqual(
      probeDesktopWindowMaterialCapability({
        platform: "darwin",
        macOSMajor: 14,
        windowsBuild: null,
        hasVibrancyApi: true,
        hasBackgroundMaterialApi: false,
      }),
      { supported: true, material: "macos-glass" },
    );
    assert.deepEqual(
      probeDesktopWindowMaterialCapability({
        platform: "darwin",
        macOSMajor: 13,
        windowsBuild: null,
        hasVibrancyApi: true,
        hasBackgroundMaterialApi: false,
      }),
      { supported: false, reason: "os-version" },
    );
    assert.deepEqual(
      probeDesktopWindowMaterialCapability({
        platform: "darwin",
        macOSMajor: 15,
        windowsBuild: null,
        hasVibrancyApi: false,
        hasBackgroundMaterialApi: false,
      }),
      { supported: false, reason: "api-unavailable" },
    );

    // Windows supported on Win11 22H2+ (build >= 22621) with setBackgroundMaterial
    assert.deepEqual(
      probeDesktopWindowMaterialCapability({
        platform: "win32",
        macOSMajor: null,
        windowsBuild: 22621,
        hasVibrancyApi: false,
        hasBackgroundMaterialApi: true,
      }),
      { supported: true, material: "windows-mica" },
    );
    assert.deepEqual(
      probeDesktopWindowMaterialCapability({
        platform: "win32",
        macOSMajor: null,
        windowsBuild: 19045,
        hasVibrancyApi: false,
        hasBackgroundMaterialApi: true,
      }),
      { supported: false, reason: "os-version" },
    );
    assert.deepEqual(
      probeDesktopWindowMaterialCapability({
        platform: "win32",
        macOSMajor: null,
        windowsBuild: 26100,
        hasVibrancyApi: false,
        hasBackgroundMaterialApi: false,
      }),
      { supported: false, reason: "api-unavailable" },
    );

    // Linux and other platforms are unconditionally refused (unsupported-platform guard)
    assert.deepEqual(
      probeDesktopWindowMaterialCapability({
        platform: "linux",
        macOSMajor: null,
        windowsBuild: null,
        hasVibrancyApi: true,
        hasBackgroundMaterialApi: true,
      }),
      { supported: false, reason: "platform" },
    );

    // Runtime probe helper handles darwin/win32/linux cleanly
    assert.deepEqual(
      probeRuntimeWindowMaterialCapability({
        platform: "win32",
        browserWindowProto: { setBackgroundMaterial: () => undefined },
        release: "10.0.22631",
      }),
      { supported: true, material: "windows-mica" },
    );
    assert.deepEqual(
      probeRuntimeWindowMaterialCapability({
        platform: "darwin",
        browserWindowProto: { setVibrancy: () => undefined },
        getSystemVersion: () => "15.2.0",
      }),
      { supported: true, material: "macos-glass" },
    );
    assert.deepEqual(
      probeRuntimeWindowMaterialCapability({
        platform: "linux",
        browserWindowProto: {},
      }),
      { supported: false, reason: "platform" },
    );
  });

  it("enforces zero stacked blur and strict precedence across opt-in, safe-mode, accessibility, opacity, and lifecycle", () => {
    const macCap = { supported: true, material: "macos-glass" } as const;
    const optedIn = {
      desktopSystemMaterialEnabled: false,
      appearancePreset: "liquid-glass" as const,
      glassOpacity: 80,
    };
    assert.equal(isDesktopWindowMaterialRequested(optedIn), true);

    const active = resolveDesktopWindowMaterial({
      capability: macCap,
      preference: optedIn,
      safeMode: false,
      reducedTransparency: false,
      highContrast: false,
      restartRequired: false,
      revealed: true,
      fullscreen: false,
    });
    assert.deepEqual(active, { applied: "macos-glass", reason: "active", allowCssBackdropBlur: false });

    // Safe mode overrides opt-in
    assert.equal(
      resolveDesktopWindowMaterial({
        capability: macCap,
        preference: optedIn,
        safeMode: true,
        reducedTransparency: false,
        highContrast: false,
        restartRequired: false,
        revealed: true,
        fullscreen: false,
      }).reason,
      "off",
    );

    // Accessibility (reducedTransparency or highContrast) blocks translucency
    assert.equal(
      resolveDesktopWindowMaterial({
        capability: macCap,
        preference: optedIn,
        safeMode: false,
        reducedTransparency: true,
        highContrast: false,
        restartRequired: false,
        revealed: true,
        fullscreen: false,
      }).reason,
      "accessibility",
    );
    assert.equal(
      resolveDesktopWindowMaterial({
        capability: macCap,
        preference: optedIn,
        safeMode: false,
        reducedTransparency: false,
        highContrast: true,
        restartRequired: false,
        revealed: true,
        fullscreen: false,
      }).reason,
      "accessibility",
    );

    // 100% opacity, restart, unrevealed, and fullscreen all fall back to opaque
    const fallbackCases: ReadonlyArray<
      readonly [
        Partial<Parameters<typeof resolveDesktopWindowMaterial>[0]>,
        "opaque" | "restart" | "unrevealed" | "fullscreen",
      ]
    > = [
      [{ preference: { ...optedIn, glassOpacity: 100 } }, "opaque"],
      [{ restartRequired: true }, "restart"],
      [{ revealed: false }, "unrevealed"],
      [{ fullscreen: true }, "fullscreen"],
    ];
    for (const [overrides, expectedReason] of fallbackCases) {
      const res = resolveDesktopWindowMaterial({
        capability: macCap,
        preference: optedIn,
        safeMode: false,
        reducedTransparency: false,
        highContrast: false,
        restartRequired: false,
        revealed: true,
        fullscreen: false,
        ...overrides,
      });
      assert.equal(res.applied, "none");
      assert.equal(res.reason, expectedReason);
      assert.equal(res.allowCssBackdropBlur, false);
    }

    // Constructor options attach vibrancy on macOS opt-in and Mica on Windows opt-in, never on Linux
    assert.deepEqual(
      getWindowMaterialConstructorOptions({
        shouldUseDarkColors: true,
        keptBackground: null,
        capability: macCap,
        preference: optedIn,
        safeMode: false,
        reducedTransparency: false,
        highContrast: false,
      }),
      {
        backgroundColor: "#00000000",
        vibrancy: "under-window",
        visualEffectState: "followWindow",
      },
    );
    assert.deepEqual(
      getWindowMaterialConstructorOptions({
        shouldUseDarkColors: false,
        keptBackground: null,
        capability: { supported: true, material: "windows-mica" },
        preference: optedIn,
        safeMode: false,
        reducedTransparency: false,
        highContrast: false,
      }),
      {
        backgroundColor: DEFAULT_LIGHT_WINDOW_BACKGROUND,
        backgroundMaterial: "mica",
      },
    );
    assert.deepEqual(
      getWindowMaterialConstructorOptions({
        shouldUseDarkColors: true,
        keptBackground: null,
        capability: { supported: false, reason: "platform" },
        preference: optedIn,
        safeMode: false,
        reducedTransparency: false,
        highContrast: false,
      }),
      { backgroundColor: DEFAULT_DARK_WINDOW_BACKGROUND },
    );
  });

  it("manages per-window lifecycle transitions and safely reverts to solid #0B0B0D / #F1F2F4 on fallback or failure", () => {
    const win = new FakeMaterialWindow();
    const published: DesktopWindowMaterialState[] = [];
    const controller = createDesktopWindowMaterialController({
      win,
      platform: "darwin",
      capability: { supported: true, material: "macos-glass" },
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
    controller.setPreference({
      desktopSystemMaterialEnabled: true,
      appearancePreset: "liquid-glass",
      glassOpacity: 80,
    });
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
      capability: { supported: true, material: "windows-mica" },
      safeMode: false,
      initialShouldUseDarkColors: true,
      initialRevealed: true,
    });

    controller.setPreference({
      desktopSystemMaterialEnabled: true,
      appearancePreset: "default",
      glassOpacity: 80,
    });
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
    controller.setPreference({
      desktopSystemMaterialEnabled: true,
      appearancePreset: "liquid-glass",
      glassOpacity: 80,
    });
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
    attached.setPreference({
      desktopSystemMaterialEnabled: true,
      appearancePreset: "liquid-glass",
      glassOpacity: 80,
    });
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

describe("macOS vibrancy on Sequoia and Tahoe", () => {
  const optedIn = { ...DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE, desktopSystemMaterialEnabled: true };

  it("offers the same opt-in under-window vibrancy on Sonoma, Sequoia (15), Tahoe (26) and macOS 27", () => {
    for (const version of ["14.7", "15.7.1", "26.6.2", "27.0"]) {
      const capability = probeRuntimeWindowMaterialCapability({
        platform: "darwin",
        browserWindowProto: { setVibrancy: () => undefined },
        getSystemVersion: () => version,
      });
      assert.deepEqual(capability, { supported: true, material: "macos-glass" }, version);
      assert.deepEqual(
        getWindowMaterialConstructorOptions({
          shouldUseDarkColors: true,
          keptBackground: null,
          capability,
          preference: optedIn,
          safeMode: false,
          reducedTransparency: false,
          highContrast: false,
        }),
        { backgroundColor: "#00000000", vibrancy: "under-window", visualEffectState: "followWindow" },
        version,
      );
    }
  });

  it("switches vibrancy on and off without touching the window frame (no resize jiggle on Tahoe's scene-backed windows)", () => {
    const calls = new Set<string>();
    const fake = new FakeMaterialWindow();
    const win = new Proxy(fake, {
      get(target, property, receiver) {
        const value: unknown = Reflect.get(target, property, receiver);
        if (typeof value !== "function") return value;
        return (...args: unknown[]) => {
          calls.add(String(property));
          return (value as (...inner: unknown[]) => unknown).apply(target, args);
        };
      },
    });
    const controller = createDesktopWindowMaterialController({
      win,
      platform: "darwin",
      capability: { supported: true, material: "macos-glass" },
      safeMode: false,
      initialShouldUseDarkColors: true,
      initialRevealed: true,
    });
    assert.equal(controller.setPreference(optedIn).applied, "macos-glass");
    assert.equal(controller.setFullscreen(true).applied, "none");
    assert.equal(controller.setFullscreen(false).applied, "macos-glass");
    assert.equal(controller.setPreference(DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE).applied, "none");
    assert.deepEqual([...calls].sort(), ["isDestroyed", "setBackgroundColor", "setVibrancy"]);
    assert.deepEqual(fake.vibrancies, ["under-window", null, "under-window", null]);
  });
});

