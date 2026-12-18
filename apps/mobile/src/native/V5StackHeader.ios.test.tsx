import type { NativeStackHeaderItem } from "@react-navigation/native-stack";
import { act } from "react";
import { createRoot } from "react-dom/client";
import type { StackHeaderConfigProps } from "react-native-screens";
import { expect, it, vi } from "vite-plus/test";

const bridge = vi.hoisted(() => ({
  ios: undefined as StackHeaderConfigProps["ios"],
  glassSupported: true,
}));

vi.mock("react-native", () => ({ StyleSheet: { flatten: (style: unknown) => style } }));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { dismiss: vi.fn() },
  useKeyboardState: () => false,
}));
vi.mock("../lib/useMobileNavigationTheme", () => ({
  useMobileNavigationTheme: () => ({ colors: { card: "#101013", text: "#f1f2f5" } }),
}));
vi.mock("./native-glass", () => ({
  get NATIVE_LIQUID_GLASS_SUPPORTED() {
    return bridge.glassSupported;
  },
}));
vi.mock("./native-layout-metrics", () => ({
  useDeviceType: () => "phone",
  useNativeLayoutMetrics: () => null,
}));
vi.mock("react-native-screens", () => ({
  SearchBar: (props: Record<string, unknown>) => props as never,
  Stack: {
    HeaderConfig: ({ ios }: StackHeaderConfigProps) => {
      bridge.ios = ios;
      return null;
    },
  },
}));

import { V5StackHeader } from "./V5StackHeader.ios";

it.each(["leadingItems", "trailingItems", "toolbarItems"] as const)(
  "updates native enabled state after permissions change in %s",
  (placement) => {
    bridge.ios = undefined;
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const root = createRoot(document.createElement("div"));
    const onPress = () => {};
    try {
      for (const disabled of [true, false, undefined, true]) {
        const items: NativeStackHeaderItem[] = [
          { type: "button", label: "Files", disabled, onPress },
          {
            type: "menu",
            label: "Terminal",
            disabled,
            menu: { items: [{ type: "action", label: "Open terminal", onPress }] },
          },
        ];
        act(() =>
          root.render(
            <V5StackHeader
              canGoBack={false}
              options={{
                unstable_headerLeftItems: () => (placement === "leadingItems" ? items : []),
                unstable_headerRightItems: () => (placement === "trailingItems" ? items : []),
                unstable_headerToolbarItems: () => (placement === "toolbarItems" ? items : []),
              }}
            />,
          ),
        );
        const nativeItems = (bridge.ios as StackHeaderConfigProps["ios"])?.[placement];
        expect(nativeItems).toHaveLength(2);
        for (const item of nativeItems ?? []) {
          if (item.type !== "item" || "render" in item)
            throw new Error("Expected a native bar item");
          // RNSHeaderContentFactory sets UIBarButtonItem.enabled to !item.disabled.
          expect(!item.disabled).toBe(!disabled);
        }
      }
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  },
);

it("applies neutral Recessed Precision tint and drawer/card background on pre-iOS 26 while preserving explicit item tint", () => {
  bridge.ios = undefined;
  bridge.glassSupported = false;
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  try {
    act(() =>
      root.render(
        <V5StackHeader
          canGoBack={false}
          options={{
            headerSearchBarOptions: { placeholder: "Search", placement: "stacked" },
            unstable_headerRightItems: () => [
              { type: "button", label: "Settings", onPress: () => {} },
              { type: "button", label: "Confirm", tintColor: "#83c1ff", onPress: () => {} },
            ],
          }}
        />,
      ),
    );
    const ios = bridge.ios as StackHeaderConfigProps["ios"];
    expect(ios?.tintColor).toBe("#f1f2f5");
    expect(ios?.standardAppearance?.backgroundColor).toBe("#101013");
    const trailing = ios?.trailingItems ?? [];
    expect(trailing).toHaveLength(2);
    expect(trailing[0] && "tintColor" in trailing[0] ? trailing[0].tintColor : undefined).toBe(
      "#f1f2f5",
    );
    expect(trailing[1] && "tintColor" in trailing[1] ? trailing[1].tintColor : undefined).toBe(
      "#83c1ff",
    );
    const searchEl = ios?.searchBar as { props?: Record<string, unknown> } | undefined;
    expect(searchEl?.props?.tintColor).toBe("#f1f2f5");
    expect(searchEl?.props?.textColor).toBe("#f1f2f5");
    expect(searchEl?.props?.headerIconColor).toBe("#f1f2f5");
  } finally {
    bridge.glassSupported = true;
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("keeps iOS 26+ headerTintColor unset when options omit it", () => {
  bridge.ios = undefined;
  bridge.glassSupported = true;
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  try {
    act(() =>
      root.render(
        <V5StackHeader
          canGoBack={false}
          options={{
            unstable_headerRightItems: () => [
              { type: "button", label: "Settings", onPress: () => {} },
            ],
          }}
        />,
      ),
    );
    const ios = bridge.ios as StackHeaderConfigProps["ios"];
    expect(ios?.tintColor).toBeUndefined();
    const trailing = ios?.trailingItems ?? [];
    expect(
      trailing[0] && "tintColor" in trailing[0] ? trailing[0].tintColor : undefined,
    ).toBeUndefined();
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
