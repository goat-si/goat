import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

type NodeProps = {
  children?: ReactNode;
  ref?: unknown;
  accessibilityRole?: string;
  accessibilityLabel?: string;
  importantForAccessibility?: string;
  onPress?: () => void;
};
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
// The Android build resolves Menu to Menu.android.tsx.
vi.mock("../../../components/ui/Menu", () => import("../../../components/ui/Menu.android"));
vi.mock("../../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../../components/ui/MenuPopup", () => ({ MenuPopup: () => null }));
vi.mock("../../../components/ui/OverlayPortal", () => ({
  OverlayPortal: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("../../../components/ui/useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => ({ scale: 1, menuWidth: 200, menuItemHeight: 48 }),
}));
vi.mock("../../../lib/backHandler", () => ({ useHardwareBack: () => {} }));
vi.mock("expo-haptics", () => ({ impactAsync: () => undefined, ImpactFeedbackStyle: {} }));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (pick: (state: { isVisible: boolean; height: number }) => unknown) =>
    pick({ isVisible: false, height: 0 }),
}));
vi.mock("../../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../../layout/native-glass-header-items", () => ({
  withNativeGlassHeaderItem: (item: unknown) => item,
}));
vi.mock("../settings-environment-filter", () => ({
  useSettingsEnvironmentFilter: () => ({
    availableTargets: [],
    selectedTargets: [],
    selectedIds: null,
    selectAll: () => {},
    toggleEnvironment: () => {},
    selectableProjectGroups: [],
    selectedProjectKey: null,
    selectProject: () => {},
  }),
}));
import { AndroidSettingsEnvironmentFilter } from "./SettingsEnvironmentFilterHeader";

it("the Android settings scope filter exposes one labelled button node", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<AndroidSettingsEnvironmentFilter />));
  try {
    const buttons = [...container.querySelectorAll<HTMLElement>('[data-role="button"]')].filter(
      (node) => node.parentElement?.closest("[data-hidden]") === null,
    );
    expect(buttons.map((node) => node.dataset.label ?? "")).toEqual([
      "Filter settings environments and projects",
    ]);
    // Trees that also list hidden views (automation dumps) still see one button.
    expect(container.querySelectorAll('[data-role="button"]')).toHaveLength(1);
  } finally {
    act(() => root.unmount());
  }
});
