import { isDuoDevice, type DeviceType } from "../../lib/device-type";
import type { Layout } from "../../lib/layout";
import type { NativeLayoutMetrics } from "../../lib/reserved-regions";
import {
  NAVIGATION_TAB_ORDER,
  navigationCustomizationAvailable,
  resolveNavigationTabOrder,
  type NavigationTab,
} from "./navigation-tab-order";

export function resolveWorkspaceTabOrder(saved: readonly unknown[] | undefined) {
  return navigationCustomizationAvailable()
    ? resolveNavigationTabOrder(saved)
    : NAVIGATION_TAB_ORDER;
}

export type WorkspaceTab = NavigationTab;
/** Lists with their own search: the searchable tabs, Settings, and pushed Pull requests. */
export type WorkspaceSearchTab = WorkspaceTab | "settings" | "pullRequests";
export type WorkspaceSearchMode = "resting" | "active" | "expanded";

/** Settings, Bots and Threads pair a list with a detail column; Inbox and Library are single pages. */
export function workspaceUsesColumns(tab: WorkspaceTab, settingsOpen = false) {
  return settingsOpen || tab === "threads" || tab === "bots";
}

export interface WorkspaceTabState {
  readonly query: string;
  readonly searchMode: WorkspaceSearchMode;
  readonly scrollOffset: number;
  readonly searchEntryOffset: number;
}

export interface WorkspaceTabsState {
  readonly selectedTab: WorkspaceTab;
  readonly selectionRevision: number;
  readonly tabs: Readonly<Record<WorkspaceSearchTab, WorkspaceTabState>>;
}

function emptyTab(): WorkspaceTabState {
  return { query: "", searchMode: "resting", scrollOffset: 0, searchEntryOffset: 0 };
}

/** The list a workspace page belongs to. */
export function workspaceTabOf(routeName: string | undefined): WorkspaceTab {
  if (routeName === "GoatBot") return "bots";
  if (routeName === "Decisions") return "inbox";
  return "threads";
}

export function initialWorkspaceTabsState(
  selectedTab: WorkspaceTab = "bots",
): WorkspaceTabsState {
  return {
    selectedTab,
    selectionRevision: 0,
    tabs: {
      bots: emptyTab(),
      threads: emptyTab(),
      inbox: emptyTab(),
      library: emptyTab(),
      pullRequests: emptyTab(),
      settings: emptyTab(),
    },
  };
}

export type WorkspaceTabsAction =
  | { readonly type: "select"; readonly tab: WorkspaceTab }
  | { readonly type: "search"; readonly tab?: WorkspaceSearchTab }
  | { readonly type: "query"; readonly query: string; readonly tab?: WorkspaceSearchTab }
  | { readonly type: "expand"; readonly tab?: WorkspaceSearchTab }
  | { readonly type: "cancel"; readonly tab?: WorkspaceSearchTab; readonly scrollToTop?: boolean }
  | { readonly type: "scroll"; readonly tab: WorkspaceSearchTab; readonly offset: number };

export function workspaceTabsReducer(
  state: WorkspaceTabsState,
  action: WorkspaceTabsAction,
): WorkspaceTabsState {
  if (action.type === "select")
    return action.tab === state.selectedTab
      ? state
      : {
          ...state,
          selectedTab: action.tab,
          selectionRevision: state.selectionRevision + 1,
        };
  const tab = action.tab ?? state.selectedTab;
  if (
    tab !== "threads" &&
    tab !== "bots" &&
    tab !== "library" &&
    tab !== "pullRequests" &&
    tab !== "settings"
  )
    return state;
  const current = state.tabs[tab];
  let next: WorkspaceTabState;
  switch (action.type) {
    case "search":
      next = {
        ...current,
        searchMode: "active",
        searchEntryOffset:
          current.searchMode === "resting" ? current.scrollOffset : current.searchEntryOffset,
      };
      break;
    case "query":
      next = { ...current, query: action.query };
      break;
    case "expand":
      if (current.searchMode === "resting") return state;
      next = { ...current, searchMode: "expanded" };
      break;
    case "cancel":
      next = {
        ...current,
        query: "",
        searchMode: "resting",
        scrollOffset: action.scrollToTop ? 0 : current.searchEntryOffset,
        searchEntryOffset: action.scrollToTop ? 0 : current.searchEntryOffset,
      };
      break;
    case "scroll":
      if (current.scrollOffset === action.offset) return state;
      next = { ...current, scrollOffset: action.offset };
      break;
  }
  return { ...state, tabs: { ...state.tabs, [tab]: next } };
}

/**
 * iOS 27's integrated search X closes the field with only a blur, leaving `expanded`.
 * An empty one has nothing to restore, except where the caller keeps it open (the Duo).
 */
export function shouldRestoreNativeSearch(tab: WorkspaceTabState, keepsEmptySearchOpen: boolean) {
  if (tab.searchMode === "resting") return false;
  return tab.searchMode === "active" || tab.query !== "" || keepsEmptySearchOpen;
}

export const WORKSPACE_TOOLBAR = { height: 48, expandedGap: 10, edge: 16, gap: 8 };
export const WORKSPACE_DOCK = { height: 48, tabsWidth: 176, gap: 12, bottomGap: 6 };
/** The compact floating tab bar's height above the bottom safe area. */
export const COMPACT_WORKSPACE_DOCK_HEIGHT = 64;

export function workspaceDockBottomClearance(input: {
  readonly bottomInset: number;
  readonly keyboardHeight: number;
}) {
  return COMPACT_WORKSPACE_DOCK_HEIGHT + Math.max(input.bottomInset, input.keyboardHeight) + 16;
}

/** Clearance height for lists scrolling above the Muse floating bottom card. */
export function museDockBottomClearance(input: {
  readonly bottomInset: number;
  readonly showsComposer: boolean;
}) {
  return Math.max(input.bottomInset, 12) + (input.showsComposer ? 124 : 74) + 12;
}

/**
 * Computes workspace tab list bottom clearance for both the floating Muse dock (iOS and Android
 * phones) and docked tablet/split-view chrome (iPad floating/sidebar tab bar and Android rail).
 */
export function resolveWorkspaceTabBottomClearance(input: {
  readonly platform: string;
  readonly bottomInset: number;
  readonly showsComposer: boolean;
  readonly usesFloatingDock?: boolean | undefined;
  readonly keyboardVisible?: boolean | undefined;
  readonly workspaceBottomClearance?: number | undefined;
}): number {
  if (input.platform === "android") {
    if (input.usesFloatingDock) {
      return input.keyboardVisible
        ? 16
        : museDockBottomClearance({
            bottomInset: input.bottomInset,
            showsComposer: input.showsComposer,
          });
    }
    return input.workspaceBottomClearance ?? Math.max(input.bottomInset, 16);
  }
  if (
    input.usesFloatingDock === false &&
    input.workspaceBottomClearance !== undefined &&
    input.workspaceBottomClearance > 0
  ) {
    return input.workspaceBottomClearance;
  }
  return museDockBottomClearance({
    bottomInset: input.bottomInset,
    showsComposer: input.showsComposer,
  });
}

/**
 * Target tab when pressing hardware Back from a non-home workspace tab on Android:
 * prefers Bots when enabled, otherwise the first enabled tab, or null when already there.
 */
export function androidFallbackBackTab(
  enabled: readonly WorkspaceTab[],
  currentTab: WorkspaceTab,
): WorkspaceTab | null {
  const fallback = enabled.includes("bots") ? "bots" : enabled[0];
  if (!fallback || currentTab === fallback) return null;
  return fallback;
}

/**
 * Resolves what Android hardware Back should do when a workspace tab has an inline search bar.
 */
export function androidInlineSearchBackAction(input: {
  readonly platform: string;
  readonly searchOpen: boolean;
  readonly keyboardVisible: boolean;
}): "dismiss-keyboard" | "close-search" | "ignore" {
  if (input.platform !== "android" || !input.searchOpen) return "ignore";
  return input.keyboardVisible ? "dismiss-keyboard" : "close-search";
}

export function workspaceSearchBottomClearance(input: {
  readonly bottomInset: number;
  readonly bottomBarInset?: number;
  readonly keyboardHeight: number;
}) {
  const bottom = input.bottomBarInset ?? Math.max(input.bottomInset, 12);
  // AboveKeyboard lifts the field to an 8-point gap above the keyboard.
  return (
    Math.max(bottom, input.keyboardHeight > 0 ? input.keyboardHeight + 8 : 0) +
    WORKSPACE_TOOLBAR.height +
    16
  );
}

export function workspaceToolbarHeight(mode: WorkspaceSearchMode): number {
  return mode === "expanded"
    ? WORKSPACE_TOOLBAR.height * 2 + WORKSPACE_TOOLBAR.expandedGap
    : WORKSPACE_TOOLBAR.height;
}

export const NATIVE_WORKSPACE_TAB_SLOTS = [
  "first",
  "second",
  "third",
  "fourth",
  "settings",
] as const;

export function workspaceTabForNativeSlot(order: readonly WorkspaceTab[], slot: string) {
  if (slot === "settings") return "settings";
  const index = NATIVE_WORKSPACE_TAB_SLOTS.findIndex((candidate) => candidate === slot);
  return order[index] ?? null;
}

export interface WorkspaceChromeInput {
  readonly platform: string;
  readonly deviceType: DeviceType;
  readonly layout: Pick<Layout, "usesSplitView" | "primarySidebarOverlaysContent">;
  readonly nativeWorkspace?: boolean | undefined;
  readonly verticalBarEdge?: NativeLayoutMetrics["verticalBarEdge"] | undefined;
  readonly selectedTab?: WorkspaceTab | undefined;
  readonly settingsOpen?: boolean | undefined;
  readonly tabsHidden?: boolean | undefined;
}

export interface WorkspaceChromeResolution {
  readonly sidebarTabs: "picker" | "toolbar" | null;
  readonly compactTabs: boolean;
  readonly systemTabBar: boolean;
  readonly usesMuseDock: boolean;
  readonly showsNativeTabsSidebarBar: boolean;
  readonly showsRootSidebarBar: boolean;
  readonly compactSidebarTabs: boolean;
  readonly centeredJsSplitBar: boolean;
  readonly androidRail: boolean;
}

/**
 * Single production authority for mutually exclusive workspace navigation chrome across iPhone,
 * iPad (native split, JS split, narrow Slide Over), Android (phone dock vs foldable/tablet rail),
 * and dual-screen Duo postures. Kept React-Native-free so Tier 0 Node contract tests exercise the
 * exact runtime logic without mocks.
 */
export function resolveWorkspaceChrome(input: WorkspaceChromeInput): WorkspaceChromeResolution {
  const { platform, deviceType, layout } = input;
  const verticalBarEdge = input.verticalBarEdge ?? "none";
  const isWorkspacePage =
    input.selectedTab !== undefined &&
    !workspaceUsesColumns(input.selectedTab, input.settingsOpen ?? false);

  const sidebarTabs: "picker" | "toolbar" | null =
    platform !== "ios" || !layout.usesSplitView || isWorkspacePage || deviceType === "pad"
      ? null
      : deviceType === "duo-unfolded" && verticalBarEdge === "none"
        ? "picker"
        : verticalBarEdge === "none"
          ? "toolbar"
          : null;

  const compactTabs =
    platform === "ios" &&
    deviceType !== "pad" &&
    !layout.usesSplitView &&
    !isDuoDevice(deviceType);

  const systemTabBar =
    platform === "ios" &&
    deviceType !== "pad" &&
    !layout.primarySidebarOverlaysContent &&
    sidebarTabs === null &&
    !compactTabs;

  const androidRail = platform === "android" && layout.usesSplitView;

  const usesMuseDock =
    platform === "android"
      ? !layout.usesSplitView
      : !layout.usesSplitView && !isDuoDevice(deviceType) && deviceType !== "pad";

  const showsNativeTabsSidebarBar =
    platform === "ios" &&
    !input.tabsHidden &&
    !compactTabs &&
    (deviceType === "pad" || (layout.primarySidebarOverlaysContent && isWorkspacePage));

  const showsRootSidebarBar =
    platform === "ios" &&
    deviceType !== "pad" &&
    deviceType !== "phone" &&
    sidebarTabs === "picker";

  const compactSidebarTabs = deviceType === "phone" || !layout.usesSplitView;
  const centeredJsSplitBar = !input.nativeWorkspace && deviceType === "pad";

  return {
    sidebarTabs,
    compactTabs,
    systemTabBar,
    usesMuseDock,
    showsNativeTabsSidebarBar,
    showsRootSidebarBar,
    compactSidebarTabs,
    centeredJsSplitBar,
    androidRail,
  };
}
