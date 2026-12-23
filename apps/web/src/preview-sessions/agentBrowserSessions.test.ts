import { afterEach, expect, it } from "vitest";
import { isAgentBrowserTabClosed, useAgentBrowserSessions } from "./agentBrowserSessions.ts";

afterEach(() => {
  useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
});

it("syncs live URL and title via updateUrl by runtimeTabId or tabId and skips no-op updates", () => {
  const runtimeTabId = JSON.stringify(["goat2-local", "thread-1", null, "tab-1"]);
  useAgentBrowserSessions.getState().open({
    environmentId: "goat2-local",
    threadId: "thread-1",
    tabId: "tab-1",
    runtimeTabId,
    url: "https://example.com/",
  });

  useAgentBrowserSessions.getState().updateUrl(runtimeTabId, "https://www.naver.com/", "NAVER");
  expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]).toMatchObject({
    url: "https://www.naver.com/",
    title: "NAVER",
  });

  const snapshotBeforeNoop = useAgentBrowserSessions.getState().sessions;
  useAgentBrowserSessions.getState().updateUrl("tab-1", "https://www.naver.com/", "NAVER");
  expect(useAgentBrowserSessions.getState().sessions).toBe(snapshotBeforeNoop);

  // Transient empty/null URL does not wipe the last known URL.
  useAgentBrowserSessions.getState().updateUrl("tab-1", "");
  expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]?.url).toBe("https://www.naver.com/");

  useAgentBrowserSessions.getState().updateUrl("tab-1", "https://news.naver.com/");
  expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]?.url).toBe("https://news.naver.com/");
});

it("records closed tabs for immediate eviction and clears them if the same tabId reopens", () => {
  const runtimeTabId = JSON.stringify(["goat2-local", "thread-1", null, "tab-1"]);
  useAgentBrowserSessions.getState().open({
    environmentId: "goat2-local",
    threadId: "thread-1",
    tabId: "tab-1",
    runtimeTabId,
    url: "https://example.com/",
  });

  useAgentBrowserSessions.getState().close(runtimeTabId);
  expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]).toBeUndefined();
  expect(isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "thread-1", "tab-1")).toBe(true);
  expect(isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "thread-1", runtimeTabId)).toBe(true);
  expect(isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "thread-2", "tab-1")).toBe(false);

  // Re-opening clears the closed tombstone.
  useAgentBrowserSessions.getState().open({
    environmentId: "goat2-local",
    threadId: "thread-1",
    tabId: "tab-1",
    runtimeTabId,
    url: "https://naver.com/",
  });
  expect(isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "thread-1", "tab-1")).toBe(false);
});

it("scopes a host close event to its thread, including a tab not yet opened locally", () => {
  const runtimeTabId = JSON.stringify(["goat2-local", "thread-2", null, "tab-1"]);
  useAgentBrowserSessions.getState().open({ environmentId: "goat2-local", threadId: "thread-2", tabId: "tab-1", runtimeTabId, url: null });
  useAgentBrowserSessions.getState().close("tab-1", "thread-1");
  expect(isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "thread-1", "tab-1")).toBe(true);
  expect(isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "thread-2", "tab-1")).toBe(false);
  expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]).toBeDefined();
});

it("a tab the agent gave back shows again once the host reports it in use", () => {
  const runtimeTabId = JSON.stringify(["goat2-local", "thread-1", null, "mine"]);
  const closed = () => isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "thread-1", runtimeTabId);
  useAgentBrowserSessions.getState().close(runtimeTabId, "thread-1");
  useAgentBrowserSessions.getState().close(JSON.stringify(["goat2-local", "thread-1", null, "other"]), "thread-1");
  expect(closed()).toBe(true);
  useAgentBrowserSessions.getState().reopened(runtimeTabId, "thread-2");
  useAgentBrowserSessions.getState().reopened(runtimeTabId, "thread-1");
  expect(closed()).toBe(false);
  expect(isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "thread-1", "other")).toBe(true);
});
