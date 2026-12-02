import "~/index.css";

import { expect, it, vi } from "vite-plus/test";
import { act, render } from "../../../test/render";
import {
  type Entry,
  CREATED_AT,
  baseProps,
  click,
  message,
  renderTimeline,
} from "./MessagesTimeline.browserHarness";
import { MessagesTimeline } from "./MessagesTimeline";
import type { TimelineNavigation } from "./timelineViewport";

function work(id: string, entry: Record<string, unknown>): Entry {
  return {
    id,
    kind: "work",
    createdAt: CREATED_AT,
    entry: { id, createdAt: CREATED_AT, ...entry },
  } as Entry;
}

function v2Item(type: string, fields: Record<string, unknown>) {
  const id = (fields.id as string | undefined) ?? type;
  return {
    position: 0,
    visibility: "local",
    sourceThreadId: "thread-1",
    sourceItemId: id,
    item: {
      id,
      threadId: "thread-1",
      runId: "run-1",
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 0,
      status: "completed",
      title: null,
      startedAt: null,
      completedAt: null,
      updatedAt: {},
      type,
      ...fields,
    },
  } as never;
}

it("shows input history for a browser-only work entry", async () => {
  const item = {
    id: "browser-action",
    type: "dynamic_tool",
    toolName: "goat.preview_click",
    input: { selector: "button" },
    output: { ok: true },
  };
  await using screen = await renderTimeline([
    work("context-info", { label: "Session started", tone: "info" }),
    work(item.id, {
      runId: null,
      label: item.toolName,
      tone: "tool",
      itemType: item.type,
      toolTitle: item.toolName,
      toolLifecycleStatus: "completed",
      toolData: { input: item.input, output: item.output },
      structuredPayload: v2Item("dynamic_tool", item),
      projectedItem: v2Item("dynamic_tool", item),
    }),
  ]);
  await click(screen.button(/^Received 1 update/));
  await vi.waitFor(() => expect(screen.text()).toContain("Clicked in the preview browser"));
  await click(screen.button(/preview/i));
  expect(screen.text()).toContain("Show input history");
});

it("toggles a tool row for unrelated selections while preserving internal selection and keyboard behavior", async () => {
  const item = {
    id: "browser-selection",
    type: "dynamic_tool",
    toolName: "goat.preview_click",
    input: { selector: "button" },
    output: { ok: true },
  };
  await using screen = await renderTimeline([
    work("context-info", { label: "Session started", tone: "info" }),
    work(item.id, {
      runId: null,
      label: item.toolName,
      tone: "tool",
      itemType: item.type,
      toolTitle: item.toolName,
      toolLifecycleStatus: "completed",
      toolData: { input: item.input, output: item.output },
      structuredPayload: v2Item("dynamic_tool", item),
      projectedItem: v2Item("dynamic_tool", item),
    }),
  ]);
  await vi.waitFor(() => expect(screen.button(/^Received 1 update/)).toBeDefined());
  await click(screen.button(/^Received 1 update/));
  await vi.waitFor(() => expect(screen.text()).toContain("Clicked in the preview browser"));
  const row = screen.button(/preview/i);
  await click(row);
  expect(row.getAttribute("aria-expanded")).toBe("true");
  const label = [...row.querySelectorAll("span")].find((span) =>
    span.textContent?.includes("Clicked in the preview browser"),
  );
  expect(label).toBeDefined();
  const selection = window.getSelection()!;
  const range = document.createRange();
  range.selectNodeContents(label!);
  selection.removeAllRanges();
  selection.addRange(range);
  const selectedText = selection.toString();
  expect(selectedText).not.toBe("");
  await act(async () => row.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
  expect(row.getAttribute("aria-expanded")).toBe("true");
  expect(selection.toString()).toBe(selectedText);
  selection.removeAllRanges();
  range.setStartBefore(row);
  range.setEndAfter(row);
  selection.addRange(range);
  await act(async () => row.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
  expect(row.getAttribute("aria-expanded")).toBe("false");
  selection.removeAllRanges();
  range.setStart(label!, 0);
  range.setEndAfter(row);
  selection.addRange(range);
  await act(async () => row.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
  expect(row.getAttribute("aria-expanded")).toBe("false");
  selection.removeAllRanges();
  await click(row);
  expect(row.getAttribute("aria-expanded")).toBe("true");
  await act(async () =>
    row.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })),
  );
  expect(row.getAttribute("aria-expanded")).toBe("false");
  await act(async () =>
    row.dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true })),
  );
  expect(row.getAttribute("aria-expanded")).toBe("true");
});

it("releases end-follow and suspends end-pinning when Load earlier turns is clicked", async () => {
  const events: string[] = [];
  const navigations: TimelineNavigation[] = [];
  const sharedProps = baseProps();
  const initialEntries: Entry[] = Array.from({ length: 12 }, (_, index) =>
    message(
      `Recent turn ${index}\n${"recent line\n".repeat(6)}`,
      { role: index % 2 === 0 ? "user" : "assistant" },
      `recent-${index}`,
    ),
  );
  const onLoadEarlier = vi.fn(() => {
    events.push("load-earlier");
  });
  const props = {
    ...sharedProps,
    liveFollowEnabled: true,
    onViewportAttach: (viewport: {
      subscribe: (listener: (navigation: TimelineNavigation) => void) => () => void;
    }) =>
      viewport.subscribe((navigation) => {
        navigations.push(navigation);
        events.push(`navigate:${navigation.source}`);
      }),
    historyControls: {
      hasMoreHistory: true,
      loading: false,
      error: null,
      onLoadEarlier,
    },
  };
  const container = document.createElement("div");
  container.style.cssText = "height: 500px; width: 900px; display: flex; flex-direction: column;";

  await using screen = await render(
    <MessagesTimeline {...props} timelineEntries={initialEntries} />,
    { container },
  );
  const viewport = props.listRef.current!.getScrollableNode()!;
  await vi.waitFor(() =>
    expect(viewport.scrollHeight).toBeGreaterThan(viewport.clientHeight + 400),
  );
  await act(async () => {
    viewport.scrollTop = 0;
  });
  const loadButton = screen.getByRole("button", { name: "Load earlier turns" });
  await expect.element(loadButton).toBeVisible();
  await click(loadButton.element() as HTMLElement);

  expect(onLoadEarlier).toHaveBeenCalledTimes(1);
  expect(navigations).toContainEqual({ source: "command", releasesFollow: true });
  expect(events.indexOf("navigate:command")).toBeGreaterThanOrEqual(0);
  expect(events.indexOf("navigate:command")).toBeLessThan(events.indexOf("load-earlier"));

  // Even if liveFollowEnabled has not yet flipped off, history loading + settling keeps
  // useTimelineEndPin disabled so prepending older turns does not yank scrollTop to the bottom.
  const olderEntries: Entry[] = Array.from({ length: 12 }, (_, index) =>
    message(
      `Earlier turn ${index}\n${"older line\n".repeat(6)}`,
      { role: index % 2 === 0 ? "user" : "assistant" },
      `older-${index}`,
    ),
  );
  const beforeHeight = viewport.scrollHeight;
  await screen.rerender(
    <MessagesTimeline
      {...props}
      historyControls={{ ...props.historyControls, loading: true }}
      timelineEntries={initialEntries}
    />,
  );
  await screen.rerender(
    <MessagesTimeline
      {...props}
      historyControls={{ ...props.historyControls, loading: false, hasMoreHistory: false }}
      timelineEntries={[...olderEntries, ...initialEntries]}
    />,
  );
  await vi.waitFor(() => expect(viewport.scrollHeight).toBeGreaterThan(beforeHeight + 500));
  expect(viewport.scrollHeight - viewport.clientHeight - viewport.scrollTop).toBeGreaterThan(400);
});
