// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";

type AgentTabListener = (
  request:
    | { action: "open"; threadKey: string; tabId: string; url: string }
    | { action: "close"; threadKey: string; tabId: string },
) => void;
type StateListener = (tabId: string, state: unknown) => void;

const listeners = vi.hoisted(() => ({
  agentTabs: new Set<AgentTabListener>(),
  states: new Set<StateListener>(),
}));

vi.mock("../../../components/preview/previewBridge", () => ({
  previewBridge: {
    setForwardedShortcuts: async () => undefined,
    onStateChange: (fn: StateListener) => {
      listeners.states.add(fn);
      return () => listeners.states.delete(fn);
    },
    onOpenLink: () => () => undefined,
    onAgentTab: (fn: AgentTabListener) => {
      listeners.agentTabs.add(fn);
      return () => listeners.agentTabs.delete(fn);
    },
  },
}));

vi.mock("../../../browser/HostedBrowserWebview", () => ({
  HostedBrowserWebview: () => null,
}));

const { Goat2BrowserHost, goat2RuntimeTabId } = await import("./Goat2BrowserHost.tsx");
const { useAgentBrowserSessions, isAgentBrowserTabClosed } = await import("../preview-sessions/agentBrowserSessions.ts");
const { useRightPanelStore } = await import("../../../rightPanelStore.ts");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  useAgentBrowserSessions.setState({ sessions: {}, closedTabs: {} });
  useRightPanelStore.setState({ byThreadKey: {}, closeRevisionByThreadKey: {} });
});

it("updates useAgentBrowserSessions URL immediately on bridge.onStateChange navigation and closes immediately on close_tab (BD-211)", async () => {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-nav"));
  const threadKey = `${threadRef.environmentId}:${threadRef.threadId}`;
  const runtimeTabId = goat2RuntimeTabId(threadRef, "tab-1");
  try {
    await act(async () => {
      root.render(<Goat2BrowserHost />);
    });

    await act(async () => {
      for (const listener of listeners.agentTabs) {
        listener({ action: "open", threadKey, tabId: "tab-1", url: "https://example.com/" });
      }
    });
    expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]?.url).toBe("https://example.com/");

    await act(async () => {
      for (const listener of listeners.states) {
        listener(runtimeTabId, {
          tabId: runtimeTabId,
          webContentsId: 11,
          navStatus: { kind: "Success", url: "https://www.naver.com/", title: "NAVER" },
          canGoBack: true,
          canGoForward: false,
          zoomFactor: 1,
          pictureInPicture: false,
          colorScheme: "system",
          audioMuted: false,
          audible: false,
          controller: "agent",
          capturing: false,
          updatedAt: new Date().toISOString(),
        });
      }
    });
    expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]).toMatchObject({
      url: "https://www.naver.com/",
      title: "NAVER",
    });

    await act(async () => {
      for (const listener of listeners.agentTabs) {
        listener({ action: "close", threadKey, tabId: "tab-1" });
      }
    });
    expect(useAgentBrowserSessions.getState().sessions[runtimeTabId]).toBeUndefined();
    expect(isAgentBrowserTabClosed(useAgentBrowserSessions.getState().closedTabs, "t-nav", "tab-1")).toBe(true);
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});
