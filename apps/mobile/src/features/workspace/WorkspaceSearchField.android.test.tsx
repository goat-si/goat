// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const platformState = vi.hoisted(() => ({ OS: "android" as "android" | "ios" }));
const captured = vi.hoisted(() => ({
  textInputProps: null as null | Record<string, unknown>,
  clearButtonClassName: null as null | string,
}));

vi.mock("react-native", () => ({
  Keyboard: { dismiss: () => {} },
  Platform: platformState,
  Pressable: (props: { readonly children?: ReactNode; readonly className?: string }) => {
    captured.clearButtonClassName = props.className ?? null;
    return <button type="button">{props.children}</button>;
  },
  TextInput: (props: Record<string, unknown>) => {
    captured.textInputProps = props;
    return <input />;
  },
  View: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("uniwind", () => ({
  useResolveClassNames: (cls: string) =>
    cls.includes("muted") ? { color: "#555e6b" } : { color: "#15171b" },
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => <span />,
}));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
}));

import { WorkspaceSearchField } from "./WorkspaceSearchField";

let cleanup: (() => Promise<void>) | null = null;
afterEach(async () => {
  await cleanup?.();
  cleanup = null;
  platformState.OS = "android";
  captured.textInputProps = null;
  captured.clearButtonClassName = null;
});

describe("WorkspaceSearchField Android Recessed Precision tint & touch target", () => {
  it("applies Recessed Precision focus tint, transparent underline, and 48dp clear target on Android", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <WorkspaceSearchField
          tab="threads"
          query="hello"
          onChangeQuery={() => {}}
          onFocus={() => {}}
          onClear={() => {}}
        />,
      );
    });
    cleanup = () => act(async () => root.unmount());

    expect(captured.textInputProps).toMatchObject({
      selectionColorClassName: "accent-focus/32",
      cursorColorClassName: "accent-focus",
      selectionHandleColorClassName: "accent-focus",
      underlineColorAndroid: "transparent",
    });
    expect(captured.clearButtonClassName).toContain("size-[48px]");
    expect(captured.clearButtonClassName).not.toContain("size-12");
  });

  it("keeps iOS search field untouched (no Android-only tint props or 48dp clear override)", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    platformState.OS = "ios";
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <WorkspaceSearchField
          tab="threads"
          query="hello"
          onChangeQuery={() => {}}
          onFocus={() => {}}
          onClear={() => {}}
        />,
      );
    });
    cleanup = () => act(async () => root.unmount());

    expect(captured.textInputProps?.selectionColorClassName).toBeUndefined();
    expect(captured.textInputProps?.cursorColorClassName).toBeUndefined();
    expect(captured.textInputProps?.selectionHandleColorClassName).toBeUndefined();
    expect(captured.textInputProps?.underlineColorAndroid).toBeUndefined();
    expect(captured.clearButtonClassName).toContain("size-[44px]");
  });
});
