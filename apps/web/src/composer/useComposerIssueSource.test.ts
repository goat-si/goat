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
  const searchIssues: NonNullable<ComposerPullRequestPort["searchIssues"]> = vi.fn(({ input }: Parameters<NonNullable<ComposerPullRequestPort["searchIssues"]>>[0]) => new Promise<Page>((resolve) => { pending.set(`${input.query}:${input.state}`, resolve); }));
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

it("skips short queries, caches repeat searches and cancels stale numeric lookup", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const empty = { items: [], hasMore: false, incomplete: false };
  const releases: Array<(page: typeof empty) => void> = [];
  const searchIssues = vi.fn(({ input }: { input: { query: string } }) => input.query === "" ? new Promise<typeof empty>((resolve) => { releases.push(resolve); }) : Promise.resolve(empty));
  const port: ComposerPullRequestPort = { searchIssues, listPullRequests: vi.fn().mockResolvedValue({ scopeId: "s", host: "github.com", repository: "a/b", items: [], truncated: false, continues: false }), getPullRequest: vi.fn(), getIssue: vi.fn() };
  let query: string | null = "";
  function Harness() { useComposerIssueSource(port, { kind: "local", cwd: "/repo" }, query, null); return null; }
  try {
    vi.useFakeTimers(); act(() => root.render(createElement(Harness)));
    await act(async () => vi.advanceTimersByTimeAsync(500)); expect(searchIssues).not.toHaveBeenCalled();
    query = "a"; act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(500)); expect(searchIssues).not.toHaveBeenCalled();
    query = "cache"; act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(200)); expect(searchIssues).toHaveBeenCalledTimes(2);
    query = "other"; act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(200));
    query = "cache"; act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(200)); expect(searchIssues).toHaveBeenCalledTimes(4);
    query = "7"; act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(200));
    query = "ab"; act(() => root.render(createElement(Harness))); await act(async () => { releases.forEach((release) => release(empty)); }); expect(port.getIssue).not.toHaveBeenCalled();
  } finally { act(() => root.unmount()); host.remove(); vi.useRealTimers(); }
});

it("keeps matching issues when the exact number belongs to a PR", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const port: ComposerPullRequestPort = { searchIssues: vi.fn().mockResolvedValue({ items: [{ number: 71, title: "Fix", url: "https://github.com/a/b/issues/71", state: "open" }], hasMore: false, incomplete: false }), listPullRequests: vi.fn().mockResolvedValue({ host: "github.com", repository: "a/b" }), getPullRequest: vi.fn(), getIssue: vi.fn().mockRejectedValue({ reason: "not_found" }) };
  let result!: ReturnType<typeof useComposerIssueSource>;
  function Harness() { result = useComposerIssueSource(port, { kind: "local", cwd: "/repo" }, "7", null); return null; }
  try { vi.useFakeTimers(); act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(180)); expect(result.items.map((item) => item.id)).toEqual(["issue:71"]); expect(result.error).toBe(false); }
  finally { act(() => root.unmount()); host.remove(); vi.useRealTimers(); }
});

it("deduplicates a pending query and aborts when the port supports cancellation", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const pending: Array<(page: {items: []; hasMore: false; incomplete: false}) => void> = [];
  const searchIssues = vi.fn(() => new Promise<{items: []; hasMore: false; incomplete: false}>((resolve) => pending.push(resolve)));
  const port: ComposerPullRequestPort = { searchIssues, listPullRequests: vi.fn(), getPullRequest: vi.fn() };
  let query: string | null = "cache";
  function Harness() { useComposerIssueSource(port, { kind: "local", cwd: "/repo" }, query, null); return null; }
  try {
    vi.useFakeTimers(); act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(180));
    query = "other"; act(() => root.render(createElement(Harness)));
    query = "cache"; act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(180));
    expect(searchIssues).toHaveBeenCalledTimes(2);
    await act(async () => { pending.forEach((resolve) => resolve({ items: [], hasMore: false, incomplete: false })); });
  } finally { act(() => root.unmount()); host.remove(); vi.useRealTimers(); }
});

it("aborts stale work when the issue search port supports it", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  let seen: AbortSignal | undefined;
  const port: ComposerPullRequestPort = { abortableIssueSearch: true, searchIssues: vi.fn(({ signal }: Parameters<NonNullable<ComposerPullRequestPort["searchIssues"]>>[0]) => { seen = signal; return new Promise<Awaited<ReturnType<NonNullable<ComposerPullRequestPort["searchIssues"]>>>>(() => {}); }), listPullRequests: vi.fn(), getPullRequest: vi.fn() };
  let query: string | null = "first";
  function Harness() { useComposerIssueSource(port, { kind: "local", cwd: "/repo" }, query, null); return null; }
  try { vi.useFakeTimers(); act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(180)); query = "next"; act(() => root.render(createElement(Harness))); expect(seen?.aborted).toBe(true); }
  finally { act(() => root.unmount()); host.remove(); vi.useRealTimers(); }
});

it("deduplicates search and exact lookup when a numeric query is revisited", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  let resolveIssue!: (issue: Awaited<ReturnType<NonNullable<ComposerPullRequestPort["getIssue"]>>>) => void;
  const port: ComposerPullRequestPort = { searchIssues: vi.fn().mockResolvedValue({ items: [], hasMore: false, incomplete: false }), listPullRequests: vi.fn().mockResolvedValue({ host: "github.com", repository: "a/b" }), getPullRequest: vi.fn(), getIssue: vi.fn(() => new Promise<Awaited<ReturnType<NonNullable<ComposerPullRequestPort["getIssue"]>>>>((resolve) => { resolveIssue = resolve; })) };
  let query: string | null = "7";
  function Harness() { useComposerIssueSource(port, { kind: "local", cwd: "/repo" }, query, null); return null; }
  try {
    vi.useFakeTimers(); act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(180));
    expect(port.getIssue).toHaveBeenCalledTimes(1);
    query = "other"; act(() => root.render(createElement(Harness))); query = "7"; act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(180));
    expect(port.searchIssues).toHaveBeenCalledTimes(2); expect(port.getIssue).toHaveBeenCalledTimes(1);
    await act(async () => resolveIssue({ host: "github.com", repository: "a/b", number: 7, url: "https://github.com/a/b/issues/7", title: "Issue", state: "open", stateReason: null, body: "", commentCount: 0, author: null, labels: [], assignees: [] }));
  } finally { act(() => root.unmount()); host.remove(); vi.useRealTimers(); }
});

it("renders body-free issue search rows", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const row: import("@goat2/contracts-rs").IssueListItem = { host: "github.com", repository: "a/b", number: 8, url: "https://github.com/a/b/issues/8", title: "Fix search", state: "open", stateReason: null, commentCount: 0, author: null, labels: [], assignees: [], updatedAt: "2026-12-08T00:00:00Z" };
  const port: ComposerPullRequestPort = { searchIssues: vi.fn().mockResolvedValue({ items: [row], hasMore: false, incomplete: false }), listPullRequests: vi.fn(), getPullRequest: vi.fn() };
  let result!: ReturnType<typeof useComposerIssueSource>;
  function Harness() { result = useComposerIssueSource(port, { kind: "local", cwd: "/repo" }, "search", null); return null; }
  try { vi.useFakeTimers(); act(() => root.render(createElement(Harness))); await act(async () => vi.advanceTimersByTimeAsync(180)); expect(result.items.map((item) => item.label)).toEqual(["#8 Fix search"]); expect(result.error).toBe(false); }
  finally { act(() => root.unmount()); host.remove(); vi.useRealTimers(); }
});
