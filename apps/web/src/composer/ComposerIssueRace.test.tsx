// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { useComposerTriggers } from "./useComposerTriggers.ts";
import type { ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
it("keeps the highlighted pull request when issues arrive before Enter", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const replies: Array<(x: { items: {number:number;title:string;url:string;state:"open"}[];hasMore:boolean;incomplete:boolean }) => void> = [];
  const port = { listPullRequests: vi.fn().mockResolvedValue({ scopeId: "s", host: "github.com", repository: "a/b", items: [{ number: 10, title: "Fix bug", url: "https://github.com/a/b/pull/10", state: "open", isDraft: false }], truncated: false, continues: false }), getPullRequest: vi.fn(), searchIssues: vi.fn(() => new Promise<Parameters<typeof replies.push>[0] extends (value: infer P) => void ? P : never>((resolve) => replies.push(resolve))) };
  const insert = vi.fn(); const editorRef = { current: { replaceTriggerWithChip: insert } as unknown as ComposerEditorHandle };
  let current!: ReturnType<typeof useComposerTriggers>;
  function Harness() { current = useComposerTriggers({ cwd: "/repo", threadId: null, sideChatAvailable: false, canFork: false, editorRef, pullRequestPort: port }); return null; }
  try {
    vi.useFakeTimers(); act(() => root.render(createElement(Harness)));
    act(() => current.onTriggerEvent({ type: "edit", trigger: { kind: "pull-request", query: "fix", rangeStart: 0, rangeEnd: 4, pmFrom: 0, pmTo: 4, hasTrailingSpace: false } }));
    await act(async () => vi.advanceTimersByTimeAsync(180)); act(() => current.setHighlightedIndex(0));
    await act(async () => { replies.forEach((resolve) => resolve({ items: [{ number: 11, title: "Fix issue", url: "https://github.com/a/b/issues/11", state: "open" }], hasMore: false, incomplete: false })); });
    act(() => current.onEditorKeyDown(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })));
    expect(JSON.stringify(insert.mock.calls)).toContain("https://github.com/a/b/pull/10");
  } finally { act(() => root.unmount()); host.remove(); vi.useRealTimers(); }
});
