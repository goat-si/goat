// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const sizingState = vi.hoisted(() => ({ iconSize: 24, buttonSize: 48 }));
const captured = vi.hoisted(() => ({
  wrapperStyle: null as null | { readonly width?: number; readonly height?: number },
  hostStyle: null as null | { readonly width?: number; readonly height?: number },
  modifierSize: null as null | { readonly width: number; readonly height: number },
}));

vi.mock("react-native", () => ({
  View: (props: {
    readonly children?: ReactNode;
    readonly style?: { readonly width?: number; readonly height?: number };
  }) => {
    if (props.style?.width !== undefined && props.style?.height !== undefined) {
      captured.wrapperStyle = props.style;
    }
    return <div>{props.children}</div>;
  },
}));
vi.mock("@expo/ui/jetpack-compose", () => ({
  IconButton: (props: { readonly children?: ReactNode }) => <button type="button">{props.children}</button>,
  IconToggleButton: (props: { readonly children?: ReactNode }) => <button type="button">{props.children}</button>,
  FilledIconButton: (props: { readonly children?: ReactNode }) => <button type="button">{props.children}</button>,
  FilledTonalIconButton: (props: { readonly children?: ReactNode }) => <button type="button">{props.children}</button>,
  FilledIconToggleButton: (props: { readonly children?: ReactNode }) => <button type="button">{props.children}</button>,
}));
vi.mock("@expo/ui/jetpack-compose/modifiers", () => ({
  semantics: (params: { readonly contentDescription: string }) => params,
  size: (width: number, height: number) => {
    captured.modifierSize = { width, height };
    return { width, height };
  },
}));
vi.mock("./NativeThemeHost.android", () => ({
  NativeThemeHost: (props: {
    readonly children?: ReactNode;
    readonly style?: { readonly width?: number; readonly height?: number };
  }) => {
    captured.hostStyle = props.style ?? null;
    return <div>{props.children}</div>;
  },
}));
vi.mock("./useControlTheme", () => ({
  useControlTheme: () => ({
    colors: {
      "--color-primary": "#15171b",
      "--color-danger": "#b51d2b",
      "--color-secondary": "#eff1f5",
      "--color-subtle-strong": "#dcdfe5",
    },
  }),
}));
vi.mock("./useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => sizingState,
}));
vi.mock("./AppSymbol", () => ({
  SymbolView: () => <span />,
}));

import { IconButton } from "./IconButton.android";

let cleanup: (() => Promise<void>) | null = null;
afterEach(async () => {
  await cleanup?.();
  cleanup = null;
  sizingState.iconSize = 24;
  sizingState.buttonSize = 48;
  captured.wrapperStyle = null;
  captured.hostStyle = null;
  captured.modifierSize = null;
});

describe("IconButton.android 48dp touch target floor", () => {
  it("enforces at least 48x48dp even when compact is true on narrow sidebars", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(<IconButton accessibilityLabel="Search threads" icon="magnifyingglass" compact />);
    });
    cleanup = () => act(async () => root.unmount());

    expect(captured.wrapperStyle).toEqual({ width: 48, height: 48 });
    expect(captured.hostStyle).toEqual({ width: 48, height: 48 });
    expect(captured.modifierSize).toEqual({ width: 48, height: 48 });
  });

  it("keeps compact width capped at 48dp when buttonSize scales to 66dp so narrow sidebars stay unclipped", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    sizingState.buttonSize = 66;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(<IconButton accessibilityLabel="Search threads" icon="magnifyingglass" compact />);
    });
    cleanup = () => act(async () => root.unmount());

    expect(captured.wrapperStyle).toEqual({ width: 48, height: 66 });
    expect(captured.modifierSize).toEqual({ width: 48, height: 66 });
  });

  it("scales standard non-compact icon buttons to full buttonSize", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    sizingState.buttonSize = 66;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(<IconButton accessibilityLabel="Open files" icon="folder" />);
    });
    cleanup = () => act(async () => root.unmount());

    expect(captured.wrapperStyle).toEqual({ width: 66, height: 66 });
    expect(captured.modifierSize).toEqual({ width: 66, height: 66 });
  });
});
