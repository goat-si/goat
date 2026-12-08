// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { useComposerIssueSource } from "./useComposerIssueSource.ts";
import type { ComposerPullRequestPort } from "./useComposerPullRequestSource.ts";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("debounces, drops stale answers and routes to the thread machine", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  type Page = Awaited<ReturnType<NonNullable<ComposerPullRequestPort["searchIssues"]>>>;
  const pending = new Map<string, (page: Page) => void>();
  const searchIssues: NonNullable<ComposerPullRequestPort["searchIssues"]> = vi.fn(({ input }) => new Promise((resolve) => { pending.set(`${input.query}:${input.state}`, resolve); }));
  const port: ComposerPullRequestPort = { searchIssues, listPullRequests: vi.fn(), getPullRequest: vi.fn() };
  let query: string | null = "first:bug"; let result!: ReturnType<typeof useComposerIssueSource>;
  function Harness() { result = useComposerIssueSource(port, { kind: "remote", cwd: "/repo", machine: "Remote", machineRef: { nodeId: "node", name: "Remote" } }, query, "thread"); return null; }
  try {
    vi.useFakeTimers(); act(() => root.render(createElement(Harness)));
    await act(async () => vi.advanceTimersByTimeAsync(179)); expect(searchIssues).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTimeAsync(1));
    expect(searchIssues).toHaveBeenCalledWith(expect.objectContaining({ cwd: "/repo", threadId: "thread", machine: { nodeId: "node", name: "Remote" } }));
    query = "second"; act(() => root.render(createElement(Harness)));
    const page = (n: number, title: string): Page => ({ items: [{ number: n, title, url: `https://github.com/a/b/issues/${n}`, state: "open" }], hasMore: false, incomplete: false });
    await act(async () => { for (const state of ["open", "closed"]) pending.get(`first:bug:${state}`)!(page(1, "first")); });
    expect(result.items).toHaveLength(0); await act(async () => vi.advanceTimersByTimeAsync(180));
    await act(async () => { for (const state of ["open", "closed"]) pending.get(`second:${state}`)!(page(2, "second")); });
    expect(result.items.map((item) => item.id)).toEqual(["issue:2"]);
    query = null; act(() => root.render(createElement(Harness))); query = "second"; act(() => root.render(createElement(Harness))); expect(result.items).toHaveLength(0);
  } finally { act(() => root.unmount()); host.remove(); vi.useRealTimers(); }
});

it("keeps PR-only behavior for an outdated remote host", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const port: ComposerPullRequestPort = { searchIssues: vi.fn().mockRejectedValue({ reason: "remote_outdated" }), listPullRequests: vi.fn(), getPullRequest: vi.fn() };
  let result!: ReturnType<typeof useComposerIssueSource>;
  function Harness() { result = useComposerIssueSource(port, { kind: "local", cwd: "/repo" }, "search", null); return null; }
  try { vi.useFakeTimers(); act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(180)); expect(result.items).toEqual([]); expect(result.error).toBe(false); }
  finally { act(() => root.unmount()); host.remove(); vi.useRealTimers(); }
});
