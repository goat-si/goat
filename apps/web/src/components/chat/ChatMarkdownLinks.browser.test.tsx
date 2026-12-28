// Real Chromium regression tests for Issue #6817:
// Drag-selecting a link inside a multi-paragraph bot reply must select ONLY the dragged link text
// (never initiate an HTML5 link drag, never grab earlier text/paragraphs, and never accidentally open the link),
// while plain click / Cmd+click open the link over the desktop bridge and right-clicking opens the DOM link menu.
import "../../app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { V1BotMarkdown } from "../../BotMarkdown.tsx";
import { dismissContextMenu } from "../../contextMenuFallback.ts";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ISSUE_URL = "https://github.com/goat-si/goat/issues/6599#issuecomment-7875111041";

const cleanups: Array<() => void> = [];
afterEach(() => {
  dismissContextMenu(false);
  window.getSelection()?.removeAllRanges();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  for (const cleanup of cleanups.splice(0)) cleanup();
});

async function mountBotReply(threadId: string, reply?: string) {
  await page.viewport(800, 600);
  const openExternal = vi.fn(async (_url: string) => true);
  window.goat2Desktop = {
    platform: "darwin",
    revealWindow: async () => undefined,
    setNotificationBadge: async () => undefined,
    openExternal,
  };

  const host = document.createElement("div");
  host.style.cssText = "width:520px;padding:24px;background:var(--goat2-canvas)";
  document.body.append(host);
  const root = createRoot(host);
  const client = new HostClient(new FakeHost(demoWorld(), {}), {
    outbox: memoryStorage(),
    cache: null,
    demo: "test",
  });
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });

  const markdown = reply ?? [
    "EARLIER_PARAGRAPH_SENTINEL should never be included when dragging a link.",
    "",
    `PREFIX_SENTINEL before ${ISSUE_URL} and SUFFIX_SENTINEL after.`,
  ].join("\n");

  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
        <V1BotMarkdown text={markdown} threadId={threadId} />
      </HostProvider>,
    );
  });
  await document.fonts.ready;

  const anchor = host.querySelector<HTMLAnchorElement>("a[href]");
  expect(anchor).not.toBeNull();
  return { anchor: anchor!, openExternal };
}

it("renders a reversed PR link as a clickable number on desktop", async () => {
  const url = "https://github.com/goat-si/goat/pull/7600";
  const { anchor, openExternal } = await mountBotReply("thr_pr_link", `**[${url}](#7600)** 머지 완료했습니다.`);
  expect(anchor.textContent).toBe("#7600");
  expect(anchor.href).toBe(url);
  await userEvent.click(anchor);
  expect(openExternal).toHaveBeenCalledWith(url);
});

function textRangeRect(node: Text, start: number, end: number): DOMRect {
  const range = document.createRange();
  range.setStart(node, start);
  range.setEnd(node, end);
  return range.getBoundingClientRect();
}

it("drag-selecting a link selects only the link text without initiating a drag or opening the link, and right-click shows the link menu", async () => {
  const { anchor, openExternal } = await mountBotReply("thr_bot_6817_browser_drag");

  expect(anchor.draggable).toBe(false);
  expect(getComputedStyle(anchor).getPropertyValue("-webkit-user-drag")).toBe("none");

  const walker = document.createTreeWalker(anchor, NodeFilter.SHOW_TEXT);
  let targetText: Text | null = null;
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if ((node as Text).data.includes("github.com/goat-si/goat")) {
      targetText = node as Text;
      break;
    }
  }
  expect(targetText).not.toBeNull();

  const startOffset = targetText!.data.indexOf("github.com");
  const endOffset = targetText!.data.indexOf("/issues");
  const startRect = textRangeRect(targetText!, startOffset, startOffset + 1);
  const endRect = textRangeRect(targetText!, endOffset - 1, endOffset);
  const anchorRect = anchor.getBoundingClientRect();

  let sawDragStart = false;
  anchor.addEventListener("dragstart", () => {
    sawDragStart = true;
  });

  await userEvent.dragAndDrop(anchor, anchor, {
    sourcePosition: {
      x: Math.max(1, startRect.left - anchorRect.left + 1),
      y: Math.max(1, startRect.top - anchorRect.top + startRect.height / 2),
    },
    targetPosition: {
      x: Math.max(1, endRect.right - anchorRect.left - 1),
      y: Math.max(1, endRect.top - anchorRect.top + endRect.height / 2),
    },
  });

  const selected = window.getSelection()?.toString() ?? "";
  expect(sawDragStart).toBe(false);
  expect(selected).toContain("github.com/goat-si");
  expect(selected).not.toContain("EARLIER_PARAGRAPH_SENTINEL");
  expect(selected).not.toContain("PREFIX_SENTINEL");
  expect(openExternal).not.toHaveBeenCalled();

  anchor.dispatchEvent(
    new MouseEvent("contextmenu", {
      bubbles: true,
      cancelable: true,
      button: 2,
      clientX: Math.round(startRect.left),
      clientY: Math.round(startRect.top),
    }),
  );
  await expect.poll(() => document.body.querySelector('[data-context-menu="true"]')).not.toBeNull();
  const labels = [...document.body.querySelectorAll<HTMLButtonElement>('[data-context-menu="true"] button')].map(
    (btn) => btn.textContent,
  );
  expect(labels).toContain("Open in system browser");
  expect(labels).toContain("Copy Link");
});

it("reverse-dragging back to the protocol selects the link cleanly and plain/Cmd click opens it over the bridge", async () => {
  const { anchor, openExternal } = await mountBotReply("thr_bot_6817_browser_click");
  const anchorRect = anchor.getBoundingClientRect();
  const leadingSpan = anchor.querySelector<HTMLElement>("span.whitespace-nowrap")!;
  const httpsText = [...leadingSpan.childNodes].find((n): n is Text => n.nodeType === Node.TEXT_NODE)!;
  const httpsRect = textRangeRect(httpsText, 0, 1);

  const walker = document.createTreeWalker(anchor, NodeFilter.SHOW_TEXT);
  let targetText: Text | null = null;
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if ((node as Text).data.includes("github.com/goat-si/goat")) {
      targetText = node as Text;
      break;
    }
  }
  const endOffset = targetText!.data.indexOf("/goat-si");
  const endRect = textRangeRect(targetText!, endOffset - 1, endOffset);

  await userEvent.dragAndDrop(anchor, anchor, {
    sourcePosition: {
      x: Math.max(1, endRect.right - anchorRect.left - 1),
      y: Math.max(1, endRect.top - anchorRect.top + endRect.height / 2),
    },
    targetPosition: {
      x: Math.max(1, httpsRect.left - anchorRect.left + 1),
      y: Math.max(1, httpsRect.top - anchorRect.top + httpsRect.height / 2),
    },
    steps: 6,
  });

  const selected = window.getSelection()?.toString() ?? "";
  expect(selected).toContain("https://github.com");
  expect(selected).not.toContain("EARLIER_PARAGRAPH_SENTINEL");
  expect(selected).not.toContain("PREFIX_SENTINEL");
  expect(openExternal).not.toHaveBeenCalled();

  window.getSelection()?.removeAllRanges();
  await userEvent.click(leadingSpan);
  expect(openExternal).toHaveBeenCalledTimes(1);
  expect(openExternal).toHaveBeenLastCalledWith(ISSUE_URL);

  anchor.dispatchEvent(
    new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, detail: 1, metaKey: true }),
  );
  expect(openExternal).toHaveBeenCalledTimes(2);
  expect(openExternal).toHaveBeenLastCalledWith(ISSUE_URL);
});
