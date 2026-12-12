import type { NavigationState } from "@react-navigation/native";
import { describe, expect, it, vi } from "vite-plus/test";

import { createDeferredNavigation } from "../layout/deferred-navigation";
import type { RootStackNavigation } from "../../lib/root-stack-reset";
import {
  beginWorkspaceTabSelection,
  openWorkspaceTabOnRootStack,
  sameRootStackRoutes,
  unlessTabSelectedSince,
} from "./workspace-tab-switch";

const home = { key: "home", name: "Home" };
const thread = {
  key: "thread",
  name: "Thread",
  params: { environmentId: "env", threadId: "thread-a" },
};
// A sheet presented over the workspace (listed in workspace-overlay-routes).
const sheet = { key: "sheet", name: "ThreadSettingsSheet" };
const available = { thread: () => true, pullRequest: () => true };
const compact = { columns: false, check: available };
const columns = { columns: true, check: available };

function rootStack(routes: readonly { key: string; name: string; params?: object }[], index?: number) {
  const state = {
    key: "root",
    type: "stack",
    stale: false,
    routeNames: ["Home", "Thread", "ThreadSettingsSheet", "Settings"],
    preloadedRoutes: [],
    index: index ?? routes.length - 1,
    routes,
  } as unknown as NavigationState;
  const dispatch = vi.fn();
  const navigation: RootStackNavigation = {
    dispatch,
    getParent: () => undefined,
    getState: () => state,
  };
  const resets = () =>
    dispatch.mock.calls.map(([action]) =>
      (action.payload.routes as { name: string }[]).map((route) => route.name),
    );
  return { navigation, dispatch, resets };
}

describe("switching workspace tabs", () => {
  it("doesn't reset the root stack when the tab shows the routes already on screen", () => {
    // A phone or Android: every tab is a pane of Home, so switching tabs changes no route.
    const phone = rootStack([home]);
    for (const tab of ["threads", "inbox", "library", "bots"] as const) {
      expect(openWorkspaceTabOnRootStack(phone.navigation, tab, {}, compact)).toEqual({
        opened: "home",
        reset: false,
      });
    }
    expect(phone.dispatch).not.toHaveBeenCalled();

    // Columns: going back to Threads while its chat is beside the list, and to a list-only tab
    // from Home, keep the routes too.
    const split = rootStack([home, thread]);
    const selections = { threads: { environmentId: "env", threadId: "thread-a", key: "thread" } };
    expect(openWorkspaceTabOnRootStack(split.navigation, "threads", selections, columns)).toEqual({
      opened: "thread",
      reset: false,
    });
    const listOnly = rootStack([home]);
    expect(openWorkspaceTabOnRootStack(listOnly.navigation, "inbox", selections, columns)?.reset).toBe(
      false,
    );
    // An open sheet stays on top either way.
    const withSheet = rootStack([home, sheet]);
    expect(openWorkspaceTabOnRootStack(withSheet.navigation, "bots", {}, compact)).toEqual({
      opened: "home",
      reset: false,
    });
    expect([split, listOnly, withSheet].flatMap(({ resets }) => resets())).toEqual([]);
  });

  it("still resets when the tab needs other routes", () => {
    const selections = { threads: { environmentId: "env", threadId: "thread-a", key: "thread" } };

    // The chat page opens beside the list once the window has columns.
    const opensDetail = rootStack([home]);
    openWorkspaceTabOnRootStack(opensDetail.navigation, "threads", selections, columns);
    expect(opensDetail.resets()).toEqual([["Home", "Thread"]]);

    // The split view collapses: the page beside the list goes, as Back from a chat does on Android.
    const collapses = rootStack([home, thread]);
    openWorkspaceTabOnRootStack(collapses.navigation, "threads", selections, compact);
    expect(collapses.resets()).toEqual([["Home"]]);

    // A list-only tab drops the chat page; the sheet above it stays.
    const underSheet = rootStack([home, thread, sheet]);
    openWorkspaceTabOnRootStack(underSheet.navigation, "inbox", selections, columns);
    expect(underSheet.resets()).toEqual([["Home", "ThreadSettingsSheet"]]);

    // Routes past the focused one are dropped, as before.
    const pastIndex = rootStack([home, thread], 0);
    openWorkspaceTabOnRootStack(pastIndex.navigation, "bots", {}, compact);
    expect(pastIndex.resets()).toEqual([["Home"]]);

    // Settings replaces the list.
    const settings = rootStack([home]);
    openWorkspaceTabOnRootStack(settings.navigation, "settings", {}, compact);
    expect(settings.resets()).toEqual([["Home", "Settings"]]);
  });

  it("compares routes by key, name and parameters", () => {
    const state = { index: 1, routes: [home, thread] };
    expect(sameRootStackRoutes(state, { index: 1, routes: [{ ...home }, { ...thread }] })).toBe(
      true,
    );
    expect(
      sameRootStackRoutes(state, {
        index: 1,
        routes: [home, { ...thread, params: { ...thread.params, threadId: "thread-b" } }],
      }),
    ).toBe(false);
    expect(sameRootStackRoutes(state, { index: 1, routes: [home, { ...thread, key: "other" }] })).toBe(
      false,
    );
    const nested = { ...thread, state: { index: 0 } };
    expect(sameRootStackRoutes(state, { index: 1, routes: [home, nested] })).toBe(false);
    expect(sameRootStackRoutes(state, { index: 0, routes: [home] })).toBe(false);
  });
});

describe("tab selection generation", () => {
  it("drops a held page once the person picks a tab, and runs it otherwise", async () => {
    const deferral = createDeferredNavigation();
    let release!: () => void;
    deferral.waitFor(new Promise<void>((resolve) => (release = resolve)));
    const opened: string[] = [];
    deferral.run(unlessTabSelectedSince(() => opened.push("held chat")));
    beginWorkspaceTabSelection();
    release();
    await Promise.resolve();
    await Promise.resolve();
    expect(opened).toEqual([]);

    deferral.run(unlessTabSelectedSince(() => opened.push("chat")));
    expect(opened).toEqual(["chat"]);
  });
});
