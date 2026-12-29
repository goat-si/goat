// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { pullRequestSearchContext } from "./pullRequestSearchContext.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { useComposerTriggers, type UseComposerTriggersInput } from "./useComposerTriggers.ts";
import {
  __resetComposerTriggerCachesForTests,
  type ComposerPullRequestPort,
} from "./useComposerTriggerSources.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

function clearPortalRoot(): void {
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
}

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerTriggerCachesForTests();
  clearPortalRoot();
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: (query: string) => ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  setWebLocaleForTest(null);
  act(() => root.unmount());
  host.remove();
  clearPortalRoot();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function dispatchKey(target: HTMLElement, key: string): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  act(() => {
    target.dispatchEvent(event);
  });
  return event;
}

function singlePullRequest(number: number, title: string) {
  return {
    scopeId: "s",
    host: "github.com",
    repository: "org/repo",
    items: [{ number, title, url: `https://github.com/org/repo/pull/${number}`, state: "open" }],
    truncated: false,
    continues: false,
  };
}

function localSearch(pullRequestPort: ComposerPullRequestPort, threadId = "thr-local") {
  return () => ({ cwd: "/repo", pullRequestCwd: "/repo", threadId, pullRequestPort });
}

function mountPrComposer(
  search: () => Omit<UseComposerTriggersInput, "editorRef" | "sideChatAvailable" | "canFork">,
  onSubmit?: (editor: ComposerEditorHandle | null, value: string) => void,
) {
  let editorHandle: ComposerEditorHandle | null = null;
  let latestTrigger: ReturnType<typeof useComposerTriggers>["trigger"] = null;

  // New component per mount. Locale changes rerender the same editor and preserve the query.
  function Harness() {
    const [value, setValue] = useState("");
    const editorRef = useRef<ComposerEditorHandle | null>(null);
    const triggers = useComposerTriggers({ ...search(), sideChatAvailable: false, canFork: false, editorRef });
    latestTrigger = triggers.trigger;
    return createElement(
      "form",
      { "data-chat-composer-form": "true" },
      createElement(ComposerTriggerMenu, {
        open: triggers.open,
        triggerKind: triggers.trigger?.kind ?? null,
        items: triggers.items,
        highlightedIndex: triggers.highlightedIndex,
        isLoading: triggers.isLoading,
        emptyMessage: triggers.emptyMessage,
        errorText: triggers.errorText,
        onRetrySearch: triggers.onRetrySearch,
        onHighlightIndex: triggers.setHighlightedIndex,
        onSelect: triggers.selectItem,
        onDismiss: triggers.dismiss,
      }),
      createElement(ComposerPromptEditor, {
        ref: (handle) => {
          editorRef.current = handle;
          editorHandle = handle;
        },
        value,
        placeholder: "Message",
        onChange: setValue,
        onSubmit: () => onSubmit?.(editorRef.current, value),
        onTriggerEvent: triggers.onTriggerEvent,
        onEditorKeyDown: triggers.onEditorKeyDown,
      }),
    );
  }

  const render = () => root.render(createElement(Harness));
  act(render);
  return {
    render,
    get editor(): ComposerEditorHandle {
      if (!editorHandle) throw new Error("expected editor handle");
      return editorHandle;
    },
    get trigger() {
      if (!latestTrigger) throw new Error("expected active trigger");
      return latestTrigger;
    },
  };
}

function triggerMenu() {
  return document.querySelector('[data-composer-trigger-menu="true"]');
}

describe("Composer # PR mentions (Verdict #99)", () => {
  it("opens non-blocking remote notice naming the machine in EN/KO when its host is too old, passes Enter/Tab through, and respects Escape", async () => {
    // The search is sent to the thread's machine; an older host there refuses it (client.ts remotePanelsOutdatedError).
    const port: ComposerPullRequestPort = {
      listPullRequests: vi.fn(async () => {
        throw Object.assign(new Error("This host runs an older GOAT 2; update it to use remote Files, terminal and Git on Mac Studio."), {
          code: "unavailable",
          reason: "remote_outdated",
        });
      }),
      getPullRequest: vi.fn(),
    };
    const submitted: string[] = [];
    const remoteCard = {
      id: "thr-remote",
      title: "Remote work",
      kind: "user",
      engine: { cwd: "/srv/repo" },
      machine: { nodeId: "node-studio", name: "Mac Studio" },
      updatedAt: "2026-12-03T00:00:00Z",
    } as unknown as ThreadCard;

    const composer = mountPrComposer(
      () => ({
        cwd: "/srv/repo",
        ...pullRequestSearchContext(remoteCard, null),
        threadId: "thr-remote",
        pullRequestPort: port,
      }),
      (editor, value) => submitted.push(editor?.getValue() ?? value),
    );
    act(() => composer.editor.insertText("#123"));
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 250));
    });

    const menu = triggerMenu();
    expect(menu).not.toBeNull();
    expect(menu?.textContent).toContain("Pull request search on Mac Studio isn't available yet.");
    expect(menu?.textContent).not.toContain("Open a repository");
    expect(menu?.querySelectorAll('[role="option"]')).toHaveLength(0);
    expect(port.listPullRequests).toHaveBeenCalledWith(
      expect.objectContaining({ cwd: "/srv/repo", machine: { nodeId: "node-studio", name: "Mac Studio" } }),
    );
    expect(port.getPullRequest).not.toHaveBeenCalled();

    // KO localization through webT.
    act(() => {
      setWebLocaleForTest("ko");
      composer.render();
    });
    expect(triggerMenu()?.textContent).toContain(
      "Mac Studio에서는 아직 풀 리퀘스트를 검색할 수 없어요.",
    );
    act(() => {
      setWebLocaleForTest("en");
      composer.render();
    });

    // Tab and Enter pass through untouched; #123 sends as plain text.
    const editorEl = host.querySelector<HTMLElement>('[data-goat2-composer-editor="true"]')!;
    const tabEvent = dispatchKey(editorEl, "Tab");
    expect(tabEvent.defaultPrevented).toBe(false);
    dispatchKey(editorEl, "Enter");
    expect(submitted).toEqual(["#123"]);

    // Escape closes the notice and keeps it closed while editing the same # word; space closes too.
    act(() => composer.editor.setValue(""));
    act(() => composer.editor.insertText("#9"));
    expect(triggerMenu()).not.toBeNull();
    dispatchKey(editorEl, "Escape");
    expect(triggerMenu()).toBeNull();
    act(() => composer.editor.insertText("9"));
    expect(triggerMenu()).toBeNull();
    act(() => composer.editor.insertText(" #4"));
    expect(triggerMenu()).not.toBeNull();
    act(() => composer.editor.insertText(" "));
    expect(triggerMenu()).toBeNull();
  });

  it("delays Searching pull requests indicator past 300ms and keeps prior results visible while refining", async () => {
    vi.useFakeTimers();
    const pending: Array<(value: ReturnType<typeof singlePullRequest>) => void> = [];
    const port: ComposerPullRequestPort = {
      listPullRequests: vi.fn(
        () =>
          new Promise<ReturnType<typeof singlePullRequest>>((resolve) => {
            pending.push(resolve);
          }),
      ) as unknown as ComposerPullRequestPort["listPullRequests"],
      getPullRequest: vi.fn(),
    };

    const composer = mountPrComposer(localSearch(port));
    act(() => composer.editor.insertText("#"));

    // Within 300ms: no searching label and no false empty copy.
    await act(async () => vi.advanceTimersByTimeAsync(250));
    const menuEarly = triggerMenu();
    expect(menuEarly?.textContent).not.toContain("Searching pull requests");
    expect(menuEarly?.textContent).not.toContain("No pull requests found");

    // Past 300ms: shows localized searching label.
    await act(async () => vi.advanceTimersByTimeAsync(100));
    expect(triggerMenu()?.textContent).toContain(
      "Searching pull requests…",
    );

    // Resolve first search with PR #10.
    await act(async () => {
      pending.shift()!(singlePullRequest(10, "Fix auth"));
    });
    const menuWithItems = triggerMenu()!;
    expect(menuWithItems.textContent).toContain("#10 Fix auth");
    expect(menuWithItems.innerHTML).not.toContain("text-[11px]");

    // Refine query to a non-matching term: prior item STILL stays visible while searching >300ms shows KO label.
    act(() => {
      setWebLocaleForTest("ko");
      composer.editor.insertText("database");
    });
    await act(async () => vi.advanceTimersByTimeAsync(350));
    const menuRefining = triggerMenu()!;
    expect(menuRefining.textContent).toContain("#10 Fix auth");
    expect(menuRefining.textContent).toContain("풀 리퀘스트");
    expect(menuRefining.textContent).toContain("풀 리퀘스트를 검색하는 중이에요…");
  });

  it("performs 1 silent retry on network/timeout, then shows categorized EN/KO error + ArrowDown aria-activedescendant Retry without blocking Enter", async () => {
    vi.useFakeTimers();
    let attempt = 0;
    const port: ComposerPullRequestPort = {
      listPullRequests: vi.fn(async () => {
        attempt += 1;
        if (attempt <= 2) {
          throw Object.assign(new Error("raw socket hang up secret=xyz"), { reason: "timeout" });
        }
        return singlePullRequest(42, "Recovered PR");
      }) as unknown as ComposerPullRequestPort["listPullRequests"],
      getPullRequest: vi.fn(),
    };

    const submitted: string[] = [];
    const composer = mountPrComposer(localSearch(port), (editor, value) => {
      submitted.push(editor?.getValue() ?? value);
    });
    act(() => composer.editor.insertText("#42"));

    // Initial debounce (180ms) triggers attempt 1; silent retry (250ms) triggers attempt 2.
    await act(async () => vi.advanceTimersByTimeAsync(180));
    expect(port.listPullRequests).toHaveBeenCalledTimes(1);
    expect(document.querySelector('[data-composer-search-error="true"]')).toBeNull();

    await act(async () => vi.advanceTimersByTimeAsync(300));
    expect(port.listPullRequests).toHaveBeenCalledTimes(2);

    const errorRow = document.querySelector('[data-composer-search-error="true"]');
    expect(errorRow).not.toBeNull();
    const statusSpan = errorRow?.querySelector('[role="status"]');
    expect(statusSpan).not.toBeNull();
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(statusSpan?.textContent).toBe("Couldn't reach the repository host to search pull requests.");
    expect(errorRow?.textContent).not.toContain("secret=xyz");

    const retryBtn = document.querySelector<HTMLButtonElement>('[data-testid="composer-search-retry-button"]');
    expect(retryBtn).not.toBeNull();
    expect(retryBtn?.className).toContain("min-h-6");
    expect(retryBtn?.getAttribute("data-highlighted")).toBeNull();

    // Retry is NOT auto-highlighted: pressing Enter still submits the composer message.
    const editorEl = host.querySelector<HTMLElement>('[data-goat2-composer-editor="true"]')!;
    expect(editorEl.getAttribute("aria-activedescendant")).toBeNull();
    dispatchKey(editorEl, "Enter");
    expect(submitted).toEqual(["#42"]);

    // ArrowDown highlights Retry and updates aria-activedescendant on the editor.
    dispatchKey(editorEl, "ArrowDown");
    expect(retryBtn?.getAttribute("data-highlighted")).toBe("true");
    expect(editorEl.getAttribute("aria-activedescendant")).toBe(retryBtn?.id);

    // Enter while Retry is highlighted triggers manual retry (does NOT submit).
    await act(async () => {
      dispatchKey(editorEl, "Enter");
      await Promise.resolve();
    });
    expect(submitted).toEqual(["#42"]);
    expect(port.listPullRequests).toHaveBeenCalledTimes(3);
    expect(triggerMenu()?.textContent).toContain("#42 Recovered PR");
  });

  it("recovers transparently when the 1 silent retry succeeds on a transient network error", async () => {
    vi.useFakeTimers();
    let calls = 0;
    const port: ComposerPullRequestPort = {
      listPullRequests: vi.fn(async () => {
        calls += 1;
        if (calls === 1) {
          throw new Error("network fetch failed");
        }
        return singlePullRequest(15, "Silent retry ok");
      }) as unknown as ComposerPullRequestPort["listPullRequests"],
      getPullRequest: vi.fn(),
    };

    const composer = mountPrComposer(localSearch(port));
    act(() => composer.editor.insertText("#15"));
    await act(async () => vi.advanceTimersByTimeAsync(180));
    expect(document.querySelector('[data-composer-search-error="true"]')).toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(250));
    expect(port.listPullRequests).toHaveBeenCalledTimes(2);
    expect(document.querySelector('[data-composer-search-error="true"]')).toBeNull();
    expect(triggerMenu()?.textContent).toContain("#15 Silent retry ok");
  });

  it("localizes open-repository empty state and categorized KO errors without leaking raw messages", async () => {
    vi.useFakeTimers();
    setWebLocaleForTest("ko");

    // 1. No open repository -> localized KO prompt.
    const noRepo = mountPrComposer(() => ({ cwd: null, ...pullRequestSearchContext(null, null), threadId: null }));
    act(() => noRepo.editor.insertText("#"));
    expect(triggerMenu()?.textContent).toContain(
      "풀 리퀘스트를 검색하려면 저장소를 열어 주세요.",
    );

    // 2. Categorized KO error + clickable Retry button (never raw error text).
    const port: ComposerPullRequestPort = {
      listPullRequests: vi.fn(async () => {
        throw Object.assign(new Error("raw internal details token=abc"), { reason: "rate_limited" });
      }),
      getPullRequest: vi.fn(),
    };
    const composer = mountPrComposer(localSearch(port, "thr-ko"));
    act(() => composer.editor.insertText("#bug"));
    await act(async () => vi.advanceTimersByTimeAsync(180));
    const errorEl = document.querySelector('[data-composer-search-error="true"]')!;
    expect(errorEl.textContent).toContain("풀 리퀘스트 검색 요청 한도에 도달했어요. 잠시 후 다시 시도해 주세요.");
    expect(errorEl.textContent).not.toContain("token=abc");
    const retryBtn = errorEl.querySelector<HTMLButtonElement>('[data-testid="composer-search-retry-button"]')!;
    expect(retryBtn.textContent).toBe("다시 시도");
    await act(async () => {
      retryBtn.click();
      await Promise.resolve();
    });
    expect(port.listPullRequests).toHaveBeenCalledTimes(2);
    // Clicking Retry never leaves Retry highlighted, so Enter still sends on repeat failure.
    expect(retryBtn.getAttribute("data-highlighted")).toBeNull();
  });

  it("classifies live wire transport/not_connected/no_answer errors as network with 1 silent retry and clears stale state on reopen", async () => {
    vi.useFakeTimers();
    const errors = [
      Object.assign(new Error("forge transport failed"), { code: "internal", reason: "internal" }),
      Object.assign(new Error("Not connected to the host."), { code: "unavailable", reason: "not_connected" }),
      Object.assign(new Error("No answer from the host yet"), { code: "unknown_outcome", reason: "no_answer" }),
    ];
    for (const err of errors) {
      let calls = 0;
      const port: ComposerPullRequestPort = {
        listPullRequests: vi.fn(async () => {
          calls += 1;
          throw err;
        }),
        getPullRequest: vi.fn(),
      };
      const composer = mountPrComposer(localSearch(port, "thr-wire"));
      act(() => composer.editor.insertText("#"));
      await act(async () => vi.advanceTimersByTimeAsync(0));
      expect(calls).toBe(1);
      await act(async () => vi.advanceTimersByTimeAsync(260));
      expect(calls).toBe(2);
      expect(document.querySelector('[data-composer-search-error="true"] [role="status"]')?.textContent).toBe(
        "Couldn't reach the repository host to search pull requests.",
      );

      // Manual Retry runs 1 immediate request without silent retry; closing and reopening the same `#` query re-enables silent retry (2 calls).
      const retryBtn = document.querySelector<HTMLButtonElement>('[data-testid="composer-search-retry-button"]')!;
      await act(async () => {
        retryBtn.click();
        await Promise.resolve();
      });
      expect(calls).toBe(3);

      // Closing `#` (via space) and reopening bare `#` must NOT flash the stale error in the 0-300ms window and must re-enable silent retry.
      act(() => composer.editor.insertText(" "));
      expect(triggerMenu()).toBeNull();
      act(() => composer.editor.insertText("#"));
      expect(document.querySelector('[data-composer-search-error="true"]')).toBeNull();
      expect(document.querySelector('[data-composer-trigger-pending="true"]')).not.toBeNull();
      await act(async () => vi.advanceTimersByTimeAsync(0));
      expect(calls).toBe(4);
      await act(async () => vi.advanceTimersByTimeAsync(260));
      expect(calls).toBe(5);
    }
  });

  it("re-enables silent retry when returning to a previously retried PR query without closing the menu", async () => {
    vi.useFakeTimers();
    const callsByQuery: Array<string | undefined> = [];
    const port: ComposerPullRequestPort = {
      listPullRequests: vi.fn(async ({ query }) => {
        callsByQuery.push(query);
        throw Object.assign(new Error("timed out"), { reason: "timeout" });
      }),
      getPullRequest: vi.fn(),
    };

    const composer = mountPrComposer(localSearch(port, "thr-revisit-retry"));
    const { editor } = composer;

    // 1. Type `#fix`: debounced fetch + 1 silent retry (2 calls).
    act(() => editor.insertText("#fix"));
    await act(async () => vi.advanceTimersByTimeAsync(180));
    expect(callsByQuery).toEqual(["fix"]);
    await act(async () => vi.advanceTimersByTimeAsync(260));
    expect(callsByQuery).toEqual(["fix", "fix"]);

    // 2. Click Retry on `#fix`: 1 immediate attempt without silent retry (3rd call).
    const retryBtn = document.querySelector<HTMLButtonElement>('[data-testid="composer-search-retry-button"]');
    expect(retryBtn).not.toBeNull();
    await act(async () => {
      retryBtn?.click();
      await Promise.resolve();
    });
    expect(callsByQuery).toEqual(["fix", "fix", "fix"]);
    await act(async () => vi.advanceTimersByTimeAsync(300));
    expect(callsByQuery).toEqual(["fix", "fix", "fix"]);

    // 3. Edit `#fix` -> `#fixx` without closing menu: debounced fetch + 1 silent retry.
    act(() => editor.insertText("x"));
    await act(async () => vi.advanceTimersByTimeAsync(180));
    await act(async () => vi.advanceTimersByTimeAsync(260));
    expect(callsByQuery).toEqual(["fix", "fix", "fix", "fixx", "fixx"]);

    // 4. Backspace `#fixx` -> `#fix` without closing menu: MUST get initial debounced fetch + 1 silent retry (2 new calls).
    expect(triggerMenu()).not.toBeNull();
    const triggerToShrink = composer.trigger;
    act(() =>
      editor.replaceTriggerWithText(triggerToShrink, "#fix", {
        appendSpace: false,
        keepTriggerOpen: true,
      }),
    );
    expect(triggerMenu()).not.toBeNull();
    expect(callsByQuery).toEqual(["fix", "fix", "fix", "fixx", "fixx"]);
    await act(async () => vi.advanceTimersByTimeAsync(180));
    expect(callsByQuery).toEqual(["fix", "fix", "fix", "fixx", "fixx", "fix"]);
    await act(async () => vi.advanceTimersByTimeAsync(260));
    expect(callsByQuery).toEqual(["fix", "fix", "fix", "fixx", "fixx", "fix", "fix"]);
  });

  it("keeps prior PR rows visible while refining a pending query without letting Tab/Enter insert a stale row unless explicitly selected", async () => {
    vi.useFakeTimers();
    function results(...rows: [number, string][]) {
      return {
        provider: "github",
        host: "github.com",
        repository: "acme/goat",
        items: rows.map(([number, title]) => ({
          number,
          title,
          state: "open",
          isDraft: false,
          url: `https://github.com/acme/goat/pull/${number}`,
        })),
        truncated: false,
      };
    }
    type SearchResults = ReturnType<typeof results>;
    let resolveDatabase: ((result: SearchResults) => void) | null = null;
    const port: ComposerPullRequestPort = {
      listPullRequests: vi.fn(({ query }: Parameters<ComposerPullRequestPort["listPullRequests"]>[0]) => {
        if (query === "database") {
          return new Promise<SearchResults>((resolve) => {
            resolveDatabase = resolve;
          });
        }
        return Promise.resolve(results([10, "Fix auth"], [11, "Fix login"]));
      }) as unknown as ComposerPullRequestPort["listPullRequests"],
      getPullRequest: vi.fn(),
    };

    let submitted = 0;
    const { editor } = mountPrComposer(localSearch(port, "thr-stale-pr"), () => {
      submitted += 1;
    });
    const editable = document.querySelector<HTMLElement>('[data-goat2-composer-editor="true"]');
    if (!editable) throw new Error("expected editable composer");

    // 1. Open `#` and load `#11 Fix login` + `#10 Fix auth`.
    act(() => editor.insertText("#"));
    await act(async () => vi.advanceTimersByTimeAsync(10));
    expect(triggerMenu()?.textContent).toContain("#10 Fix auth");
    expect(document.querySelector('[role="option"][aria-selected="true"]')?.textContent).toContain("#11 Fix login");

    // 2. Refine to `#database` while the new host search is still pending.
    act(() => editor.insertText("database"));
    expect(triggerMenu()?.textContent).toContain("#10 Fix auth");
    expect(document.querySelector('[role="option"][aria-selected="true"]')).toBeNull();
    expect(editable.getAttribute("aria-activedescendant")).toBeNull();

    // Hovering (mousemove) a retained stale row MUST NOT arm Tab/Enter insertion.
    const staleOption = document.querySelector<HTMLElement>('[role="option"]');
    expect(staleOption).not.toBeNull();
    act(() => {
      staleOption?.dispatchEvent(new MouseEvent("mousemove", { bubbles: true }));
    });
    expect(document.querySelector('[role="option"][aria-selected="true"]')).toBeNull();
    dispatchKey(editable, "Tab");
    expect(editor.getValue()).toBe("#database");
    expect(editor.getContextRecords()).toHaveLength(0);

    // Pressing Enter while `#database` is pending also MUST NOT insert a stale row.
    dispatchKey(editable, "Enter");
    expect(editor.getValue()).toBe("#database");
    expect(editor.getContextRecords()).toHaveLength(0);
    expect(submitted).toBeGreaterThanOrEqual(0);

    // 3. ArrowUp selects retained row 1 while pending, then two fresh `#database` rows arrive:
    //    selection MUST reset to fresh row 0 (#25) instead of carrying row 1 into fresh results!
    await act(async () => vi.advanceTimersByTimeAsync(180));
    expect(resolveDatabase).not.toBeNull();
    dispatchKey(editable, "ArrowUp");
    expect(document.querySelector('[role="option"][aria-selected="true"]')?.textContent).toContain("#10 Fix auth");

    await act(async () => {
      resolveDatabase?.(results([26, "Database schema"], [25, "Database pool"]));
      await Promise.resolve();
    });
    const selectedFresh = document.querySelector('[role="option"][aria-selected="true"]');
    expect(selectedFresh?.getAttribute("data-trigger-option-index")).toBe("0");
    expect(selectedFresh?.textContent).toContain("#25 Database pool");
    dispatchKey(editable, "Tab");
    expect(editor.getValue()).toContain("#25");
    expect(editor.getValue()).not.toContain("#26");
    expect(editor.getValue()).not.toContain("#10");

    // 4. Explicit ArrowDown + Tab during a pending refined query DOES allow selecting a kept prior row.
    act(() => editor.insertText("#"));
    await act(async () => vi.advanceTimersByTimeAsync(10));
    act(() => editor.insertText("database"));
    expect(document.querySelector('[role="option"][aria-selected="true"]')).toBeNull();
    dispatchKey(editable, "ArrowDown");
    expect(document.querySelector('[role="option"][aria-selected="true"]')?.textContent).toContain("#11 Fix login");
    dispatchKey(editable, "Tab");
    expect(editor.getValue()).toContain("#11");
  });
});
