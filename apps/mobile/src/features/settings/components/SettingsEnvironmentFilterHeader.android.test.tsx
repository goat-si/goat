// @vitest-environment jsdom
import React, { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import type { EnvironmentId } from "@goat2/contracts";

type NodeProps = {
  children?: ReactNode;
  ref?: unknown;
  accessibilityRole?: string;
  accessibilityLabel?: string;
  importantForAccessibility?: string;
  onPress?: () => void;
};

const mocks = vi.hoisted(() => ({
  selectAll: vi.fn(),
  toggleEnvironment: vi.fn(),
  selectProject: vi.fn(),
  lastActions: [] as Array<{
    id?: string;
    title?: string;
    subactions?: Array<{ id?: string; title?: string }>;
  }>,
  lastOnPress: undefined as ((event: { nativeEvent: { event: string } }) => void) | undefined,
}));

vi.mock("react-native", () => {
  const Node = (props: NodeProps) => (
    <div
      ref={props.ref as never}
      data-role={props.accessibilityRole}
      data-label={props.accessibilityLabel}
      data-hidden={props.importantForAccessibility === "no-hide-descendants" ? "" : undefined}
      onClick={props.onPress}
    >
      {props.children}
    </div>
  );
  return { View: Node, Pressable: Node, ScrollView: Node, Platform: { OS: "android" } };
});

vi.mock("../../../i18n/safeGT", () => ({
  useSafeGT: () => (s: string, vars?: Record<string, unknown>) =>
    vars ? s.replace(/\{(\w+)\}/g, (_, k: string) => String(vars[k] ?? "")) : s,
}));

vi.mock("../../../components/ui/AndroidAnchoredMenu", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("../../../components/ui/AndroidAnchoredMenu")>();
  return {
    ...actual,
    AndroidAnchoredMenu: (props: Parameters<typeof actual.AndroidAnchoredMenu>[0]) => {
      mocks.lastActions = props.actions as typeof mocks.lastActions;
      mocks.lastOnPress = props.onPressAction;
      return <actual.AndroidAnchoredMenu {...props} />;
    },
  };
});

vi.mock("../../../components/ui/AndroidScreenHeader", () => ({
  AndroidHeaderIconButton: ({
    accessibilityLabel,
    onPress,
  }: {
    accessibilityLabel: string;
    onPress?: () => void;
  }) => (
    <div data-role="button" data-label={accessibilityLabel} onClick={onPress}>
      {accessibilityLabel}
    </div>
  ),
}));

vi.mock("../../../components/ui/MenuPopup", () => ({ MenuPopup: () => null }));
vi.mock("../../../components/ui/OverlayPortal", () => ({
  OverlayPortal: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("../../../components/ui/useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => ({ scale: 1, menuWidth: 200, menuItemHeight: 48 }),
}));
vi.mock("../../../lib/backHandler", () => ({ useHardwareBack: () => {} }));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (pick: (state: { isVisible: boolean; height: number }) => unknown) =>
    pick({ isVisible: false, height: 0 }),
}));
vi.mock("../../../components/EnvironmentMachineSymbol", () => ({
  ENVIRONMENT_MACHINE_SYMBOLS: {
    mac: "laptopcomputer",
    linux: "server.rack",
    windows: "desktopcomputer",
  },
}));
vi.mock("../../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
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
    mocks.lastOnPress = undefined;
  });

  it("exposes one labelled button node and localized Environment and Project submenus matching iOS", () => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);

    act(() => {
      root?.render(<AndroidSettingsEnvironmentFilter />);
    });

    const buttons = [...host.querySelectorAll<HTMLElement>('[data-role="button"]')].filter(
      (node) => node.parentElement?.closest("[data-hidden]") === null,
    );
    expect(buttons.map((node) => node.dataset.label ?? "")).toEqual([
      "Filter settings environments and projects",
    ]);
    // Trees that also list hidden views (automation dumps) still see one button.
    expect(host.querySelectorAll('[data-role="button"]')).toHaveLength(1);

    expect(mocks.lastActions).toHaveLength(2);
    expect(mocks.lastActions[0]?.id).toBe("environments");
    expect(mocks.lastActions[0]?.subactions?.map((a) => a.id)).toEqual([
      "all",
      "environment:env-1",
    ]);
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
