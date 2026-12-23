// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { item, line } from "../host/fakeHost.ts";
import { closeThreadFind, openThreadFind, setThreadFindQuery } from "../components/chat/threadFindStore.ts";
import { ThreadFindTimelineContext } from "../components/chat/ThreadFindProvider.tsx";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { ThreadFind } from "./ThreadFind.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const time = "2026-11-28T01:00:00.000Z";

function makeProjectedItems(texts: ReadonlyArray<{ id: string; text: string }>) {
  const lines = [
    line(1, time, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
    ...texts.map((entry, idx) =>
      line(idx + 2, time, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: item("t", "r-1", `item-${idx}`, time, {
          type: "assistant_message",
          messageId: entry.id,
          text: entry.text,
          streaming: false,
        }),
      }),
    ),
  ];
  return projectGoat2Thread({ threadId: "t", lines, streaming: {} }).visibleTurnItems;
}

describe("ThreadFind non-blocking stepping while paging older turns", () => {
  afterEach(() => {
    closeThreadFind();
    document.body.innerHTML = "";
  });

  it("allows Next/Prev button clicks and Enter/Shift+Enter stepping through loaded matches while hasOlder is loading", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const onLoadOlder = vi.fn();
    let activeMatch: { entryId: string; occurrence: number } | null = null;

    function CaptureActive() {
      return createElement(ThreadFindTimelineContext.Consumer, null, ((ctx: import("react").ContextType<typeof ThreadFindTimelineContext>) => {
        activeMatch = ctx?.activeFindMatch
          ? { entryId: ctx.activeFindMatch.entryId, occurrence: ctx.activeFindMatch.occurrence }
          : null;
        return null;
      }) as unknown as import("react").ReactNode);
    }

    const initialItems = makeProjectedItems([
      { id: "m-2", text: "First loaded needle here" },
      { id: "m-3", text: "Second loaded needle here" },
    ]);

    const renderWith = (items: typeof initialItems, hasOlder: boolean, loading: boolean) => {
      root.render(
        createElement(ThreadFind, {
          enabled: true,
          threadKey: "t",
          items,
          hasOlder,
          loading,
          pageError: null,
          onLoadOlder,
          connected: true,
          children: createElement(CaptureActive),
        }),
      );
    };

    try {
      act(() => {
        openThreadFind("t");
        setThreadFindQuery("t", "needle");
        renderWith(initialItems, true, true);
      });

      const nextBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Next match"]')!;
      const prevBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Previous match"]')!;
      const input = host.querySelector<HTMLInputElement>('input[aria-label="Find in thread"]')!;

      // Buttons must be enabled immediately when matches exist in loaded turns, even while hasOlder is loading.
      expect(nextBtn.disabled).toBe(false);
      expect(prevBtn.disabled).toBe(false);
      expect(host.textContent).toContain("1/2");
      expect(activeMatch).toEqual({ entryId: "m-2", occurrence: 0 });

      // Clicking Next steps to the second loaded match immediately.
      act(() => {
        nextBtn.click();
      });
      expect(host.textContent).toContain("2/2");
      expect(activeMatch).toEqual({ entryId: "m-3", occurrence: 0 });

      // Pressing Enter wraps to the first loaded match.
      act(() => {
        input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      });
      expect(host.textContent).toContain("1/2");
      expect(activeMatch).toEqual({ entryId: "m-2", occurrence: 0 });

      // Clicking Previous steps backward to the second loaded match.
      act(() => {
        prevBtn.click();
      });
      expect(host.textContent).toContain("2/2");
      expect(activeMatch).toEqual({ entryId: "m-3", occurrence: 0 });

      // When older turns arrive and prepend an earlier match, selection stays anchored on m-3 (now 3/3).
      const expandedItems = makeProjectedItems([
        { id: "m-1", text: "Older page needle arrives" },
        { id: "m-2", text: "First loaded needle here" },
        { id: "m-3", text: "Second loaded needle here" },
      ]);
      act(() => {
        renderWith(expandedItems, false, false);
      });
      expect(host.textContent).toContain("3/3");
      expect(activeMatch).toEqual({ entryId: "m-3", occurrence: 0 });
    } finally {
      act(() => root.unmount());
      host.remove();
    }
  });
});
