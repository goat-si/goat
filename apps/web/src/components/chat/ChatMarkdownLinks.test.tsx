// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Goat2DesktopBridge } from "../../env.d.ts";
import { V1BotMarkdown } from "../../BotMarkdown.tsx";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { dismissContextMenu } from "../../contextMenuFallback.ts";
import { ensureLocalApi } from "../../localApi.ts";
import { openEnvironmentUrlExternally } from "../../browser/openEnvironmentUrl.ts";
import { markdownLinkNeedsExternalBridge } from "./markdownSystemBrowserLink.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("local");
const ISSUE_URL = "https://github.com/goat-si/goat/issues/6599#issuecomment-7875111041";

function installDesktopBridge(overrides: Partial<Goat2DesktopBridge> = {}): Goat2DesktopBridge {
  const bridge: Goat2DesktopBridge = {
    platform: "darwin",
    revealWindow: async () => undefined,
    setNotificationBadge: async () => undefined,
    openExternal: async () => true,
    ...overrides,
  };
  window.goat2Desktop = bridge;
  return bridge;
}

async function mountBotMarkdown(text: string) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const client = new HostClient(new FakeHost(demoWorld(), {}), {
    outbox: memoryStorage(),
    cache: null,
    demo: "test",
  });
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
        <V1BotMarkdown text={text} threadId="thr_bot_6817" />
      </HostProvider>,
    );
  });
  return {
    host,
    cleanup: () => {
      act(() => root.unmount());
      host.remove();
    },
  };
}

describe("Issue #6817: bot chat markdown link open, context menu, and drag-selection", () => {
  beforeEach(() => {
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    delete (window as { desktopBridge?: unknown }).desktopBridge;
    window.getSelection()?.removeAllRanges();
    dismissContextMenu(false);
  });

  afterEach(() => {
    dismissContextMenu(false);
    window.getSelection()?.removeAllRanges();
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    delete (window as { desktopBridge?: unknown }).desktopBridge;
    vi.restoreAllMocks();
  });

  it("opens desktop bot chat links via goat2Desktop.openExternal on plain click, Cmd+click, Ctrl+click, and middle-click", async () => {
    const openExternal = vi.fn(async (_url: string) => true);
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    installDesktopBridge({ openExternal });

    expect(markdownLinkNeedsExternalBridge(ENV_ID, ISSUE_URL, false)).toBe(true);

    const mounted = await mountBotMarkdown(`Check ${ISSUE_URL} for details.`);
    try {
      const link = mounted.host.querySelector<HTMLAnchorElement>("a[href]");
      expect(link).not.toBeNull();
      expect(link?.getAttribute("draggable")).toBe("false");

      // Plain click
      const plainClick = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, detail: 1 });
      await act(async () => {
        link!.dispatchEvent(plainClick);
      });
      expect(plainClick.defaultPrevented).toBe(true);

      // Cmd+click (macOS)
      const cmdClick = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, metaKey: true, detail: 1 });
      await act(async () => {
        link!.dispatchEvent(cmdClick);
      });
      expect(cmdClick.defaultPrevented).toBe(true);

      // Ctrl+click (Windows/Linux)
      const ctrlClick = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, ctrlKey: true, detail: 1 });
      await act(async () => {
        link!.dispatchEvent(ctrlClick);
      });
      expect(ctrlClick.defaultPrevented).toBe(true);

      // Alt+click
      const altClick = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, altKey: true, detail: 1 });
      await act(async () => {
        link!.dispatchEvent(altClick);
      });
      expect(altClick.defaultPrevented).toBe(true);

      // Middle-click (auxclick)
      const middleClick = new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 1 });
      await act(async () => {
        link!.dispatchEvent(middleClick);
      });
      expect(middleClick.defaultPrevented).toBe(true);

      expect(openExternal).toHaveBeenCalledTimes(5);
      expect(openExternal).toHaveBeenNthCalledWith(1, ISSUE_URL);
      expect(openExternal).toHaveBeenNthCalledWith(2, ISSUE_URL);
      expect(openExternal).toHaveBeenNthCalledWith(3, ISSUE_URL);
      expect(openExternal).toHaveBeenNthCalledWith(4, ISSUE_URL);
      expect(openExternal).toHaveBeenNthCalledWith(5, ISSUE_URL);
      expect(windowOpen).not.toHaveBeenCalled();
    } finally {
      mounted.cleanup();
    }
  });

  it("normalizes protocol-relative URLs safely and surfaces desktop openExternal false refusals without double window.open", async () => {
    const openExternal = vi.fn(async (_url: string) => true);
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    installDesktopBridge({ openExternal });

    // On http: web origin, protocol-relative URLs keep http:; on custom desktop schemes (goat2:), they fall back to https:.
    await openEnvironmentUrlExternally(ENV_ID, "//example.com/docs");
    expect(openExternal).toHaveBeenCalledWith("http://example.com/docs");
    expect(windowOpen).not.toHaveBeenCalled();

    const originalLocation = window.location;
    vi.stubGlobal("location", { protocol: "goat2:", href: "goat2://app/" });
    try {
      await openEnvironmentUrlExternally(ENV_ID, "//example.com/desktop-docs");
      expect(openExternal).toHaveBeenLastCalledWith("https://example.com/desktop-docs");
    } finally {
      vi.stubGlobal("location", originalLocation);
    }

    openExternal.mockResolvedValueOnce(false);
    await expect(ensureLocalApi().shell.openExternal("https://example.com/refused")).rejects.toThrow("Unable to open link.");
    expect(windowOpen).not.toHaveBeenCalled();
  });
});
