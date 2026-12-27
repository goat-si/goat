// @vitest-environment jsdom
// Fail-first regression tests for Issue #6817:
// 1. Plain click, Cmd/Ctrl+click, Alt+click, and middle-click open bot chat links via desktop openExternal IPC.
// 2. Right-click and keyboard context menu open the DOM fallback link menu (Open in system browser / Copy Link).
// 3. Links are non-draggable and drag-selection clicks suppress navigation while keyboard Enter still opens.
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

  it("shows a reversed GitHub PR as a short link and opens the matching PR on desktop", async () => {
    const openExternal = vi.fn(async (_url: string) => true);
    installDesktopBridge({ openExternal });
    const url = "https://github.com/goat-si/goat/pull/7600";
    const mounted = await mountBotMarkdown(`**[${url}](#7600)** 머지 완료했습니다.`);
    try {
      const link = mounted.host.querySelector<HTMLAnchorElement>("strong a");
      expect(link?.textContent).toBe("#7600");
      expect(link?.href).toBe(url);
      expect(mounted.host.textContent).toContain("#7600 머지 완료했습니다.");
      await act(async () => link?.click());
      expect(openExternal).toHaveBeenCalledWith(url);
    } finally {
      mounted.cleanup();
    }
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

  it("opens the DOM fallback link context menu on right-click and executes Open in system browser / Copy Link", async () => {
    const openExternal = vi.fn(async (_url: string) => true);
    installDesktopBridge({ openExternal });
    const writeText = vi.fn(async (_text: string) => undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    const mounted = await mountBotMarkdown(`See [issue 6599](${ISSUE_URL}).`);
    try {
      const link = mounted.host.querySelector<HTMLAnchorElement>("a[href]");
      expect(link).not.toBeNull();

      const ctx = new MouseEvent("contextmenu", {
        bubbles: true,
        cancelable: true,
        button: 2,
        clientX: 120,
        clientY: 80,
      });
      await act(async () => {
        link!.dispatchEvent(ctx);
      });
      expect(ctx.defaultPrevented).toBe(true);

      const menu = document.body.querySelector<HTMLElement>('[data-context-menu="true"]');
      expect(menu).not.toBeNull();
      const labels = [...menu!.querySelectorAll<HTMLButtonElement>("button")].map((b) => b.textContent);
      expect(labels).toContain("Open in system browser");
      expect(labels).toContain("Copy Link");

      // Right-clicking inside an open DOM context menu must suppress native Electron context menu too.
      const nestedCtx = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2 });
      menu!.dispatchEvent(nestedCtx);
      expect(nestedCtx.defaultPrevented).toBe(true);

      // Flush the rAF that enables pointer clicks on the menu.
      await new Promise((resolve) => requestAnimationFrame(resolve));

      const openBtn = [...menu!.querySelectorAll<HTMLButtonElement>("button")].find(
        (b) => b.textContent === "Open in system browser",
      );
      expect(openBtn).toBeDefined();
      await act(async () => {
        openBtn!.click();
      });
      expect(openExternal).toHaveBeenCalledWith(ISSUE_URL);

      // Re-open via keyboard (Shift+F10) and click Copy Link.
      await act(async () => {
        link!.dispatchEvent(new KeyboardEvent("keydown", { key: "F10", shiftKey: true, bubbles: true, cancelable: true }));
      });
      const menu2 = document.body.querySelector<HTMLElement>('[data-context-menu="true"]');
      expect(menu2).not.toBeNull();
      await new Promise((resolve) => requestAnimationFrame(resolve));
      const copyBtn = [...menu2!.querySelectorAll<HTMLButtonElement>("button")].find(
        (b) => b.textContent === "Copy Link",
      );
      expect(copyBtn).toBeDefined();
      await act(async () => {
        copyBtn!.click();
      });
      expect(writeText).toHaveBeenCalledWith(ISSUE_URL);
    } finally {
      mounted.cleanup();
    }
  });

  it("suppresses pointer click after drag-selecting inside a link while preserving keyboard Enter activation", async () => {
    const openExternal = vi.fn(async (_url: string) => true);
    installDesktopBridge({ openExternal });

    const mounted = await mountBotMarkdown(`Check [goat issue 6599](${ISSUE_URL}) now.`);
    try {
      const link = mounted.host.querySelector<HTMLAnchorElement>("a[href]");
      expect(link).not.toBeNull();
      const walker = document.createTreeWalker(link!, NodeFilter.SHOW_TEXT);
      const textNode = walker.nextNode() as Text | null;
      expect(textNode).not.toBeNull();

      const range = document.createRange();
      range.setStart(textNode!, 0);
      range.setEnd(textNode!, Math.min(4, textNode!.data.length));
      const selection = window.getSelection();
      selection?.removeAllRanges();
      selection?.addRange(range);

      // Pointer mouseup click (detail: 1) after drag-selecting text inside the link must NOT open the link.
      const dragClick = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, detail: 1 });
      await act(async () => {
        link!.dispatchEvent(dragClick);
      });
      expect(dragClick.defaultPrevented).toBe(true);
      expect(openExternal).not.toHaveBeenCalled();

      // Keyboard Enter click (detail: 0) still opens the link.
      const keyboardClick = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, detail: 0 });
      await act(async () => {
        link!.dispatchEvent(keyboardClick);
      });
      expect(keyboardClick.defaultPrevented).toBe(true);
      expect(openExternal).toHaveBeenCalledWith(ISSUE_URL);
    } finally {
      mounted.cleanup();
    }
  });
});
