// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { getMobileThemeVariables } from "../../lib/mobileTheme";
import {
  androidSupportsBoxShadow,
  hasExplicitBackgroundClass,
  supportsNativeLiquidGlass,
} from "../../lib/native-glass-capability";

const testState = vi.hoisted(() => ({
  platform: "android" as "android" | "ios",
  platformVersion: 35 as number | string,
  glassApiAvailable: true,
  appearance: "light" as "light" | "dark",
  themeVariables: {} as Record<string, string>,
  capturedGlassViewCalls: 0,
  capturedBlurViewCalls: 0,
  capturedHorizontalToolbarColors: null as Record<string, unknown> | null,
}));

vi.mock("react-native", () => {
  const flattenStyle = (style: unknown): Record<string, unknown> => {
    if (!style) return {};
    if (Array.isArray(style)) {
      return Object.assign({}, ...style.map(flattenStyle));
    }
    return typeof style === "object" ? (style as Record<string, unknown>) : {};
  };

  const View = (props: {
    children?: ReactNode;
    className?: string;
    style?: unknown;
    testID?: string;
    pointerEvents?: string;
  }) => {
    const flat = flattenStyle(props.style);
    return createElement(
      "div",
      {
        "data-testid": props.testID,
        "data-classname": props.className ?? "",
        "data-style": JSON.stringify(flat),
        "data-pointer-events": props.pointerEvents,
      },
      props.children,
    );
  };

  const Pressable = (props: {
    children?: ReactNode;
    className?: string;
    style?: unknown;
    onPress?: () => void;
    accessibilityLabel?: string;
  }) =>
    createElement(
      "button",
      {
        "aria-label": props.accessibilityLabel,
        "data-classname": props.className ?? "",
        onClick: props.onPress,
      },
      props.children,
    );

  return {
    Platform: {
      get OS() {
        return testState.platform;
      },
      get Version() {
        return testState.platformVersion;
      },
      select: (spec: Record<string, unknown>) => spec[testState.platform] ?? spec.default,
    },
    I18nManager: { isRTL: false },
    StyleSheet: {
      absoluteFill: { position: "absolute", top: 0, right: 0, bottom: 0, left: 0 },
      hairlineWidth: 1,
      flatten: flattenStyle,
    },
    View,
    Pressable,
  };
});

vi.mock("expo-glass-effect", () => ({
  isGlassEffectAPIAvailable: () => testState.glassApiAvailable,
  GlassView: (props: { children?: ReactNode; className?: string }) => {
    testState.capturedGlassViewCalls += 1;
    return createElement(
      "div",
      { "data-testid": "native-glass-view", "data-classname": props.className ?? "" },
      props.children,
    );
  },
  GlassContainer: (props: { children?: ReactNode }) =>
    createElement("div", { "data-testid": "native-glass-container" }, props.children),
}));

vi.mock("expo-blur", () => ({
  BlurView: () => {
    testState.capturedBlurViewCalls += 1;
    return createElement("div", { "data-testid": "native-blur-view" });
  },
}));

vi.mock("uniwind", () => ({
  withUniwind: <T,>(component: T) => component,
}));

vi.mock("react-native-reanimated", () => ({
  default: {
    View: (props: { children?: ReactNode; className?: string; style?: unknown }) =>
      createElement(
        "div",
        {
          "data-testid": "reanimated-view",
          "data-classname": props.className ?? "",
          "data-style": JSON.stringify(props.style ?? {}),
        },
        props.children,
      ),
  },
  useAnimatedStyle: (factory: () => Record<string, unknown>) => factory(),
  useReducedMotion: () => true,
  withTiming: <T,>(value: T) => value,
}));

vi.mock("../../features/settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeAppearance: testState.appearance,
    themeVariables: testState.themeVariables,
    systemColorsActive: false,
    appearance: { baseFontSize: 16 },
  }),
}));

vi.mock("./AppText", () => ({
  AppText: (props: { children?: ReactNode; className?: string }) =>
    createElement("span", { "data-classname": props.className ?? "" }, props.children),
}));

vi.mock("./AppSymbol", () => ({
  SymbolView: (props: { name: unknown }) =>
    createElement("span", { "data-symbol": String(props.name) }),
}));

vi.mock("@expo/ui/jetpack-compose", () => ({
  Host: (props: { children?: ReactNode }) => createElement("div", null, props.children),
  HorizontalFloatingToolbar: (props: {
    children?: ReactNode;
    colors?: Record<string, unknown>;
  }) => {
    testState.capturedHorizontalToolbarColors = props.colors ?? null;
    return createElement("div", { "data-testid": "compose-floating-toolbar" }, props.children);
  },
  RNHostView: (props: { children?: ReactNode }) => createElement("div", null, props.children),
}));

vi.mock("../../native/NativeHeaderToolbar", () => ({
  NativeHeaderToolbar: Object.assign(() => null, {
    Button: () => null,
    Custom: () => null,
    Label: () => null,
    Menu: () => null,
    MenuAction: () => null,
    SearchBarSlot: () => null,
    Spacer: () => null,
  }),
}));

import { Chip } from "./Chip";
import { GlassBackdrop } from "./GlassBackdrop";
import { GlassSurface } from "./GlassSurface";
import { SegmentedControl } from "./SegmentedControl";
import { Toolbar as AndroidToolbar } from "./Toolbar.android";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("Android glass, chip, toolbar, and segmented surface fallbacks", () => {
  beforeEach(() => {
    testState.platform = "android";
    testState.platformVersion = 35;
    testState.glassApiAvailable = true;
    testState.appearance = "light";
    testState.themeVariables = getMobileThemeVariables("goat-code", "light");
    testState.capturedGlassViewCalls = 0;
    testState.capturedBlurViewCalls = 0;
    testState.capturedHorizontalToolbarColors = null;
  });

  it("gates native Liquid Glass strictly to iOS with native capability", () => {
    expect(supportsNativeLiquidGlass("android", true)).toBe(false);
    expect(supportsNativeLiquidGlass("android", false)).toBe(false);
    expect(supportsNativeLiquidGlass("ios", false)).toBe(false);
    expect(supportsNativeLiquidGlass("ios", true)).toBe(true);
    expect(androidSupportsBoxShadow("android", 35)).toBe(true);
    expect(androidSupportsBoxShadow("android", 28)).toBe(true);
    expect(androidSupportsBoxShadow("android", 27)).toBe(false);
    expect(androidSupportsBoxShadow("ios", 18)).toBe(false);
    expect(hasExplicitBackgroundClass("bg-card")).toBe(true);
    expect(hasExplicitBackgroundClass("android:bg-card")).toBe(true);
    expect(hasExplicitBackgroundClass("dark:bg-sheet")).toBe(true);
    expect(hasExplicitBackgroundClass("bg-transparent")).toBe(false);
    expect(hasExplicitBackgroundClass("android:bg-transparent")).toBe(false);
  });

  it("falls back to gentle elevation 2 on Android API 24-27 where boxShadow is unavailable", async () => {
    testState.platformVersion = 27;
    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <GlassSurface testID="legacy-glass">
          <span>Legacy Android</span>
        </GlassSurface>,
      );
    });

    const card = host.querySelector('[data-testid="legacy-glass"]') as HTMLElement | null;
    const style = JSON.parse(card?.getAttribute("data-style") ?? "{}") as {
      elevation?: number;
      boxShadow?: unknown;
    };
    expect(style.elevation).toBe(2);
    expect(style.boxShadow).toBeUndefined();

    act(() => root.unmount());
  });

  it.each(["light", "dark"] as const)(
    "renders GlassSurface on Android (%s) with crisp hairline rim, grounded boxShadow, zero M2 elevation, and zero native glass/blur",
    async (appearance) => {
      testState.appearance = appearance;
      testState.themeVariables = getMobileThemeVariables("goat-code", appearance);

      const host = document.createElement("div");
      const root = createRoot(host);

      await act(async () => {
        root.render(
          <GlassSurface testID="glass-card">
            <span>Floating content</span>
          </GlassSurface>,
        );
      });

      expect(testState.capturedGlassViewCalls).toBe(0);
      expect(testState.capturedBlurViewCalls).toBe(0);

      const card = host.querySelector('[data-testid="glass-card"]') as HTMLElement | null;
      expect(card).not.toBeNull();
      const className = card?.getAttribute("data-classname") ?? "";
      expect(className).toContain("border-input-border");

      const style = JSON.parse(card?.getAttribute("data-style") ?? "{}") as {
        elevation?: number;
        boxShadow?: unknown;
      };
      expect(style.elevation).toBe(0);
      expect(style.boxShadow).toBeTruthy();

      act(() => root.unmount());
    },
  );

  it("preserves explicit fallbackClassName background on Android instead of stomping it with GlassBackdrop", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <GlassSurface testID="popover-card" fallbackClassName="bg-card" className="bg-card">
          <span>Account menu</span>
        </GlassSurface>,
      );
    });

    const backdrop = host.querySelector('[data-classname*="bg-glass-fallback"]');
    expect(backdrop).toBeNull();

    act(() => root.unmount());
  });

  it("flattens translucent GlassBackdrop fallbackColor over screen surface on Android instead of turning low-alpha scrims solid black", async () => {
    testState.appearance = "light";
    testState.themeVariables = getMobileThemeVariables("goat-code", "light");

    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(<GlassBackdrop fallbackColor="rgba(0, 0, 0, 0.12)" />);
    });

    const layer = host.querySelector('[data-classname*="bg-glass-fallback"]') as HTMLElement | null;
    expect(layer).not.toBeNull();
    const style = JSON.parse(layer?.getAttribute("data-style") ?? "{}") as {
      backgroundColor?: string;
    };
    expect(style.backgroundColor).toBe("#dddedf");

    act(() => root.unmount());
  });

  it("renders 100% opaque GlassSurface on iOS by default with zero BlurView or GlassView, and enables Liquid Glass only on opt-in (INV-06)", async () => {
    testState.platform = "ios";
    testState.glassApiAvailable = true;
    testState.appearance = "dark";
    testState.themeVariables = getMobileThemeVariables("goat-code", "dark");

    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <GlassSurface testID="ios-default-popover">
          <span>Opaque default</span>
        </GlassSurface>,
      );
    });

    expect(testState.capturedGlassViewCalls).toBe(0);
    expect(testState.capturedBlurViewCalls).toBe(0);
    const layer = host.querySelector('[data-classname*="bg-glass-fallback"]') as HTMLElement | null;
    expect(layer).not.toBeNull();
    const layerStyle = JSON.parse(layer?.getAttribute("data-style") ?? "{}") as {
      backgroundColor?: string;
    };
    expect(layerStyle.backgroundColor).toBe("#363940");

    // Opt-in Liquid Glass mounts native GlassView when available, or BlurView fallback when unavailable.
    await act(async () => {
      root.render(
        <GlassSurface testID="ios-optin-glass" liquidGlass>
          <span>Liquid glass opt-in</span>
        </GlassSurface>,
      );
    });
    expect(testState.capturedGlassViewCalls).toBe(1);
    expect(testState.capturedBlurViewCalls).toBe(0);

    testState.glassApiAvailable = false;
    await act(async () => {
      root.render(
        <GlassSurface testID="ios-optin-blur" liquidGlass>
          <span>Blur fallback opt-in</span>
        </GlassSurface>,
      );
    });
    expect(testState.capturedBlurViewCalls).toBe(1);

    act(() => root.unmount());
  });

  it("renders crisp bordered Android Chip fallbacks for glass and unselected pills with zero border shift when selected", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <div>
          <div data-testid="glass-chip">
            <Chip label="All machines" glass />
          </div>
          <div data-testid="selected-chip">
            <Chip label="Selected" glass selected />
          </div>
        </div>,
      );
    });

    const glassChipSurface = host.querySelector('[data-testid="glass-chip"] > div');
    const glassClasses = glassChipSurface?.getAttribute("data-classname") ?? "";
    expect(glassClasses).toContain("border");
    expect(glassClasses).toContain("border-input-border");
    expect(glassClasses).toContain("bg-card");

    const selectedChipSurface = host.querySelector('[data-testid="selected-chip"] > div');
    const selectedClasses = selectedChipSurface?.getAttribute("data-classname") ?? "";
    expect(selectedClasses).toContain("border");
    expect(selectedClasses).toContain("border-transparent");
    expect(selectedClasses).toContain("bg-primary");

    act(() => root.unmount());
  });

  it("flattens translucent colors for Android HorizontalFloatingToolbar", async () => {
    testState.themeVariables = {
      ...getMobileThemeVariables("goat-code", "dark"),
      "--color-grouped-card": "rgba(44, 44, 44, 0.9)",
      "--color-foreground": "rgba(236, 236, 236, 0.95)",
    };

    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <AndroidToolbar>
          <span>Action</span>
        </AndroidToolbar>,
      );
    });

    expect(testState.capturedHorizontalToolbarColors).toEqual({
      toolbarContainerColor: "#2a2a2a",
      toolbarContentColor: "#e1e1e2",
    });

    act(() => root.unmount());
  });

  it("keeps SegmentedControl track visibly bordered in Dark mode on screen surfaces", async () => {
    testState.appearance = "dark";
    testState.themeVariables = getMobileThemeVariables("goat-code", "dark");

    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <SegmentedControl
          options={[
            { value: "light", label: "Light" },
            { value: "dark", label: "Dark" },
          ]}
          selected="dark"
          onSelect={() => {}}
        />,
      );
    });

    const track = host.querySelector('[data-classname*="rounded-full p-[3px]"]') as HTMLElement | null;
    expect(track).not.toBeNull();
    const style = JSON.parse(track?.getAttribute("data-style") ?? "{}") as {
      borderWidth?: number;
      borderColor?: string;
    };
    expect(style.borderWidth).toBe(1);
    expect(style.borderColor).toBe(testState.themeVariables["--color-border"]);

    act(() => root.unmount());
  });
});
