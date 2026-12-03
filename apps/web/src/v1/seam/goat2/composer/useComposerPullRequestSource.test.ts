// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { pullRequestSearchContext } from "../../../../composer/pullRequestSearchContext.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { useComposerTriggers } from "./useComposerTriggers.ts";
import { useComposerTriggerSources } from "./useComposerTriggerSources.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("routes PR searches to the thread worktree, blocks remote searches, and keeps @ threads available", async () => {
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  const page = { scopeId: "s", host: "github.com", repository: "a/b", items: [], truncated: false, continues: false };
  const port = { listPullRequests: vi.fn(async () => page), getPullRequest: vi.fn() };
  const card = { id: "other", title: "Other thread", kind: "human", engine: { cwd: "/main" }, updatedAt: "2026-12-01" } as ThreadCard;
  let remote = false;
  let worktree: string | null = "/worktree";
  let current!: ReturnType<typeof useComposerTriggers>;
  const editorRef = { current: null };
  function Harness() {
    const active = { ...card, workspace: worktree ? { worktreePath: worktree } : undefined, machine: remote ? { nodeId: "remote", name: "Remote" } : undefined } as ThreadCard;
    current = useComposerTriggers({ cwd: "/main", ...pullRequestSearchContext(active, null), threadId: "active", sideChatAvailable: false, canFork: false, editorRef, pullRequestPort: port, cardsOverride: { other: card } });
    return createElement(ComposerPromptEditor, { value: "", placeholder: "Message", title: remote ? "Pull request search is unavailable for threads on another machine." : undefined, onChange: () => {}, onSubmit: () => {} });
  }
  const trigger = (kind: "pull-request" | "path", query: string) => ({ type: "edit" as const, trigger: { kind, query, rangeStart: 0, rangeEnd: query.length + 1, pmFrom: 0, pmTo: query.length + 1, hasTrailingSpace: false } });
  try {
    vi.useFakeTimers();
    act(() => root.render(createElement(Harness)));
    act(() => current.onTriggerEvent(trigger("pull-request", "")));
    await act(async () => vi.advanceTimersByTimeAsync(0));
    expect(port.listPullRequests).toHaveBeenLastCalledWith(expect.objectContaining({ cwd: "/worktree" }));
    worktree = null;
    act(() => root.render(createElement(Harness)));
    await act(async () => vi.advanceTimersByTimeAsync(0));
    expect(port.listPullRequests).toHaveBeenLastCalledWith(expect.objectContaining({ cwd: "/main" }));
    port.listPullRequests.mockClear();
    remote = true;
    act(() => root.render(createElement(Harness)));
    await act(async () => vi.advanceTimersByTimeAsync(500));
    expect(current.open).toBe(true);
    expect(current.items).toHaveLength(0);
    expect(current.emptyMessage).toBe("Pull request search on Remote isn't available yet.");
    expect(port.listPullRequests).not.toHaveBeenCalled();
    expect(port.getPullRequest).not.toHaveBeenCalled();
    expect(container.querySelector('[role="textbox"]')?.getAttribute("title")).toBe("Pull request search is unavailable for threads on another machine.");
    act(() => current.onTriggerEvent(trigger("path", "Other")));
    expect(current.open).toBe(true);
    expect(current.items.some((item) => item.kind === "thread" && item.label === "Other thread")).toBe(true);
  } finally { act(() => root.unmount()); container.remove(); vi.useRealTimers(); }
});

it("debounces pull request search and discards responses for an old query", async () => {
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  let query = "first";
  let current!: ReturnType<typeof useComposerTriggerSources>;
  const pending = new Map<string, (value: any) => void>();
  const port = { listPullRequests: vi.fn(({ query: q }: { query?: string }) => new Promise((resolve) => pending.set(q ?? "", resolve))), getPullRequest: vi.fn() };
  let activePort: typeof port | undefined = port;
  function Harness() {
    current = useComposerTriggerSources({ trigger: { kind: "pull-request", query, rangeStart: 0, rangeEnd: query.length + 1, pmFrom: 0, pmTo: query.length + 1, hasTrailingSpace: false }, cwd: "/repo", threadId: null, sideChatAvailable: false, canFork: false, pullRequestPort: activePort });
    return null;
  }
  try {
    vi.useFakeTimers();
    act(() => root.render(createElement(Harness)));
    await act(async () => vi.advanceTimersByTimeAsync(179));
    expect(port.listPullRequests).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTimeAsync(1));
    expect(port.listPullRequests).toHaveBeenCalledOnce();
    query = "second"; act(() => root.render(createElement(Harness)));
    await act(async () => { pending.get("first")!({ scopeId: "s", host: "github.com", repository: "a/b", items: [{ number: 1, title: "first", url: "https://github.com/a/b/pull/1", state: "open" }], truncated: false, continues: false }); });
    expect(current.items).toHaveLength(0);
    await act(async () => vi.advanceTimersByTimeAsync(180));
    await act(async () => { pending.get("second")!({ scopeId: "s", host: "github.com", repository: "a/b", items: [{ number: 2, title: "second", url: "https://github.com/a/b/pull/2", state: "open" }], truncated: false, continues: false }); });
    expect(current.items.map((item) => item.label)).toContain("#2 second");
    activePort = undefined; act(() => root.render(createElement(Harness)));
    expect(current.items).toHaveLength(0);
  } finally { act(() => root.unmount()); container.remove(); vi.useRealTimers(); }
});

it("does not start the numeric lookup after the thread becomes remote", async () => {
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  let resolvePage!: (value: any) => void;
  const port = { listPullRequests: vi.fn(() => new Promise((resolve) => { resolvePage = resolve; })), getPullRequest: vi.fn() };
  let remote = false;
  let current!: ReturnType<typeof useComposerTriggers>;
  function Harness() {
    current = useComposerTriggers({ cwd: "/repo", remoteThread: remote, threadId: "active", sideChatAvailable: false, canFork: false, editorRef: { current: null }, pullRequestPort: port });
    return null;
  }
  try {
    vi.useFakeTimers();
    act(() => root.render(createElement(Harness)));
    act(() => current.onTriggerEvent({ type: "edit", trigger: { kind: "pull-request", query: "77", rangeStart: 0, rangeEnd: 3, pmFrom: 0, pmTo: 3, hasTrailingSpace: false } }));
    await act(async () => vi.advanceTimersByTimeAsync(180));
    expect(port.listPullRequests).toHaveBeenCalledOnce();
    remote = true;
    act(() => root.render(createElement(Harness)));
    await act(async () => resolvePage({ scopeId: "s", host: "github.com", repository: "a/b", items: [], truncated: false, continues: false }));
    expect(port.getPullRequest).not.toHaveBeenCalled();
    expect(current.open).toBe(true);
    expect(current.items).toHaveLength(0);
    expect(current.emptyMessage).toBe("Pull request search on another machine isn't available yet.");
  } finally { act(() => root.unmount()); container.remove(); vi.useRealTimers(); }
});

it("looks up an exact number outside the recent page and inserts a PR chip", async () => {
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  const replace = vi.fn();
  const editorRef = { current: { replaceTriggerWithChip: replace } as unknown as ComposerEditorHandle };
  let current!: ReturnType<typeof useComposerTriggers>;
  const summary = { host: "github.com", repository: "a/b", number: 77, title: "Fix", url: "https://github.com/a/b/pull/77", state: "open" as const, isDraft: false, headBranch: "feature", baseBranch: "main", updatedAt: null, syncedAt: "2026-12-01T00:00:00Z" };
  const port = { listPullRequests: vi.fn(async () => ({ scopeId: "s", host: "github.com", repository: "a/b", items: [], truncated: false, continues: false })), getPullRequest: vi.fn(async () => ({ summary })) };
  function Harness() { current = useComposerTriggers({ cwd: "/repo", threadId: null, sideChatAvailable: false, canFork: false, editorRef, pullRequestPort: port }); return null; }
  try {
    vi.useFakeTimers(); act(() => root.render(createElement(Harness)));
    act(() => current.onTriggerEvent({ type: "edit", trigger: { kind: "pull-request", query: "77", rangeStart: 0, rangeEnd: 3, pmFrom: 0, pmTo: 3, hasTrailingSpace: false } }));
    await act(async () => vi.advanceTimersByTimeAsync(180));
    expect(port.getPullRequest).toHaveBeenCalledWith({ cwd: "/repo", pullRequest: { host: "github.com", repository: "a/b", number: 77 } });
    const item = current.items.find((item) => item.kind === "pull-request");
    expect(item).toBeDefined();
    act(() => current.selectItem(item!));
    expect(replace).toHaveBeenCalledWith(expect.anything(), expect.objectContaining({ type: "composer-tab", attrs: expect.objectContaining({ url: summary.url }) }));
  } finally { act(() => root.unmount()); container.remove(); vi.useRealTimers(); }
});
