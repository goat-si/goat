// @vitest-environment jsdom
// P15-6: every reader of the host's thread groups shares one watcher per mount; a rerender keeps it (a new subscribe
// function each render would drop the last watcher and send unsubscribe and subscribe_thread_groups again).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { ThreadGroupsFeed } from "@goat2/client";
import { useThreadGroups } from "./useThreadGroups.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("keeps one watcher across rerenders and releases it on unmount", () => {
  const released = vi.fn();
  let push: ((feed: ThreadGroupsFeed) => void) | null = null;
  const client = {
    watchThreadGroups: vi.fn((cb: (feed: ThreadGroupsFeed) => void) => {
      push = cb;
      return released;
    }),
  };
  const seen: number[] = [];
  function Reader({ tick }: { readonly tick: number }) {
    const feed = useThreadGroups(client);
    seen.push(feed.groups.length + tick * 0);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(createElement(Reader, { tick: 1 })));
  act(() => root.render(createElement(Reader, { tick: 2 })));
  act(() => root.render(createElement(Reader, { tick: 3 })));
  expect(client.watchThreadGroups).toHaveBeenCalledTimes(1);
  expect(released).not.toHaveBeenCalled();
  act(() => push?.({ supported: true, live: true, groups: [{ groupId: "g" } as never], refusal: null }));
  expect(seen.at(-1)).toBe(1);
  act(() => root.unmount());
  expect(released).toHaveBeenCalledTimes(1);
});
