// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { closeThreadFind, openThreadFind, setThreadFindQuery } from "../../../components/chat/threadFindStore.ts";
import { ThreadFind } from "./ThreadFind.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("ends counting on a failed page and retries on a new query", () => {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const load = vi.fn();
  const render = (pageError: string | null) => root.render(createElement(ThreadFind, {
    enabled: true, threadKey: "t", items: [], hasOlder: true, loading: false,
    pageError, onLoadOlder: load, connected: true, children: null,
  }));
  try {
    act(() => { openThreadFind("t"); setThreadFindQuery("t", "needle"); render(null); });
    expect(load).toHaveBeenCalledTimes(1);
    act(() => render("page failed"));
    expect(host.textContent).toContain("Search failed");
    expect(host.querySelector('[role="search"]')?.getAttribute("aria-busy")).toBe("false");
    expect(load).toHaveBeenCalledTimes(1);
    act(() => setThreadFindQuery("t", "other"));
    expect(load).toHaveBeenCalledTimes(2);
    act(() => render(null));
    act(() => render("page failed again"));
    expect(host.textContent).toContain("Search failed");
    act(() => closeThreadFind());
    act(() => { openThreadFind("t"); setThreadFindQuery("t", "needle"); });
    expect(load).toHaveBeenCalledTimes(3);
  } finally {
    act(() => { root.unmount(); closeThreadFind(); });
    host.remove();
  }
});
