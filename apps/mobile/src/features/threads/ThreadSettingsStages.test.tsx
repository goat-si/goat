import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const probe = vi.hoisted(() => ({
  platform: "ios" as "ios" | "android",
  focused: true,
  scrollProps: null as Record<string, unknown> | null,
  backListeners: new Set<() => boolean>(),
  heights: [] as number[],
  backgrounds: [] as (string | undefined)[],
  session: { setSearchQuery: vi.fn(), setFavoritesOnly: vi.fn(), setProviderFilter: vi.fn() },
}));
vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  return {
    Platform: {
      get OS() {
        return probe.platform;
      },
      isPad: false,
    },
    BackHandler: {
      addEventListener: (_event: string, listener: () => boolean) => {
        probe.backListeners.add(listener);
        return { remove: () => probe.backListeners.delete(listener) };
      },
    },
    ScrollView: ({ children, ...rest }: { children?: ReactNode } & Record<string, unknown>) => {
      probe.scrollProps = rest;
      return createElement("div", { "data-scroll": true }, children);
    },
    useWindowDimensions: () => ({ width: 390, height: 844 }),
  };
});
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => probe.focused,
}));
vi.mock("react-native-reanimated", async () => {
  const { createElement } = await import("react");
  return {
    default: { View: ({ children }: { children?: ReactNode }) => createElement("div", null, children) },
    FadeIn: { duration: () => ({}) },
    useReducedMotion: () => false,
  };
});
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 34 }) }));
vi.mock("../../lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({ "--color-sheet": "#0b0b0d" }) }));
vi.mock("../../components/ui/ScreenContent", async () => { const { createElement } = await import("react"); return { ScreenContent: ({ children }: { children?: ReactNode }) => createElement("div", null, children) }; });
vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: (props: { options: { contentStyle: { height: number; backgroundColor?: string } } }) => {
    probe.backgrounds.push(props.options.contentStyle.backgroundColor);
    probe.heights.push(props.options.contentStyle.height);
    return null;
  },
}));
vi.mock("./thread-settings-session", () => ({ useThreadSettingsSession: () => probe.session }));
vi.mock("./ThreadSettingsTraits", async () => {
  const { createElement } = await import("react");
  return { ThreadSettingsTraits: (props: { onOpenModelPicker: () => void }) => createElement("button", { "data-stage": "effort", onClick: props.onOpenModelPicker }, "model") };
});
vi.mock("./ThreadSettingsModelStage", async () => {
  const { createElement } = await import("react");
  return { ThreadSettingsModelStage: (props: { height: number; onCollapse: () => void; onClose: () => void }) =>
    createElement("div", { "data-stage": "models", "data-height": props.height },
      createElement("button", { "data-collapse": true, onClick: props.onCollapse }, "collapse"),
      createElement("button", { "data-close": true, onClick: props.onClose }, "close")) };
});
import { ThreadSettingsStages } from "./ThreadSettingsStages";

afterEach(() => {
  probe.platform = "ios";
  probe.focused = true;
  probe.scrollProps = null;
  probe.backListeners.clear();
  probe.heights.length = 0;
  vi.unstubAllGlobals();
});

it("grows the one sheet into the model picker and folds it back without pushing a second sheet", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  const onClose = vi.fn();
  await act(() => root.render(<ThreadSettingsStages onClose={onClose} />));
  const stage = () => container.querySelector("[data-stage]")?.getAttribute("data-stage");
  try {
    expect(stage()).toBe("effort");
    expect(probe.heights.at(-1)).toBe(320);
    // The strip under the home indicator is the sheet surface, not the screen behind it.
    expect(probe.backgrounds.at(-1)).toBe("#0b0b0d");

    await act(() => container.querySelector<HTMLButtonElement>('[data-stage="effort"]')?.click());
    expect(stage()).toBe("models");
    // 80% of an 844pt iPhone window: the tallest the popover allows.
    expect(probe.heights.at(-1)).toBe(675);
    expect(container.querySelector("[data-stage=models]")?.getAttribute("data-height")).toBe("675");
    expect(probe.session.setProviderFilter).toHaveBeenCalledWith(null);
    expect(probe.session.setFavoritesOnly).toHaveBeenCalledWith(false);
    expect(probe.session.setSearchQuery).toHaveBeenCalledWith("");

    await act(() => container.querySelector<HTMLButtonElement>("[data-collapse]")?.click());
    expect(stage()).toBe("effort");
    expect(probe.heights.at(-1)).toBe(320);
    expect(onClose).not.toHaveBeenCalled();

    await act(() => container.querySelector<HTMLButtonElement>('[data-stage="effort"]')?.click());
    await act(() => container.querySelector<HTMLButtonElement>("[data-close]")?.click());
    expect(onClose).toHaveBeenCalledOnce();
  } finally {
    await act(() => root.unmount());
  }
});

it("enables nested scrolling on the effort stage ScrollView and gates Android Back on screen focus", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  probe.platform = "android";
  probe.focused = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  const onClose = vi.fn();
  await act(() => root.render(<ThreadSettingsStages onClose={onClose} />));
  const stage = () => container.querySelector("[data-stage]")?.getAttribute("data-stage");
  try {
    expect(probe.scrollProps?.nestedScrollEnabled).toBe(true);

    // Move to models stage while focused: hardware Back collapses back to effort.
    await act(() => container.querySelector<HTMLButtonElement>('[data-stage="effort"]')?.click());
    expect(stage()).toBe("models");
    expect(probe.backListeners.size).toBe(1);

    // When another screen/modal covers this sheet, Back must NOT be swallowed by the unfocused sheet.
    probe.focused = false;
    await act(() => root.render(<ThreadSettingsStages onClose={onClose} />));
    expect(probe.backListeners.size).toBe(0);

    // Returning focus restores Back collapse to effort.
    probe.focused = true;
    await act(() => root.render(<ThreadSettingsStages onClose={onClose} />));
    expect(probe.backListeners.size).toBe(1);
    let handled = false;
    await act(async () => {
      handled = [...probe.backListeners].some((listener) => listener());
    });
    expect(handled).toBe(true);
    expect(stage()).toBe("effort");
  } finally {
    await act(() => root.unmount());
  }
});
