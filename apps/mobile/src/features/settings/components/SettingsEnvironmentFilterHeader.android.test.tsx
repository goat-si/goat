// @vitest-environment jsdom
import React, { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import type { EnvironmentId } from "@goat/contracts";

const mocks = vi.hoisted(() => ({
  selectAll: vi.fn(),
  toggleEnvironment: vi.fn(),
  selectProject: vi.fn(),
  lastActions: [] as Array<{ id?: string; title?: string; subactions?: Array<{ id?: string; title?: string }> }>,
  lastOnPress: undefined as ((event: { nativeEvent: { event: string } }) => void) | undefined,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) => (
    <button onClick={onPress}>{children}</button>
  ),
}));

vi.mock("../../../i18n/safeGT", () => ({
  useSafeGT: () => (s: string, vars?: Record<string, unknown>) =>
    vars ? `gt:${s}:${JSON.stringify(vars)}` : `gt:${s}`,
}));

vi.mock("../../../components/ui/AndroidAnchoredMenu", () => ({
  AndroidAnchoredMenu: (props: {
    actions: Array<{ id?: string; title?: string; subactions?: Array<{ id?: string; title?: string }> }>;
    onPressAction?: (event: { nativeEvent: { event: string } }) => void;
    children: (open: () => void) => ReactNode;
  }) => {
    mocks.lastActions = props.actions;
    mocks.lastOnPress = props.onPressAction;
    return <div data-testid="android-anchored-menu">{props.children(() => {})}</div>;
  },
}));

vi.mock("../../../components/ui/AndroidScreenHeader", () => ({
  AndroidHeaderIconButton: ({ accessibilityLabel }: { accessibilityLabel: string }) => (
    <button aria-label={accessibilityLabel}>{accessibilityLabel}</button>
  ),
}));

vi.mock("../../../components/ui/Menu", () => ({
  Menu: ({ children }: { children?: ReactNode }) => <div data-testid="legacy-menu">{children}</div>,
}));

vi.mock("../../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));

vi.mock("../../../components/EnvironmentMachineSymbol", () => ({
  ENVIRONMENT_MACHINE_SYMBOLS: { mac: "laptopcomputer", linux: "server.rack", windows: "desktopcomputer" },
}));

vi.mock("../../../native/StackHeader", () => ({
  NativeStackScreenOptions: () => null,
}));

vi.mock("../../layout/native-glass-header-items", () => ({
  withNativeGlassHeaderItem: (item: unknown) => item,
}));

vi.mock("../settings-environment-filter", () => ({
  useSettingsEnvironmentFilter: () => ({
    availableTargets: [
      {
        environmentId: "env-1" as EnvironmentId,
        label: "Mac Studio",
        displayUrl: "mac.local",
        serverConfig: undefined,
      },
    ],
    selectedTargets: [
      {
        environmentId: "env-1" as EnvironmentId,
        label: "Mac Studio",
        displayUrl: "mac.local",
        serverConfig: undefined,
      },
    ],
    selectedIds: null,
    selectAll: mocks.selectAll,
    toggleEnvironment: mocks.toggleEnvironment,
    selectableProjectGroups: [{ key: "proj-1", label: "goat2", archived: false }],
    selectedProjectKey: null,
    selectProject: mocks.selectProject,
  }),
}));

import { AndroidSettingsEnvironmentFilter } from "./SettingsEnvironmentFilterHeader";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("AndroidSettingsEnvironmentFilter", () => {
  let host: HTMLDivElement | null = null;
  let root: ReturnType<typeof createRoot> | null = null;

  afterEach(() => {
    if (root) {
      act(() => root?.unmount());
      root = null;
    }
    host?.remove();
    host = null;
    mocks.selectAll.mockReset();
    mocks.toggleEnvironment.mockReset();
    mocks.selectProject.mockReset();
    mocks.lastActions = [];
  });

  it("uses AndroidAnchoredMenu with localized Environment and Project submenus matching iOS", () => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);

    act(() => {
      root?.render(<AndroidSettingsEnvironmentFilter />);
    });

    expect(host.querySelector('[data-testid="android-anchored-menu"]')).not.toBeNull();
    expect(mocks.lastActions).toHaveLength(2);
    expect(mocks.lastActions[0]?.id).toBe("environments");
    expect(mocks.lastActions[0]?.subactions?.map((a) => a.id)).toEqual(["all", "environment:env-1"]);
    expect(mocks.lastActions[1]?.id).toBe("projects");
    expect(mocks.lastActions[1]?.subactions?.map((a) => a.id)).toEqual([
      "project:all",
      "project:proj-1",
    ]);

    act(() => {
      mocks.lastOnPress?.({ nativeEvent: { event: "environment:env-1" } });
      mocks.lastOnPress?.({ nativeEvent: { event: "project:proj-1" } });
    });
    expect(mocks.toggleEnvironment).toHaveBeenCalledWith("env-1");
    expect(mocks.selectProject).toHaveBeenCalledWith("proj-1");
  });
});
