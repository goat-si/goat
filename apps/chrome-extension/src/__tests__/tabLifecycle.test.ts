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
  });

  it("emits tab_dragged_out human yield when user drags an agent tab out of GOAT group", async () => {
    const h = createLifecycleHarness();
    const tab = await h.manager.openTab("t1", "https://example.com");
    const rawTab = h.tabs.get(tab.externalTabId);
    expect(rawTab).toBeDefined();

    if (rawTab) {
      const draggedTab: chrome.tabs.Tab = { ...rawTab, groupId: -1 };
      h.tabs.set(tab.externalTabId, draggedTab);
      h.manager.handleTabUpdated(tab.externalTabId, { groupId: -1 }, draggedTab);
    }

    expect(h.draggedOutTabs).toEqual([tab.externalTabId]);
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
    guard.setBlockedHosts(["bank.example.com", "*.corp.internal"]);

    expect(guard.checkUrl("https://example.com/path").allowed).toBe(true);
    expect(guard.checkUrl("http://localhost:3000/").allowed).toBe(true);
    expect(guard.checkUrl("file:///tmp/demo.html", { allowFileScheme: false }).allowed).toBe(false);
    expect(guard.checkUrl("file:///tmp/demo.html", { allowFileScheme: true }).allowed).toBe(true);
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
