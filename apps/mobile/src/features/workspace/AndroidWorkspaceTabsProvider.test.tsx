// @vitest-environment jsdom
import type { NavigationState } from "@react-navigation/native";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { AndroidWorkspaceTabsProvider } from "./AndroidWorkspaceTabsProvider";
import { useWorkspaceTabs } from "./WorkspaceTabsContext";

const hidden = vi.hoisted(() => [] as string[]);
vi.mock("react-native", () => ({ Platform: { OS: "android" } }));
vi.mock("./navigation-tabs", () => ({
  useNavigationTabOrder: () => ["bots", "threads", "inbox", "library"],
  useHiddenNavigationTabs: () => hidden,
}));
vi.mock("./android-workspace-tabs", () => ({ androidWorkspaceSettingsOpen: () => false }));

function Selected() {
  return <span>{useWorkspaceTabs()?.state.selectedTab}</span>;
}

it.each([
  [undefined, undefined, false, "bots"],
  [undefined, undefined, true, "threads"],
  [undefined, "threads", false, "threads"],
  [undefined, "library", false, "library"],
  ["GoatBot", undefined, false, "bots"],
  ["Thread", undefined, false, "threads"],
  ["Decisions", undefined, false, "inbox"],
] as const)("starts %s / %s with Bots hidden=%s on %s", (detail, tab, hide, expected) => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  hidden.length = 0;
  if (hide) hidden.push("bots");
  const routes = [{ name: "Home", key: "home", params: { tab } }, ...(detail ? [{ name: detail, key: "page" }] : [])];
  const state = { routes, index: routes.length - 1, key: "root", type: "stack", stale: false, routeNames: routes.map(r => r.name) } as NavigationState;
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    act(() => root.render(<AndroidWorkspaceTabsProvider state={state}><Selected /></AndroidWorkspaceTabsProvider>));
    expect(host.textContent).toBe(expected);
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
