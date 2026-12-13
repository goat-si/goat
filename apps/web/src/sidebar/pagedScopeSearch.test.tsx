// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { ProjectCardPager } from "@goat2/client";
import { ProjectId } from "@goat2/contracts";
import { expect, it, vi } from "vitest";
import { DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS } from "../palette/search.ts";
import { usePagedThreadSearch } from "./usePagedThreadSearch.ts";

const { messages } = vi.hoisted(() => ({ messages: vi.fn(() => ({})) }));
vi.mock("../state/queries.ts", () => ({ useThreadSearch: messages }));

it("limits both searches to the selected project and its matching checkout before ranking", async () => {
  vi.useFakeTimers();
  const root = createRoot(document.createElement("div"));
  const load = vi.fn(async () => ({ cards: [], pages: [] }));
  const pager = new ProjectCardPager(load, () => {});
  const scopes = [{ projectId: "atlas" }, { projectId: "checkout", nodeId: "peer" }];
  pager.replace([...scopes, { projectId: "unrelated" }].map(scope => ({
    ...scope, totalCount: 1000, remaining: 990, before: "ten",
  })));
  function Probe() {
    usePagedThreadSearch(pager, "release", [ProjectId.make("atlas")], pager.getSnapshot().slice(0, 2));
    return null;
  }
  try {
    await act(async () => root.render(<Probe />));
    await act(async () => vi.advanceTimersByTimeAsync(DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS));
    expect(messages).toHaveBeenCalledWith(expect.any(Array), "release", { projectIds: ["atlas", "checkout"] });
    expect(load).toHaveBeenCalledExactlyOnceWith({ kind: "search", query: "release", scopes });
  } finally {
    act(() => root.unmount());
    vi.useRealTimers();
  }
});

it("keeps a fully loaded remote checkout in message search while a local member is partial", async () => {
  const root = createRoot(document.createElement("div"));
  const pager = new ProjectCardPager(async () => ({ cards: [], pages: [] }), () => {});
  pager.replace([{ projectId: "atlas", totalCount: 31, remaining: 21, before: "ten" }]);
  const shells = [
    { environmentId: "peer", projectId: "checkout" },
    { environmentId: "peer", projectId: "unrelated" },
  ];
  function Probe() {
    usePagedThreadSearch(pager, "unique-token", [ProjectId.make("atlas")], pager.getSnapshot(),
      shells, new Set(["peer:checkout"]));
    return null;
  }
  try {
    await act(async () => root.render(<Probe />));
    expect(messages).toHaveBeenLastCalledWith(expect.any(Array), "unique-token", { projectIds: ["atlas", "checkout"] });
  } finally {
    act(() => root.unmount());
  }
});
