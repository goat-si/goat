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
  extraTabMounted: 0,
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
vi.mock("./WorkspaceNoTabs", () => ({
  WorkspaceNoTabs: () => createElement("div", null, "no-tabs"),
}));
vi.mock("./deferred-workspace-parts.android", () => ({
  DeferredWorkspaceExtraTab: () => {
    mocks.extraTabMounted += 1;
    return createElement("div", { "data-testid": "duplicate-extra-tab" });
  },
}));

import { AndroidWorkspaceSidebar } from "./AndroidWorkspaceSidebar.android";

function selectTab(tab: WorkspaceTab) {
  return workspaceTabsReducer(initialWorkspaceTabsState(), { type: "select", tab });
}

describe("AndroidWorkspaceSidebar.android", () => {
  it("renders bots and threads panes and leaves full-width inbox/library pages to WorkspaceRootScreen", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);

    mocks.extraTabMounted = 0;
    mocks.state = selectTab("threads");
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
    expect(container.querySelector('[data-testid="threads-pane"]')).not.toBeNull();

    mocks.state = selectTab("bots");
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
    expect(container.querySelector('[data-testid="bots-pane"]')).not.toBeNull();

    for (const tab of ["inbox", "library"] as const) {
      mocks.state = selectTab(tab);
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
      expect(container.querySelector('[data-testid="duplicate-extra-tab"]')).toBeNull();
    }

    expect(mocks.extraTabMounted).toBe(0);
    act(() => root.unmount());
  });
});
