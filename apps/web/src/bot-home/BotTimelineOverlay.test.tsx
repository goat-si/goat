// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BotTimelineOverlay } from "./BotTimelineOverlay.tsx";
import type { BotChatPolish } from "./BotChatPolish.tsx";

function makePolish(): BotChatPolish {
  return {
    threadId: "t-overlay",
    answers: [
      { key: "a-1", ids: ["m-1"], text: "Hello world", at: "2026-12-26T00:00:00.000Z" },
      { key: "a-2", ids: ["m-2"], text: "Second answer", at: "2026-12-26T00:01:00.000Z" },
    ],
    latestReadUserMessageId: null,
    latestReadUserMessageSentAt: null,
    unread: { unread: [], dividerKey: null, atBottom: true },
    dispatchUnread: vi.fn(),
    startReply: vi.fn(),
  } as unknown as BotChatPolish;
}

function makeAssistantRow(id: string): HTMLDivElement {
  const row = document.createElement("div");
  row.dataset.timelineRowKind = "message";
  row.dataset.messageRole = "assistant";
  row.dataset.messageId = id;
  const body = document.createElement("div");
  const md = document.createElement("div");
  md.dataset.threadFindText = "";
  md.textContent = "Hello";
  body.append(md);
  row.append(body);
  return row;
}

describe("BotTimelineOverlay MutationObserver rAF coalescing (P0-5)", () => {
  let timelineRoot: HTMLDivElement;
  let overlayHost: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    timelineRoot = document.createElement("div");
    overlayHost = document.createElement("div");
    document.body.append(timelineRoot, overlayHost);
    root = createRoot(overlayHost);
  });

  afterEach(() => {
    act(() => root.unmount());
    timelineRoot.remove();
    overlayHost.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
    vi.restoreAllMocks();
  });

  it("does not import or call flushSync", () => {
    const src = readFileSync(resolve(import.meta.dirname, "./BotTimelineOverlay.tsx"), "utf8");
    const code = src.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|\s)\/\/.*$/gm, "");
    expect(code).not.toContain("flushSync");
  });

  it("coalesces bursts of streamed DOM mutations into a single requestAnimationFrame scan", async () => {
    const queued: FrameRequestCallback[] = [];
    const rafSpy = vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((cb) => {
      queued.push(cb);
      return queued.length;
    });
    const cancelSpy = vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation(() => {});

    const polish = makePolish();
    act(() => {
      root.render(<BotTimelineOverlay root={timelineRoot} polish={polish} />);
    });

    const querySpy = vi.spyOn(timelineRoot, "querySelectorAll");
    querySpy.mockClear();
    rafSpy.mockClear();

    // Simulate a burst of streamed words / row mutations arriving in one frame.
    const row1 = makeAssistantRow("m-1");
    timelineRoot.append(row1);
    const md = row1.querySelector("[data-thread-find-text]")!;
    for (let i = 0; i < 20; i += 1) {
      const span = document.createElement("span");
      span.textContent = ` word${i}`;
      md.append(span);
    }
    // Wait a microtask for MutationObserver delivery.
    await Promise.resolve();

    // Must NOT have scanned synchronously in the MutationObserver microtask.
    expect(querySpy).not.toHaveBeenCalled();
    expect(rafSpy).toHaveBeenCalledTimes(1);

    // Flush the single coalesced animation frame.
    act(() => {
      const cb = queued.shift();
      cb?.(16);
    });
    expect(row1.querySelector('[data-bot-slot="actions"]')).not.toBeNull();
    expect(cancelSpy).not.toHaveBeenCalled();
  });

  it("does not wedge under a synchronous requestAnimationFrame shim", async () => {
    vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((cb) => {
      cb(0);
      return 1;
    });
    const polish = makePolish();
    act(() => {
      root.render(<BotTimelineOverlay root={timelineRoot} polish={polish} />);
    });

    const row1 = makeAssistantRow("m-1");
    await act(async () => {
      timelineRoot.append(row1);
      await Promise.resolve();
    });
    expect(row1.querySelector('[data-bot-slot="actions"]')).not.toBeNull();

    // A second mutation must still schedule and place slots (not wedged at frame = 1).
    const row2 = makeAssistantRow("m-2");
    await act(async () => {
      timelineRoot.append(row2);
      await Promise.resolve();
    });
    expect(row2.querySelector('[data-bot-slot="actions"]')).not.toBeNull();
  });
});
