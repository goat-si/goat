import { describe, expect, it, vi } from "vite-plus/test";

import { NAVIGATION_TAB_ORDER } from "../workspace/navigation-tab-order";
import { openSettings } from "./settings-navigation";

// Account menu > Usage calls openSettings(navigation, "SettingsUsage") from whichever workspace tab is open
// (AccountMenuPopover.tsx). The root stack must then read Home > Settings > Usage, with nothing left above it.
function rootWith(routes: ReadonlyArray<{ readonly name: string; readonly key: string; readonly params?: object }>) {
  const dispatch = vi.fn();
  const state = { key: "root-stack", index: routes.length - 1, routes: [...routes], stale: false as const, type: "stack", routeNames: [] };
  const navigation = { dispatch, getParent: () => undefined, getState: () => state as never };
  return { navigation, dispatch };
}

describe("Account menu > Usage", () => {
  it.each(NAVIGATION_TAB_ORDER)("opens Usage over the %s tab as Home > Settings > Usage", (tab) => {
    const { navigation, dispatch } = rootWith([{ name: "Home", key: "home-1", params: { tab } }]);
    openSettings(navigation, "SettingsUsage");
    const action = dispatch.mock.calls[0]?.[0];
    expect(action).toMatchObject({ type: "RESET", target: "root-stack" });
    expect(action.payload.routes.map((route: { name: string }) => route.name)).toEqual(["Home", "Settings", "SettingsUsage"]);
    expect(action.payload.routes[0]).toEqual({ name: "Home", key: "home-1", params: { tab } });
    expect(action.payload.index).toBe(2);
  });

  it("replaces an open thread or another Settings page instead of stacking Usage on top", () => {
    for (const above of [
      [{ name: "Thread", key: "thread-1", params: { environmentId: "e", threadId: "t" } }],
      [{ name: "Settings", key: "settings-1" }, { name: "SettingsAccount", key: "account-1" }],
    ]) {
      const { navigation, dispatch } = rootWith([{ name: "Home", key: "home-1" }, ...above]);
      openSettings(navigation, "SettingsUsage");
      const routes = dispatch.mock.calls[0]?.[0].payload.routes as Array<{ name: string; key?: string }>;
      expect(routes.map((route) => route.name)).toEqual(["Home", "Settings", "SettingsUsage"]);
    }
  });

  it("keeps an already open Usage page (same key) so reopening it does not rebuild the screen", () => {
    const { navigation, dispatch } = rootWith([
      { name: "Home", key: "home-1" },
      { name: "Settings", key: "settings-1" },
      { name: "SettingsUsage", key: "usage-1" },
    ]);
    openSettings(navigation, "SettingsUsage");
    expect(dispatch.mock.calls[0]?.[0].payload.routes.at(-1)).toMatchObject({ name: "SettingsUsage", key: "usage-1" });
  });
});
