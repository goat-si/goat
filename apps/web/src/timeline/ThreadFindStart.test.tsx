// @vitest-environment jsdom
// A message search result opens find at that message. When the message is on an older page that is not loaded yet,
// a match on the loaded page shows meanwhile, and the result's own match takes over once its page arrives.
import { act, createElement, type ContextType, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { item, line } from "../host/fakeHost.ts";
import { closeThreadFind, openThreadFindOnQuery } from "../components/chat/threadFindStore.ts";
import { ThreadFindTimelineContext } from "../components/chat/ThreadFindProvider.tsx";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { ThreadFind } from "./ThreadFind.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const time = "2026-12-12T01:00:00.000Z";

function projected(texts: ReadonlyArray<{ id: string; text: string }>) {
  return projectGoat2Thread({
    threadId: "t",
    streaming: {},
    lines: [
      line(1, time, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
      ...texts.map((entry, index) =>
        line(index + 2, time, {
          type: "item.completed",
          runId: "r-1",
          engineLocator: null,
          item: item("t", "r-1", "item-" + entry.id, time, { type: "assistant_message", messageId: entry.id, text: entry.text, streaming: false }),
        }),
      ),
    ],
  }).visibleTurnItems;
}

afterEach(() => {
  closeThreadFind();
  document.body.innerHTML = "";
});

it("selects the search result's message once its older page loads, not the match shown meanwhile", () => {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  let active: string | null = null;
  const Capture = () =>
    createElement(ThreadFindTimelineContext.Consumer, null, ((context: ContextType<typeof ThreadFindTimelineContext>) => {
      active = context?.activeFindMatch?.entryId ?? null;
      return null;
    }) as unknown as ReactNode);
  const render = (items: ReturnType<typeof projected>, hasOlder: boolean) =>
    root.render(createElement(ThreadFind, { enabled: true, threadKey: "t", items, hasOlder, loading: false, pageError: null, onLoadOlder: () => {}, connected: true, children: createElement(Capture) }));
  const latest = [
    { id: "m-2", text: "the needle on the loaded page" },
    { id: "m-3", text: "another needle on the loaded page" },
  ];
  act(() => openThreadFindOnQuery("t", { query: "needle", start: { entryId: "m-1", occurrence: 0 } }));
  act(() => render(projected(latest), true));
  expect(active).toBe("m-2");
  act(() => render(projected([{ id: "m-1", text: "the needle the result found" }, ...latest]), false));
  expect(active).toBe("m-1");
  expect(host.querySelector("[data-thread-find-bar] [aria-hidden]")?.textContent).toBe("1/3");
  act(() => root.unmount());
});

