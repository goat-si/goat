// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  platform: { OS: "ios" as "ios" | "android" },
  glassAvailable: true,
  lastGlassStyle: null as unknown,
  lastMenuProps: null as Record<string, unknown> | null,
  setThemeMode: vi.fn(),
  setSyncHostTheme: vi.fn(),
}));

vi.mock("react-native", () => ({
  Platform: mocks.platform,
  View: (props: {
    children?: ReactNode;
    accessibilityRole?: string;
    style?: unknown;
  }) => (
    <div role={props.accessibilityRole} data-style={JSON.stringify(props.style)}>
      {props.children}
    </div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { checked?: boolean; selected?: boolean; disabled?: boolean };
    onPress?: () => void;
  }) => (
    <button
      type="button"
      role={props.accessibilityRole}
      aria-label={props.accessibilityLabel}
      aria-checked={props.accessibilityState?.checked}
      aria-selected={props.accessibilityState?.selected}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));

vi.mock("expo-glass-effect", () => ({
  isGlassEffectAPIAvailable: () => mocks.glassAvailable,
  GlassView: (props: { children?: ReactNode; style?: unknown }) => {
    mocks.lastGlassStyle = props.style;
    return <div data-testid="native-glass-view">{props.children}</div>;
  },
}));

vi.mock("uniwind", () => ({
  withUniwind: <T,>(Component: T) => Component,
  ScopedTheme: (props: { children?: ReactNode }) => <>{props.children}</>,
  ScopedVariables: (props: { children?: ReactNode }) => <>{props.children}</>,
}));

vi.mock("react-native-svg", () => ({
  default: (props: { children?: ReactNode }) => <svg>{props.children}</svg>,
  Circle: () => null,
  Defs: () => null,
  RadialGradient: () => null,
  Stop: () => null,
}));

vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: Record<string, unknown> & { children?: ReactNode }) => {
    mocks.lastMenuProps = props;
    return (
      <div
        data-testid="menu-wrapper"
        role={props.accessibilityRole as string | undefined}
        aria-label={props.accessibilityLabel as string | undefined}
      >
        {props.children}
      </div>
    );
  },
}));

vi.mock("../../components/ui/Chip", () => ({
  Chip: (props: { label: string }) => <span>{props.label}</span>,
}));

// ThemeAppearanceSection's "Sync computer theme" row (#5466): a native list row (Switch, font-scale layout) this test
// does not cover; its own tests do.
vi.mock("../settings/components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: (props: { label: string; value: boolean }) => (
    <span role="switch" aria-checked={props.value}>{props.label}</span>
  ),
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => <span />,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));

vi.mock("../../components/ui/GlassBackdrop", () => ({
  GlassBackdrop: () => null,
}));

vi.mock("../../components/ui/Dialog", () => ({
  alert: vi.fn(),
}));

vi.mock("../../lib/copyTextWithHaptic", () => ({
  tryCopyTextWithHaptic: vi.fn(async () => true),
}));

vi.mock("../prompt-links/prompt-link-actions", () => ({
  copyPromptLink: vi.fn(async () => {}),
}));

vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    vars
      ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
          vars[key] === undefined ? match : String(vars[key]),
        )
      : source,
}));

vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    isReady: true,
    themeAppearance: "dark",
    themeMode: "system",
    themeIds: { light: "default", dark: "default" },
    themeVariablesByAppearance: { light: {}, dark: {} },
    systemColorPalettes: null,
    systemColorsAvailable: false,
    setThemeIdForAppearance: vi.fn(),
    setThemeIdForBothAppearances: vi.fn(),
    setThemeMode: mocks.setThemeMode,
    syncHostTheme: true,
    setSyncHostTheme: mocks.setSyncHostTheme,
  }),
}));

const { ListFilterMenu } = await import("./ListFilterMenu");
const { UserMessageCopyButton } = await import("../threads/UserMessageCopyButton");
const { ThemeAppearanceSection } = await import(
  "../settings/appearance/sections/ThemeAppearanceSection"
);
const { GlassSurface } = await import("../../components/ui/GlassSurface");

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function render(node: ReactNode) {
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => {
    root.render(node);
  });
  return {
    host,
    unmount: () => {
      act(() => {
        root.unmount();
      });
    },
  };
}

describe("GMOB-06 accessibility roles & GMOB-09 GlassSurface shadow", () => {
  beforeEach(() => {
    mocks.platform.OS = "ios";
    mocks.glassAvailable = true;
    mocks.lastGlassStyle = null;
    mocks.lastMenuProps = null;
    mocks.setThemeMode.mockReset();
  });

  it("sets explicit button accessibilityRole and label on ListFilterMenu Menu wrapper", () => {
    const { host, unmount } = render(
      <ListFilterMenu
        label="All projects"
        accessibilityLabel="Filter threads by project"
        active={false}
        actions={[{ id: "all", title: "All projects", state: "on" }]}
        onSelect={() => {}}
      />,
    );
    const menu = host.querySelector('[data-testid="menu-wrapper"]');
    expect(menu?.getAttribute("role")).toBe("button");
    expect(menu?.getAttribute("aria-label")).toBe("Filter threads by project");
    unmount();
  });

  it("sets explicit button accessibilityRole and mirrors dynamic Copied label on UserMessageCopyButton Menu wrapper", async () => {
    const onCopy = vi.fn(async () => {});
    const { host, unmount } = render(
      <UserMessageCopyButton text="hello world" onCopy={onCopy} tintColor="#ffffff" />,
    );
    const menu = host.querySelector('[data-testid="menu-wrapper"]');
    expect(menu?.getAttribute("role")).toBe("button");
    expect(menu?.getAttribute("aria-label")).toBe("Copy message");

    const innerButton = host.querySelector('button[aria-label="Copy message"]') as HTMLButtonElement;
    expect(innerButton).not.toBeNull();
    await act(async () => {
      innerButton.click();
    });
    expect(onCopy).toHaveBeenCalledTimes(1);
    expect(menu?.getAttribute("aria-label")).toBe("Copied");
    unmount();
  });

  it("exposes Appearance mode selectors as button+selected on iOS and radio on Android", () => {
    const ios = render(<ThemeAppearanceSection />);
    for (const label of ["System appearance", "Light appearance", "Dark appearance"]) {
      const btn = ios.host.querySelector(`button[aria-label="${label}"]`);
      expect(btn).not.toBeNull();
      expect(btn?.getAttribute("role")).toBe("button");
    }
    expect(
      ios.host.querySelector('button[aria-label="System appearance"]')?.getAttribute("aria-selected"),
    ).toBe("true");
    ios.unmount();

    mocks.platform.OS = "android";
    const android = render(<ThemeAppearanceSection />);
    for (const label of ["System appearance", "Light appearance", "Dark appearance"]) {
      const btn = android.host.querySelector(`button[aria-label="${label}"]`);
      expect(btn).not.toBeNull();
      expect(btn?.getAttribute("role")).toBe("radio");
    }
    android.unmount();
  });

  it("omits RN CALayer shadow properties on native GlassView to prevent iOS shadow warnings", () => {
    const { unmount } = render(
      <GlassSurface>
        <span>Content</span>
      </GlassSurface>,
    );
    const styles = Array.isArray(mocks.lastGlassStyle)
      ? mocks.lastGlassStyle
      : [mocks.lastGlassStyle];
    const merged = Object.assign({}, ...styles.filter(Boolean));
    expect(merged.shadowOpacity).toBeUndefined();
    expect(merged.shadowColor).toBeUndefined();
    expect(merged.shadowRadius).toBeUndefined();
    unmount();
  });
});
