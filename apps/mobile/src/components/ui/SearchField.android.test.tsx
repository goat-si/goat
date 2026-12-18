// @vitest-environment jsdom
import { act, createRef, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import type { TextInputInstance } from "react-native";

const sizingState = vi.hoisted(() => ({ scale: 22 / 16, mediumIconSize: 25 }));
const captured = vi.hoisted(() => ({
  onLayout: null as null | ((e: { nativeEvent: { layout: { width: number } } }) => void),
  containerStyle: null as null | { readonly paddingHorizontal?: number; readonly gap?: number; readonly minHeight?: number },
  symbols: [] as Array<{ readonly name: string; readonly size: number }>,
  clearHitSlop: undefined as number | undefined,
  inputProps: null as null | Record<string, unknown>,
}));

vi.mock("react-native", () => ({
  Pressable: (props: { readonly children?: ReactNode; readonly hitSlop?: number }) => {
    captured.clearHitSlop = props.hitSlop;
    return <button type="button">{props.children}</button>;
  },
  TextInput: (props: Record<string, unknown>) => {
    captured.inputProps = props;
    return <input />;
  },
  View: (props: {
    readonly children?: ReactNode;
    readonly onLayout?: (e: { nativeEvent: { layout: { width: number } } }) => void;
    readonly style?: { readonly paddingHorizontal?: number; readonly gap?: number; readonly minHeight?: number };
  }) => {
    if (props.onLayout) {
      captured.onLayout = props.onLayout;
      captured.containerStyle = props.style ?? null;
    }
    return <div>{props.children}</div>;
  },
}));
vi.mock("./useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => sizingState,
}));
vi.mock("./AppSymbol", () => ({
  SymbolView: (props: { readonly name: string; readonly size: number }) => {
    captured.symbols.push({ name: props.name, size: props.size });
    return <span data-symbol={props.name} />;
  },
}));

import { SearchField } from "./SearchField.android";

let cleanup: (() => Promise<void>) | null = null;
afterEach(async () => {
  await cleanup?.();
  cleanup = null;
  sizingState.scale = 22 / 16;
  sizingState.mediumIconSize = 25;
  captured.onLayout = null;
  captured.containerStyle = null;
  captured.symbols = [];
  captured.clearHitSlop = undefined;
  captured.inputProps = null;
});

describe("SearchField.android compact narrow sidebar mode", () => {
  it("drops decorative magnifier and tightens chrome at 100dp width (204dp sidebar at 22px font scale) so text input retains >= 60dp", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    const inputRef = createRef<TextInputInstance>();
    await act(async () => {
      root.render(
        <SearchField
          inputRef={inputRef}
          accessibilityLabel="Search threads"
          clearAccessibilityLabel="Clear search"
          placeholder="Search"
          value="abc"
          onChangeText={() => {}}
        />,
      );
    });
    cleanup = () => act(async () => root.unmount());

    // Initially wide -> shows both magnifier and clear button.
    expect(captured.symbols.map((s) => s.name)).toEqual(["magnifyingglass", "xmark.circle.fill"]);
    expect(captured.inputProps).toMatchObject({
      selectionColorClassName: "accent-focus/32",
      cursorColorClassName: "accent-focus",
      selectionHandleColorClassName: "accent-focus",
      underlineColorAndroid: "transparent",
    });

    // Narrow 100dp slot (204dp sidebar minus 48dp Close, 48dp Filter, 8dp padding).
    captured.symbols = [];
    await act(async () => {
      captured.onLayout?.({ nativeEvent: { layout: { width: 100 } } });
    });

    expect(captured.symbols.map((s) => s.name)).toEqual(["xmark.circle.fill"]);
    expect(captured.symbols[0]?.size).toBe(18);
    expect(captured.containerStyle?.paddingHorizontal).toBe(6);
    expect(captured.containerStyle?.gap).toBe(4);
    expect(captured.clearHitSlop).toBe(15);
    // Available text width: 100 - 2*6 (pad) - 4 (gap) - 18 (clear icon) - 2 (border) = 64dp >= 60dp.
    const fixedInternals =
      (captured.containerStyle?.paddingHorizontal ?? 0) * 2 +
      (captured.containerStyle?.gap ?? 0) +
      (captured.symbols[0]?.size ?? 0) +
      2;
    expect(100 - fixedInternals).toBeGreaterThanOrEqual(60);
  });
});
