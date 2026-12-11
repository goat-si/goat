import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import {
  initialWorkspaceTabsState,
  workspaceTabsReducer,
  type WorkspaceTab,
  type WorkspaceTabsState,
} from "./workspace-tabs-state";

const mocks = vi.hoisted(() => ({
  state: undefined as WorkspaceTabsState | undefined,
  accountMenuOpen: false,
  inboxOpenMenu: undefined as (() => void) | undefined,
  libraryOpenMenu: undefined as (() => void) | undefined,
}));

vi.mock("react-native", () => ({
  View: ({ children, style }: { children?: ReactNode; style?: unknown }) =>
    createElement("div", { "data-style": JSON.stringify(style) }, children),
}));
vi.mock("./WorkspaceTabsContext", () => ({
  useWorkspaceTabs: () => ({ state: mocks.state, dispatch: () => undefined }),
}));
vi.mock("./navigation-tabs", () => ({
  useEnabledNavigationTabs: () => ["bots", "threads", "inbox", "library"],
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeAppearance: "light",
    themeId: "default",
    systemColorsActive: false,
  }),
}));
vi.mock("./WorkspaceNoTabs", () => ({ WorkspaceNoTabs: () => createElement("div", null, "no-tabs") }));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("./AccountMenuPopover", () => ({
  AccountMenuPopover: (props: { readonly open: boolean; readonly onClose: () => void }) => {
    mocks.accountMenuOpen = props.open;
    return props.open ? createElement("div", { "data-testid": "account-menu-open" }) : null;
  },
}));
vi.mock("./InboxTabScreen", () => ({
  InboxTabScreen: (props: { readonly onOpenAccountMenu: () => void }) => {
    mocks.inboxOpenMenu = props.onOpenAccountMenu;
    return createElement("div", { "data-testid": "inbox-tab-screen" }, "InboxTabScreen");
  },
}));
vi.mock("./LibraryTabScreen", () => ({
  LibraryTabScreen: (props: { readonly onOpenAccountMenu: () => void }) => {
    mocks.libraryOpenMenu = props.onOpenAccountMenu;
    return createElement("div", { "data-testid": "library-tab-screen" }, "LibraryTabScreen");
  },
}));

// Vitest's require() does not resolve .tsx; Metro does. Render the real extra tab through ESM here.
vi.mock("./deferred-workspace-parts.android", async () => ({
  DeferredWorkspaceExtraTab: (await import("./WorkspaceExtraTab")).WorkspaceExtraTab,
}));

import { AndroidWorkspaceSidebar } from "./AndroidWorkspaceSidebar.android";

function selectTab(tab: WorkspaceTab) {
  return workspaceTabsReducer(initialWorkspaceTabsState(), { type: "select", tab });
}

describe("AndroidWorkspaceSidebar.android", () => {
  it("renders InboxTabScreen for inbox and LibraryTabScreen for library instead of a blank View", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);

    mocks.state = selectTab("inbox");
    mocks.accountMenuOpen = false;
    await act(async () => {
      root.render(
        <AndroidWorkspaceSidebar
          bots={<div data-testid="bots-pane" />}
          onRequestVisibility={() => {}}
          selectedPullRequestKey={null}
        >
          <div data-testid="threads-pane" />
        </AndroidWorkspaceSidebar>,
      );
    });
    expect(container.querySelector('[data-testid="inbox-tab-screen"]')).not.toBeNull();

    // Opening account menu from InboxTabScreen toggles AccountMenuPopover
    expect(mocks.accountMenuOpen).toBe(false);
    await act(async () => {
      mocks.inboxOpenMenu?.();
    });
    expect(mocks.accountMenuOpen).toBe(true);
    expect(container.querySelector('[data-testid="account-menu-open"]')).not.toBeNull();

    mocks.state = selectTab("library");
    await act(async () => {
      root.render(
        <AndroidWorkspaceSidebar
          bots={<div data-testid="bots-pane" />}
          onRequestVisibility={() => {}}
          selectedPullRequestKey={null}
        >
          <div data-testid="threads-pane" />
        </AndroidWorkspaceSidebar>,
      );
    });
    expect(container.querySelector('[data-testid="library-tab-screen"]')).not.toBeNull();

    act(() => root.unmount());
  });
});
