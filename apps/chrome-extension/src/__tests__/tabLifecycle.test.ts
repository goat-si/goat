import { describe, expect, it, vi } from "vitest";
import {
  AGENT_TAB_GROUP_TITLE,
  TabLifecycleManager,
  type TabLifecycleChromeApi,
} from "../tabLifecycle.ts";
import { UrlGuard } from "../urlGuard.ts";

function createLifecycleHarness() {
  const urlGuard = new UrlGuard();
  const tabs = new Map<number, chrome.tabs.Tab>();
  const groups = new Map<number, chrome.tabGroups.TabGroup>();
  const opLog: string[] = [];
  const draggedOutTabs: number[] = [];
  let nextTabId = 100;
  let nextGroupId = 500;

  const api: TabLifecycleChromeApi = {
    getTab: async (tabId) => tabs.get(tabId) ?? null,
    queryTabs: async (q) => {
      const list = [...tabs.values()];
      return list.filter((t) => (q.groupId !== undefined ? t.groupId === q.groupId : true));
    },
    createTab: async (props) => {
      const id = nextTabId++;
      const tab: chrome.tabs.Tab = {
        id,
        windowId: props.windowId ?? 1,
        url: props.url ?? "about:blank",
        title: "New Tab",
        active: props.active ?? false,
        pinned: false,
        incognito: false,
        discarded: false,
        groupId: -1,
      };
      tabs.set(id, tab);
      return tab;
    },
    removeTab: async (tabId) => {
      opLog.push(`remove:${tabId}`);
      tabs.delete(tabId);
    },
    discardTab: async (tabId) => {
      opLog.push(`discard:${tabId}`);
      return tabs.get(tabId);
    },
    groupTabs: async (options) => {
      const ids = Array.isArray(options.tabIds) ? options.tabIds : [options.tabIds];
      const gid = options.groupId ?? nextGroupId++;
      if (!groups.has(gid)) {
        groups.set(gid, {
          id: gid,
          windowId: options.createProperties?.windowId ?? 1,
          title: "",
          color: "grey",
          collapsed: false,
        });
      }
      for (const id of ids) {
        const prev = tabs.get(id);
        if (prev) {
          tabs.set(id, { ...prev, groupId: gid });
        }
        opLog.push(`group:${id}->${gid}`);
      }
      return gid;
    },
    ungroupTab: async (tabId) => {
      opLog.push(`ungroup:${tabId}`);
      const prev = tabs.get(tabId);
      if (prev) {
        tabs.set(tabId, { ...prev, groupId: -1 });
      }
    },
    updateTabGroup: async (groupId, props) => {
      const prev = groups.get(groupId) ?? {
        id: groupId,
        windowId: 1,
        color: "grey" as const,
        collapsed: false,
      };
      const updated: chrome.tabGroups.TabGroup = {
        ...prev,
        ...(props.title !== undefined ? { title: props.title } : {}),
        ...(props.color !== undefined ? { color: props.color } : {}),
        ...(props.collapsed !== undefined ? { collapsed: props.collapsed } : {}),
      };
      groups.set(groupId, updated);
      return updated;
    },
    queryTabGroups: async (q) => {
      return [...groups.values()].filter(
        (g) =>
          (q.title === undefined || g.title === q.title) &&
          (q.windowId === undefined || g.windowId === q.windowId),
      );
    },
    getWindow: async (windowId) => ({
      id: windowId,
      focused: true,
      incognito: false,
      state: "normal",
    }),
    isAllowedFileSchemeAccess: async () => false,
  };

  const manager = new TabLifecycleManager(api, urlGuard, {
    emitTabUpdated: () => {},
    emitTabRemoved: () => {},
    onTabDraggedOut: async (tabId) => {
      draggedOutTabs.push(tabId);
    },
    isHeldByPerson: (tabId) => draggedOutTabs.includes(tabId),
  });

  return { manager, urlGuard, tabs, groups, opLog, draggedOutTabs, api };
}

describe("tabLifecycle: Saved-Group safe grouping, pinned skip, claim in-place, and drag-out yield", () => {
  it("serializes concurrent openTab calls into one GOAT group and ungroups BEFORE remove on closeTab", async () => {
    const h = createLifecycleHarness();

    const [t1, t2] = await Promise.all([
      h.manager.openTab("thread-a", "https://example.com/1"),
      h.manager.openTab("thread-a", "https://example.com/2"),
    ]);

    expect(t1.groupId).not.toBeNull();
    expect(t2.groupId).toBe(t1.groupId);
    expect(h.groups.size).toBe(1);
    const group = [...h.groups.values()][0];
    expect(group?.title).toBe(AGENT_TAB_GROUP_TITLE);

    // closeTab MUST call ungroup BEFORE remove (Saved Tab Groups hygiene)
    h.opLog.length = 0;
    await h.manager.closeTab(t1.externalTabId);
    expect(h.opLog).toEqual([`ungroup:${t1.externalTabId}`, `remove:${t1.externalTabId}`]);
    // Only a page no person can have work in is unloaded first, which skips its "leave this page?".
    h.opLog.length = 0;
    await h.manager.closeTab(t2.externalTabId, { unusedByPerson: true });
    expect(h.opLog.slice(-2)).toEqual([`discard:${t2.externalTabId}`, `remove:${t2.externalTabId}`]);
  });

  it("closes the tab it was opening when the host goes away, unless the person or a thread took it", async () => {
    for (const [lostDuring, takenDuring, taken] of [["groupTabs"], ["getWindow"], ["groupTabs", "getWindow", "closed"], ["groupTabs", "groupTabs", { active: true }], ["groupTabs", "ungroupTab", { active: true }], ["groupTabs", "ungroupTab", "held"], ["groupTabs", "groupTabs", "claimed"], ["groupTabs", "ungroupTab", "claimed"], ["groupTabs", "ungroupTab", { groupId: -1 }], ["getWindow", "getWindow", { groupId: -1 }]] as const) {
      const h = createLifecycleHarness();
      let gone: Promise<void> | undefined;
      const before = (name: "groupTabs" | "getWindow" | "ungroupTab", happens: () => unknown): void => {
        const original = h.api[name] as (value: unknown) => Promise<unknown>;
        Object.assign(h.api, { [name]: async (value: unknown) => { await happens(); return original(value); } });
      };
      before(lostDuring, () => { gone = h.manager.handleHostGone(); });
      if (takenDuring) before(takenDuring, () => { const tab = h.tabs.get(100); if (taken === "claimed") return h.manager.claimUserTab({ threadKey: "thread-a", externalTabId: 100 }); if (taken === "closed") return h.tabs.delete(100) && h.manager.handleTabRemoved(100); if (taken === "held") h.draggedOutTabs.push(100); else if (tab) h.tabs.set(100, { ...tab, ...taken }); if (takenDuring === "ungroupTab" && taken !== "held" && "groupId" in taken) throw new Error("Tabs cannot be edited right now (user may be dragging a tab)."); return undefined; });
      const opening = h.manager.openTab("thread-a", "https://example.com/1");
      expect(h.manager.isMakingTab()).toBe(true);
      await expect(opening).rejects.toMatchObject({ code: "disconnected", nothingSent: false });
      await gone;
      expect([h.manager.isMakingTab(), h.tabs.has(100)], `${lostDuring} ${takenDuring}`).toEqual([false, takenDuring !== undefined && taken !== "closed"]);
    }
  });

  it("tries a tab the person is dragging once more, and gives up on any other refusal", async () => {
    vi.useFakeTimers();
    try {
      const h = createLifecycleHarness();
      const { externalTabId } = await h.manager.openTab("thread-a", "https://example.com/1");
      const remove = h.api.removeTab;
      const removeTab = vi.fn(remove).mockRejectedValueOnce(new Error("Tabs cannot be edited right now (user may be dragging a tab)."));
      Object.assign(h.api, { removeTab });
      const closing = h.manager.closeTab(externalTabId);
      await vi.runAllTimersAsync();
      await closing;
      expect([removeTab.mock.calls.length, h.tabs.has(externalTabId)]).toEqual([2, false]);
      const other = await h.manager.openTab("thread-a", "https://example.com/2");
      removeTab.mockRejectedValueOnce(new Error("No tab with id"));
      await expect(h.manager.closeTab(other.externalTabId)).rejects.toThrow("No tab with id");
    } finally {
      vi.useRealTimers();
    }
  });

  it("reports the address a tab has now, not the one an update waited with", async () => {
    const h = createLifecycleHarness();
    const sent: Array<string | undefined> = [];
    const manager = new TabLifecycleManager(h.api, h.urlGuard, { emitTabUpdated: ({ url }) => sent.push(url), emitTabRemoved: () => {}, onTabDraggedOut: async () => {} });
    const { externalTabId } = await manager.openTab("thread-a", "https://example.com/1");
    const seen = h.tabs.get(externalTabId);
    if (!seen) throw new Error("no tab");
    h.tabs.set(externalTabId, { ...seen, url: "https://example.com/2" });
    manager.handleTabUpdated(externalTabId, {}, seen);
    await vi.waitFor(() => expect(sent).toEqual(["https://example.com/2"]));
  });

  it("reports a tracked tab's window state once per change, also after a missed restore or a window Chrome cannot read", async () => {
    const h = createLifecycleHarness();
    let state: chrome.windows.WindowState | "unreadable" = "normal";
    const api: TabLifecycleChromeApi = {
      ...h.api,
      getWindow: async (id) => {
        if (state === "unreadable") throw new Error("No window");
        return { id, focused: false, incognito: false, state };
      },
    };
    const sent: Array<readonly [number, boolean | undefined]> = [];
    const manager = new TabLifecycleManager(api, h.urlGuard, {
      emitTabUpdated: ({ tabId, minimized }) => sent.push([tabId, minimized]),
      emitTabRemoved: () => {},
      onTabDraggedOut: async () => {},
    });
    const { externalTabId } = await manager.openTab("thread-a", "https://example.com/");
    h.tabs.set(900, { id: 900, windowId: 1, url: "https://untracked.example/", active: true, pinned: false, incognito: false });
    const steps = ["normal", "minimized", "minimized", "normal", "maximized", "minimized", "fullscreen"] as const;
    for (const next of steps) {
      state = next;
      await manager.handleWindowsChanged();
    }
    expect(sent).toEqual([false, true, false, true, false].map((minimized) => [externalTabId, minimized]));

    // The host reads a restore that no event announced from a listing or a claim. The next minimize is news again.
    const claim = () => manager.claimUserTab({ threadKey: "thread-b", externalTabId });
    for (const look of [() => manager.listTabs(), claim]) {
      state = "minimized";
      await manager.handleWindowsChanged();
      state = "normal";
      await look();
      sent.length = 0;
      state = "minimized";
      await manager.handleWindowsChanged();
      expect(sent).toEqual([[externalTabId, true]]);
    }

    // No answer about the window is not a restored window.
    sent.length = 0;
    state = "unreadable";
    const seen = h.tabs.get(externalTabId);
    if (!seen) throw new Error("no tab");
    await manager.handleWindowsChanged();
    manager.handleTabUpdated(externalTabId, {}, seen);
    await vi.waitFor(() => expect(sent).toEqual([[externalTabId, undefined]]));
    for (const summary of [await claim(), ...(await manager.listTabs())]) expect(summary).not.toHaveProperty("windowMinimized");
  });

  it("says nothing was opened when the browser refuses to create the tab", async () => {
    const h = createLifecycleHarness();
    Object.assign(h.api, { createTab: () => Promise.reject(new Error("No current window")) });
    const opening = () => h.manager.openTab("thread-a", "https://example.com/");
    await expect(opening()).rejects.toMatchObject({ code: "open_tab_failed", nothingSent: true });
    Object.assign(h.api, { createTab: async () => { void h.manager.handleHostGone(); throw new Error("No current window"); } });
    await expect(opening()).rejects.toMatchObject({ code: "disconnected", nothingSent: true });
  });

  it("keeps committed url separate from pendingUrl and reports live status via getTabSummary", async () => {
    const h = createLifecycleHarness();
    Object.assign(h.api, {
      createTab: async (props: chrome.tabs.CreateProperties) => {
        const tab: chrome.tabs.Tab = {
          id: 777, windowId: 1, url: "", ...(props.url !== undefined ? { pendingUrl: props.url } : {}),
          status: "loading", title: "", active: false, pinned: false, incognito: false, discarded: false, groupId: -1,
        };
        h.tabs.set(777, tab);
        return tab;
      },
    });
    const opened = await h.manager.openTab("thread-slow", "https://slow.example/page");
    expect([opened.url, opened.pendingUrl, opened.status]).toEqual(["about:blank", "https://slow.example/page", "loading"]);
    expect(await h.manager.getTabSummary(777)).toMatchObject({ url: "about:blank", pendingUrl: "https://slow.example/page", status: "loading" });
    const { pendingUrl: _drop, ...prev } = h.tabs.get(777)!;
    h.tabs.set(777, { ...prev, url: "chrome-error://chromewebdata/", status: "complete" });
    expect(await h.manager.getTabSummary(777)).toMatchObject({ url: "chrome-error://chromewebdata/", status: "complete" });
    await expect(h.manager.getTabSummary(9999)).rejects.toMatchObject({ code: "user_owned_tab" });
  });

  it("never groups pinned tabs", async () => {
    const h = createLifecycleHarness();
    const origCreate = h.api.createTab;
    const pinnedApi: TabLifecycleChromeApi = {
      ...h.api,
      createTab: async (props) => {
        const created = await origCreate(props);
        const pinnedTab: chrome.tabs.Tab = { ...created, pinned: true };
        if (created.id !== undefined) h.tabs.set(created.id, pinnedTab);
        return pinnedTab;
      },
    };
    const mgr = new TabLifecycleManager(pinnedApi, h.urlGuard, {
      emitTabUpdated: () => {},
      emitTabRemoved: () => {},
      onTabDraggedOut: async () => {},
    });

    const summary = await mgr.openTab("thread-pin", "https://example.com/pinned");
    expect(summary.pinned).toBe(true);
    expect(summary.groupId).toBeNull();
    expect(h.groups.size).toBe(0);
  });

  it("claims user tabs IN-PLACE without grouping, enforces stale_tab_mention, and refuses unauthorized closeTab", async () => {
    const h = createLifecycleHarness();
    h.tabs.set(77, {
      id: 77,
      windowId: 1,
      url: "https://app.example.com/inbox",
      title: "Inbox",
      active: true,
      pinned: false,
      incognito: false,
      discarded: false,
      groupId: -1,
    });

    // Drift detection fails closed
    await expect(
      h.manager.claimUserTab({
        threadKey: "t1",
        externalTabId: 77,
        expectedUrl: "https://app.example.com/other",
      }),
    ).rejects.toMatchObject({ code: "stale_tab_mention", nothingSent: true });

    await expect(
      h.manager.claimUserTab({
        threadKey: "t1",
        externalTabId: 77,
        expectedOrigin: "https://evil.example.com",
      }),
    ).rejects.toMatchObject({ code: "stale_tab_mention", nothingSent: true });

    await expect(
      h.manager.claimUserTab({
        threadKey: "t1",
        externalTabId: 77,
        expectedTitle: "Wrong Title",
      }),
    ).rejects.toMatchObject({ code: "stale_tab_mention", nothingSent: true });

    // Valid claim keeps tab in-place (zero groupTabs calls)
    const claimed = await h.manager.claimUserTab({
      threadKey: "t1",
      externalTabId: 77,
      expectedUrl: "https://app.example.com/inbox",
      expectedOrigin: "https://app.example.com",
      expectedTitle: "Inbox",
    });
    expect(claimed.groupId).toBeNull();
    expect(claimed.agentOwned).toBe(false);
    expect(h.groups.size).toBe(0);

    // Refuses to close user-owned claimed tab without explicit authorization
    await expect(h.manager.closeTab(77)).rejects.toMatchObject({
      code: "user_owned_tab",
      nothingSent: true,
    });
    expect(h.tabs.has(77)).toBe(true);

    // P1-6: Refuses to close arbitrary untracked user tab even with allowUserOwned: true
    h.tabs.set(88, {
      id: 88,
      windowId: 1,
      url: "https://personal.example.com",
      title: "Personal",
      active: false,
      pinned: false,
      incognito: false,
    });
    await expect(h.manager.closeTab(88)).rejects.toMatchObject({
      code: "user_owned_tab",
      nothingSent: true,
    });
    await expect(h.manager.closeTab(88, { allowUserOwned: true })).rejects.toMatchObject({
      code: "user_owned_tab",
      nothingSent: true,
    });
    expect(h.tabs.has(88)).toBe(true);
  });

  it("P1-7: persists and rehydrates threadByTabId and expectedGroupByTabId across SW restarts", async () => {
    const h = createLifecycleHarness();
    const opened = await h.manager.openTab("thread-persist", "https://example.com/app");
    const snap = h.manager.getSessionSnapshot();
    expect(snap.threadByTabId[String(opened.externalTabId)]).toBe("thread-persist");
    expect(snap.expectedGroupByTabId[String(opened.externalTabId)]).toBe(opened.groupId);

    // Recreate TabLifecycleManager simulating a fresh SW startup and rehydrate
    const draggedAfterRestart: number[] = [];
    const restored = new TabLifecycleManager(h.api, h.urlGuard, {
      emitTabUpdated: () => {},
      emitTabRemoved: () => {},
      onTabDraggedOut: async (tabId) => {
        draggedAfterRestart.push(tabId);
      },
    });
    restored.rehydrate(snap);
    expect(restored.getTabIdsForThread("thread-persist")).toEqual([opened.externalTabId]);

    const raw = h.tabs.get(opened.externalTabId);
    if (raw) {
      const dragged: chrome.tabs.Tab = { ...raw, groupId: -1 };
      h.tabs.set(opened.externalTabId, dragged);
      restored.handleTabUpdated(opened.externalTabId, { groupId: -1 }, dragged);
    }
    await vi.waitFor(() => expect(draggedAfterRestart).toEqual([opened.externalTabId]));
  });

  it("emits tab_dragged_out human yield when user drags an agent tab out of GOAT group", async () => {
    const h = createLifecycleHarness();
    const tab = await h.manager.openTab("t1", "https://example.com");
    const rawTab = h.tabs.get(tab.externalTabId);
    expect(rawTab).toBeDefined();

    if (rawTab) {
      const draggedTab: chrome.tabs.Tab = { ...rawTab, groupId: -1 };
      // An update from before the grouping, handled after it, is no drag.
      h.manager.handleTabUpdated(tab.externalTabId, { status: "loading" }, draggedTab);
      await new Promise(setImmediate);
      expect(h.draggedOutTabs).toEqual([]);
      h.tabs.set(tab.externalTabId, draggedTab);
      h.manager.handleTabUpdated(tab.externalTabId, { groupId: -1 }, draggedTab);
    }

    await vi.waitFor(() => expect(h.draggedOutTabs).toEqual([tab.externalTabId]));
  });

  it("listTabs excludes incognito and restricted URLs and never attaches debugger", async () => {
    const h = createLifecycleHarness();
    const groupSpy = vi.spyOn(h.api, "groupTabs");
    h.tabs.set(1, {
      id: 1,
      windowId: 1,
      url: "https://example.com",
      title: "Public",
      active: true,
      pinned: false,
      incognito: false,
    });
    h.tabs.set(2, {
      id: 2,
      windowId: 2,
      url: "https://example.com/secret",
      title: "Incognito",
      active: false,
      pinned: false,
      incognito: true,
    });
    h.tabs.set(3, {
      id: 3,
      windowId: 1,
      url: "chrome://settings",
      title: "Settings",
      active: false,
      pinned: false,
      incognito: false,
    });
    h.tabs.set(4, {
      id: 4,
      windowId: 1,
      url: "https://chromewebstore.google.com/detail/xyz",
      title: "Web Store",
      active: false,
      pinned: false,
      incognito: false,
    });

    const list = await h.manager.listTabs();
    expect(list.map((t) => t.externalTabId)).toEqual([1]);
    expect(groupSpy).not.toHaveBeenCalled();
  });
});

describe("urlGuard: dual-side fail-closed URL, SSRF, CWS, UNC, blocked-hosts, and incognito guard", () => {
  it("blocks restricted schemes, extension stores, SSRF/metadata/IPv4-mapped IPv6, UNC, incognito, and blocked_browser_hosts", () => {
    const guard = new UrlGuard();
    guard.setBlockedHosts(["bank.example.com", "*.corp.internal", "strict.example:443", "[::1]:8080"]);

    expect(guard.checkUrl("https://example.com/path").allowed).toBe(true);
    // User-reachable local/VPN sites work seamlessly unless blocked by policy or GOAT self-origin.
    expect(guard.checkUrl("http://localhost:3000/").allowed).toBe(true);
    expect(guard.checkUrl("http://localhost:4000/").allowed).toBe(true);
    expect(guard.checkUrl("http://localhost:3873/")).toMatchObject({
      allowed: false,
      code: "blocked_host",
      nothingSent: true,
    });
    expect(guard.checkUrl("https://app.trygoat.ai/")).toMatchObject({
      allowed: false,
      code: "blocked_host",
      nothingSent: true,
    });
    expect(guard.checkUrl("file:///tmp/demo.html", { allowFileScheme: false }).allowed).toBe(false);
    expect(guard.checkUrl("file:///tmp/demo.html", { allowFileScheme: true }).allowed).toBe(true);
    // P1-3: Backslash and host-only file:// UNC forms MUST be blocked even with allowFileScheme: true
    expect(
      guard.checkUrl("file://evil.com\\share\\secret.txt", { allowFileScheme: true }),
    ).toMatchObject({ allowed: false, code: "restricted_url", nothingSent: true });
    expect(guard.checkUrl("file://evil.com", { allowFileScheme: true })).toMatchObject({
      allowed: false,
      code: "restricted_url",
      nothingSent: true,
    });
    // P1-3: checkTab rejects tabs whose pendingUrl navigates toward a blocked/restricted URL
    expect(
      guard.checkTab({
        url: "https://example.com/safe",
        pendingUrl: "http://169.254.169.254/latest/meta-data/",
        incognito: false,
      }),
    ).toMatchObject({ allowed: false, code: "blocked_host", nothingSent: true });
    expect(
      guard.checkTab({
        url: "https://example.com/safe",
        pendingUrl: "chrome://settings",
        incognito: false,
      }),
    ).toMatchObject({ allowed: false, code: "restricted_url", nothingSent: true });
    // P2-6: Default-port and bracketed IPv6-with-port rules match accurately
    expect(guard.checkUrl("https://strict.example/login")).toMatchObject({
      allowed: false,
      code: "blocked_host",
      nothingSent: true,
    });
    expect(guard.checkUrl("http://strict.example/login").allowed).toBe(true);
    expect(guard.checkUrl("http://[::1]:8080/admin")).toMatchObject({
      allowed: false,
      code: "blocked_host",
      nothingSent: true,
    });
    expect(guard.checkUrl("https://example.com", { incognito: true })).toMatchObject({
      allowed: false,
      code: "restricted_url",
      nothingSent: true,
    });

    const blockedRestricted = [
      "chrome://settings",
      "chrome-extension://abcdefghijklmnopabcdefghijklmnop/popup.html",
      "devtools://devtools/bundled/inspector.html",
      "edge://settings",
      "brave://rewards",
      "opera://settings",
      "vivaldi://about",
      "about:settings",
      "javascript:alert(1)",
      "data:text/html,<h1>hi</h1>",
      "blob:https://example.com/1234",
      "view-source:https://example.com",
      "https://chromewebstore.google.com/detail/abc",
      "https://chrome.google.com/webstore/category/extensions",
      "https://microsoftedge.microsoft.com/addons/detail/abc",
      "\\\\fileserver\\share\\doc.pdf",
      "file://fileserver/share/doc.pdf",
    ];
    for (const url of blockedRestricted) {
      expect(guard.checkUrl(url), `expected restricted: ${url}`).toMatchObject({
        allowed: false,
        code: "restricted_url",
        nothingSent: true,
      });
    }

    const blockedHosts = [
      "http://169.254.169.254/latest/meta-data/",
      "http://metadata.google.internal/computeMetadata/v1/",
      "http://[fe80::1]/",
      "http://[::ffff:127.0.0.1]:8080/",
      "http://[::ffff:169.254.169.254]/",
      "https://bank.example.com/login",
      "https://sub.bank.example.com/",
      "https://jira.corp.internal/browse/GOAT-1",
    ];
    for (const url of blockedHosts) {
      expect(guard.checkUrl(url), `expected blocked_host: ${url}`).toMatchObject({
        allowed: false,
        code: "blocked_host",
        nothingSent: true,
      });
    }
  });
});
