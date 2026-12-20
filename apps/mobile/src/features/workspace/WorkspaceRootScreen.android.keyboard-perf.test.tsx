// @vitest-environment jsdom
import { act, createElement, useContext, useSyncExternalStore, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

import { initialWorkspaceTabsState } from "./workspace-tabs-state";

const mocks = vi.hoisted(() => ({
  keyboardVisible: false,
  keyboardListeners: new Set<() => void>(),
  paneRenders: 0,
  clearances: [] as number[],
}));

vi.mock("./WorkspaceExtraTab", () => ({ WorkspaceExtraTab: () => null }));
vi.mock("../terminal/NewTerminalSheet", () => ({ NewTerminalSheet: () => null }));
vi.mock("react-native", () => ({
  BackHandler: { addEventListener: () => ({ remove: () => undefined }) },
  View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
}));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({ setParams: () => undefined }),
}));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (selector: (s: { isVisible: boolean }) => unknown) =>
    useSyncExternalStore(
      (listener) => {
        mocks.keyboardListeners.add(listener);
        return () => mocks.keyboardListeners.delete(listener);
      },
      () => selector({ isVisible: mocks.keyboardVisible }),
    ),
}));
vi.mock("react-native-safe-area-context", async () => {
  const { createContext } = await import("react");
  return {
    SafeAreaInsetsContext: createContext({ top: 0, right: 0, bottom: 0, left: 0 }),
    useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 24, left: 0 }),
  };
});
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({ layout: { usesSplitView: false }, startNewTask: () => {} }),
}));
vi.mock("../layout/WorkspaceEmptyDetail", () => ({ WorkspaceEmptyDetail: () => null }));
vi.mock("./useSelectWorkspaceTab", () => ({ useSelectWorkspaceTab: () => () => undefined }));
const workspace = { state: initialWorkspaceTabsState(), dispatch: () => undefined };
vi.mock("./WorkspaceTabsContext", async () => {
  const { createContext } = await import("react");
  return { WorkspaceTabsContext: createContext(null), useWorkspaceTabs: () => workspace };
});
vi.mock("./navigation-tabs", () => ({
  useEnabledNavigationTabs: () => ["bots", "threads", "inbox", "library"],
}));
vi.mock("./AccountMenuPopover", () => ({ AccountMenuPopover: () => null }));
vi.mock("./loadBotsTab.android", () => ({ DeferredBotsTabScreen: () => null, loadBotsTabScreen: vi.fn() }));
vi.mock("./WorkspaceNoTabs", () => ({ WorkspaceNoTabs: () => null }));
vi.mock("./WorkspaceTabPanes", () => ({
  WorkspaceTabPanes: () => {
    mocks.paneRenders += 1;
    return null;
  },
}));
vi.mock("./ThreadsTabHeader", () => ({ ThreadsTabHeader: () => null }));
vi.mock("./WorkspaceTabHeader", () => ({
  WorkspaceTabHeader: ({ title }: { title: ReactNode }) => title,
  WorkspaceTabHeaderTitle: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("./WorkspaceMuseDock", async () => {
  const { WorkspaceFloatingDockClearanceContext } = await import(
    "./workspace-bottom-clearance-context"
  );
  return {
    WorkspaceMuseDock: () => {
      mocks.clearances.push(useContext(WorkspaceFloatingDockClearanceContext) as number);
      return null;
    },
    museDockBottomClearance: () => 148,
  };
});
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeAppearance: "light",
    themeId: "default",
    systemColorsActive: false,
  }),
}));
vi.mock("../home/deferredHomeRouteScreen", () => ({ HomeRouteScreen: () => null }));

import { WorkspaceRootScreen } from "./WorkspaceRootScreen.android";

function setKeyboardVisible(visible: boolean) {
  mocks.keyboardVisible = visible;
  for (const listener of [...mocks.keyboardListeners]) listener();
}

it("re-renders only the clearance consumers, not the tab panes, when the keyboard shows or hides", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () => root.render(createElement(WorkspaceRootScreen)));
    const panesAfterMount = mocks.paneRenders;
    expect(panesAfterMount).toBeGreaterThan(0);
    expect(mocks.clearances.at(-1)).toBe(148);

    await act(async () => setKeyboardVisible(true));
    expect(mocks.clearances.at(-1)).toBe(16);
    await act(async () => setKeyboardVisible(false));
    expect(mocks.clearances.at(-1)).toBe(148);

    expect(mocks.paneRenders).toBe(panesAfterMount);
  } finally {
    await act(async () => root.unmount());
  }
});
