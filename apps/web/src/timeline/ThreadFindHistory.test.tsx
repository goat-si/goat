// @vitest-environment jsdom
// The find bar's Search history button (owner 2026-12-10): W4-1 history search on this thread with the find query
// carried over, only for a thread this machine can search.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { closeThreadFind, openThreadFind, setThreadFindQuery } from "../components/chat/threadFindStore.ts";
import { closeHistorySearch, useHistorySearchTarget, type HistoryTarget } from "../historySearch/historySearch.ts";
import { ThreadFind } from "./ThreadFind.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let target: HistoryTarget | null = null;
function Probe() {
  target = useHistorySearchTarget();
  return null;
}

function mount(historyThreadId: string | null) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(
      createElement(ThreadFind, { enabled: true, threadKey: "t", historyThreadId, items: [], hasOlder: false, loading: false, pageError: null, onLoadOlder: () => {}, connected: true, children: createElement(Probe) }),
    );
  });
  return () => act(() => root.unmount());
}

describe("ThreadFind Search history", () => {
  afterEach(() => {
    closeThreadFind();
    closeHistorySearch();
    document.body.innerHTML = "";
  });

  it("opens history search on this thread with the trimmed find query and keeps the bar", async () => {
    const unmount = mount("t-local");
    act(() => {
      openThreadFind("t");
      setThreadFindQuery("t", " deploy ", " deploy ");
    });
    await act(async () => {
      document.querySelector<HTMLButtonElement>("[data-thread-find-history]")!.click();
      await Promise.resolve();
    });
    expect(target).toEqual({ threadId: "t-local", projectId: null, query: "deploy" });
    expect(document.querySelector("[data-thread-find-bar]")).not.toBeNull();
    unmount();
  });

  it("has no button for another machine's thread", () => {
    const unmount = mount(null);
    act(() => openThreadFind("t"));
    expect(document.querySelector("[data-thread-find-bar]")).not.toBeNull();
    expect(document.querySelector("[data-thread-find-history]")).toBeNull();
    unmount();
  });
});

