// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { toastManager } from "../../../components/ui/toast.tsx";
import {
  executeCheckpointRollback,
  isTurnSummaryReverted,
  useCheckpointRollbackStore,
  type ThreadRevertedState,
} from "../../state/checkpointRollback.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import {
  PR_SEARCH_DEBOUNCE_MS,
  PR_SILENT_RETRY_DELAY_MS,
} from "./useComposerPullRequestSource.ts";
import { useComposerTriggers, type UseComposerTriggersInput } from "./useComposerTriggers.ts";
import { __resetComposerTriggerCachesForTests, type ComposerPullRequestPort, type WorkspacePathSearchPort } from "./useComposerTriggerSources.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const REVERTED_STORAGE_KEY = "goat2:reverted-checkpoints:v1";

let host: HTMLDivElement;
let root: Root;

function clearPortalRoot(): void {
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
}

function mustFind<T>(value: T | null | undefined, label: string): T {
  if (value === null || value === undefined) throw new Error(`Missing: ${label}`);
  return value;
}

function dispatchKey(target: HTMLElement, key: string): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  act(() => { target.dispatchEvent(event); });
  return event;
}

function renderComposerHarness(
  options: Omit<UseComposerTriggersInput, "editorRef" | "sideChatAvailable" | "canFork">,
  onSubmit?: (text: string) => void,
): { readonly getEditor: () => ComposerEditorHandle } {
  let editorHandle: ComposerEditorHandle | null = null;
  function Harness() {
    const [value, setValue] = useState("");
    const editorRef = useRef<ComposerEditorHandle | null>(null);
    const triggers = useComposerTriggers({
      ...options,
      sideChatAvailable: false,
      canFork: false,
      editorRef,
    });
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
        onSubmit: () => onSubmit?.(editorRef.current?.getValue() ?? value),
        onTriggerEvent: triggers.onTriggerEvent,
        onEditorKeyDown: triggers.onEditorKeyDown,
      }),
    );
  }
  act(() => root.render(createElement(Harness)));
  return { getEditor: () => mustFind(editorHandle, "ComposerEditorHandle") };
}

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerTriggerCachesForTests();
  useCheckpointRollbackStore.getState().resetForTests();
  clearPortalRoot();
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: (media: string) => ({
        matches: false, media, onchange: null,
        addListener: () => {}, removeListener: () => {},
        addEventListener: () => {}, removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  setWebLocaleForTest(null);
  host.remove();
  clearPortalRoot();
  useCheckpointRollbackStore.getState().resetForTests();
  window.localStorage.clear();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const PR_ERROR_CASES: ReadonlyArray<readonly [reason: string, en: string, ko: string, silentRetry: boolean]> = [
  ["no_repository", "No supported Git remote found for this repository.", "이 저장소에서 지원하는 Git 원격을 찾지 못했어요.", false],
  ["authentication_required", "Sign in to your Git host to search pull requests.", "풀 리퀘스트를 검색하려면 Git 호스트에 로그인해 주세요.", false],
  ["forbidden", "You don't have access to search pull requests in this repository.", "이 저장소의 풀 리퀘스트에 접근할 권한이 없어요.", false],
  ["rate_limited", "Pull request search is rate limited. Try again in a moment.", "풀 리퀘스트 검색 요청 한도에 도달했어요. 잠시 후 다시 시도해 주세요.", false],
  ["payload_too_large", "Too many pull requests to list. Type a title or number to narrow the search.", "풀 리퀘스트가 너무 많아요. 제목이나 번호를 입력해 범위를 좁혀 주세요.", false],
  ["not_available", "Pull request search isn't available for this repository.", "이 저장소에서는 풀 리퀘스트를 검색할 수 없어요.", false],
  ["timeout", "Couldn't reach the repository host to search pull requests.", "저장소 호스트에 연결하지 못해 풀 리퀘스트를 검색할 수 없어요.", true],
  ["network", "Couldn't reach the repository host to search pull requests.", "저장소 호스트에 연결하지 못해 풀 리퀘스트를 검색할 수 없어요.", true],
  ["unknown_internal_failure", "Couldn't search pull requests.", "풀 리퀘스트를 검색하지 못했어요.", false],
];

describe("Lane N6 acceptance: PR error taxonomy, mixed-list keyboard/ARIA cycling, and multi-revert state", () => {
  it.each(PR_ERROR_CASES)(
    "categorizes PR error '%s' in EN and KO without raw leakage",
    async (reason, en, ko, silentRetry) => {
      vi.useFakeTimers();
      const rawSecret = `raw-internal-${reason}-secret=tok_999`;
      const port: ComposerPullRequestPort = {
        listPullRequests: vi.fn(async () => {
          throw Object.assign(new Error(rawSecret), { reason });
        }),
        getPullRequest: vi.fn(),
      };
      const { getEditor } = renderComposerHarness({
        cwd: "/repo",
        pullRequestCwd: "/repo",
        threadId: "thr-pr-errors",
        pullRequestPort: port,
      });

      act(() => getEditor().insertText("#fix"));
      await act(async () => vi.advanceTimersByTimeAsync(PR_SEARCH_DEBOUNCE_MS));
      expect(port.listPullRequests).toHaveBeenCalledTimes(1);

      if (silentRetry) {
        expect(document.querySelector('[data-composer-search-error="true"]')).toBeNull();
        await act(async () => vi.advanceTimersByTimeAsync(PR_SILENT_RETRY_DELAY_MS));
        expect(port.listPullRequests).toHaveBeenCalledTimes(2);
      }

      // Advance well past retry delay to prove non-network errors never retry and network retries only once.
      await act(async () => vi.advanceTimersByTimeAsync(PR_SILENT_RETRY_DELAY_MS + 300));
      expect(port.listPullRequests).toHaveBeenCalledTimes(silentRetry ? 2 : 1);

      const errorRow = mustFind(document.querySelector<HTMLElement>('[data-composer-search-error="true"]'), "PR error row");
      const statusSpan = mustFind(errorRow.querySelector<HTMLElement>('[role="status"]'), "PR error status span");
      expect(document.querySelector('[role="alert"]')).toBeNull();
      expect(statusSpan.textContent).toBe(en);
      expect(document.body.textContent).not.toContain(rawSecret);

      const retryBtn = mustFind(errorRow.querySelector<HTMLButtonElement>('[data-testid="composer-search-retry-button"]'), "Retry button");
      expect(retryBtn.textContent).toBe("Retry");

      act(() => setWebLocaleForTest("ko"));
      expect(errorRow.textContent).toContain(ko);
      expect(document.body.textContent).not.toContain(rawSecret);
      expect(retryBtn.textContent).toBe("다시 시도");
    },
  );

  it("cycles ArrowDown/ArrowUp across option rows and the error Retry footer while syncing aria-activedescendant", async () => {
    vi.useFakeTimers();
    let searchAttempts = 0;
    const pathPort: WorkspacePathSearchPort = {
      search: vi.fn(async () => {
        searchAttempts += 1;
        if (searchAttempts === 1) throw new Error("simulated fs search failure");
        return { entries: [{ path: "src/zzz-recovered.ts", kind: "file" as const }], truncated: false };
      }),
    };
    const cards = {
      "thr-active": { id: "thr-active", kind: "user", title: "Active thread", updatedAt: "2026-12-03T10:00:00Z", engine: { cwd: "/repo" } },
      "thr-a": { id: "thr-a", kind: "user", title: "zzz Alpha", updatedAt: "2026-12-03T09:00:00Z", engine: { cwd: "/repo" } },
      "thr-b": { id: "thr-b", kind: "user", title: "zzz Beta", updatedAt: "2026-12-03T08:00:00Z", engine: { cwd: "/repo" } },
    } as unknown as Record<string, ThreadCard>;

    const submitted: string[] = [];
    const { getEditor } = renderComposerHarness(
      {
        cwd: "/repo",
        threadId: "thr-active",
        pathSearchPort: pathPort,
        cardsOverride: cards,
        globalSkillsOverride: [],
        disabledBuiltInSkillsOverride: ["goat-docs", "goat-discipline"],
      },
      (text) => submitted.push(text),
    );

    act(() => getEditor().insertText("@zzz"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });

    const editorEl = mustFind(host.querySelector<HTMLElement>('[data-goat2-composer-editor="true"]'), "editor");
    const listbox = mustFind(document.querySelector<HTMLElement>('[role="listbox"]'), "listbox");
    const options = Array.from(listbox.querySelectorAll<HTMLElement>('[role="option"]'));
    expect(options).toHaveLength(2);
    const opt0 = mustFind(options[0], "option 0");
    const opt1 = mustFind(options[1], "option 1");
    const retryBtn = mustFind(
      document.querySelector<HTMLButtonElement>('[data-testid="composer-search-retry-button"]'),
      "Retry button alongside items",
    );

    // Initial state: option 0 active, aria-controls + aria-activedescendant synced.
    expect(editorEl.getAttribute("aria-controls")).toBe(listbox.id);
    expect(editorEl.getAttribute("aria-activedescendant")).toBe(opt0.id);
    expect(opt0.getAttribute("aria-selected")).toBe("true");
    expect(retryBtn.getAttribute("data-highlighted")).toBeNull();

    // ArrowDown: opt0 -> opt1 -> Retry -> wraps to opt0.
    dispatchKey(editorEl, "ArrowDown");
    expect(editorEl.getAttribute("aria-activedescendant")).toBe(opt1.id);
    expect(opt1.getAttribute("aria-selected")).toBe("true");

    dispatchKey(editorEl, "ArrowDown");
    expect(editorEl.getAttribute("aria-activedescendant")).toBe(retryBtn.id);
    expect(opt0.getAttribute("aria-selected")).toBe("false");
    expect(opt1.getAttribute("aria-selected")).toBe("false");
    expect(retryBtn.getAttribute("data-highlighted")).toBe("true");

    dispatchKey(editorEl, "ArrowDown");
    expect(editorEl.getAttribute("aria-activedescendant")).toBe(opt0.id);
    expect(opt0.getAttribute("aria-selected")).toBe("true");
    expect(retryBtn.getAttribute("data-highlighted")).toBeNull();

    // ArrowUp: opt0 -> wraps to Retry -> opt1.
    dispatchKey(editorEl, "ArrowUp");
    expect(editorEl.getAttribute("aria-activedescendant")).toBe(retryBtn.id);
    expect(retryBtn.getAttribute("data-highlighted")).toBe("true");

    dispatchKey(editorEl, "ArrowUp");
    expect(editorEl.getAttribute("aria-activedescendant")).toBe(opt1.id);
    expect(opt1.getAttribute("aria-selected")).toBe("true");
    expect(retryBtn.getAttribute("data-highlighted")).toBeNull();

    // Return to Retry and press Enter: retries without submitting composer, clears error, re-syncs ARIA.
    dispatchKey(editorEl, "ArrowDown");
    expect(editorEl.getAttribute("aria-activedescendant")).toBe(retryBtn.id);
    await act(async () => {
      dispatchKey(editorEl, "Enter");
      await vi.advanceTimersByTimeAsync(10);
    });
    expect(submitted).toEqual([]);
    expect(pathPort.search).toHaveBeenCalledTimes(2);
    expect(document.querySelector('[data-composer-search-error="true"]')).toBeNull();

    const recoveredOptions = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]'));
    expect(recoveredOptions.some((el) => el.textContent?.includes("zzz-recovered.ts"))).toBe(true);
    expect(editorEl.getAttribute("aria-activedescendant")).toBe(mustFind(recoveredOptions[0], "recovered opt 0").id);

    dispatchKey(editorEl, "Escape");
    expect(editorEl.getAttribute("aria-activedescendant")).toBeNull();
    expect(editorEl.getAttribute("aria-controls")).toBeNull();
  });

  it("handles multi-revert stack transitions, forked turn:<runId> refs, and localStorage reload hydration", async () => {
    vi.spyOn(toastManager, "add").mockReturnValue("toast-acceptance");
    const threadId = "t-multi-revert";
    const fakeClient = {
      getSnapshot: () => ({
        state: {
          cards: {
            [threadId]: {
              id: threadId,
              engine: { cwd: "/repo" },
              lastRun: { runId: "r-2", finishedAt: "2026-12-03T10:05:00Z" },
            },
          },
        },
      }),
      revertCheckpoint: vi.fn(
        async (input: { readonly threadId: string; readonly turn?: number; readonly restoreFiles: boolean; readonly undo?: boolean }) => ({
          ok: true as const,
          value: {
            checkpointRevert: {
              revertedToTurn: input.turn ?? 0,
              restoredFiles: input.restoreFiles,
              undoAvailable: !input.undo && input.restoreFiles,
            },
          },
        }),
      ),
    } as unknown as HostClient;

    useCheckpointRollbackStore.getState().setThreadCheckpoints(threadId, {
      isGitRepo: true,
      loaded: true,
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: "2026-12-03T10:00:00Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: "2026-12-03T10:02:00Z", files: { count: 1, additions: 4, deletions: 1 } },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: "2026-12-03T10:04:00Z", files: { count: 1, additions: 6, deletions: 2 } },
      ],
    });

    const turn1 = { runId: "r-1", checkpointTurnCount: 1 };
    const turn2 = { runId: "r-2", checkpointTurnCount: 2 };
    const forkedTurn1 = { runId: "fork:parent:r-1", checkpointTurnCount: 0, checkpointRef: "turn:r-1" };
    const forkedTurn2 = { runId: "fork:parent:r-2", checkpointTurnCount: 0, checkpointRef: "turn:r-2" };
    const nonTurnRef = { runId: "fork:parent:r-2", checkpointTurnCount: 0, checkpointRef: "commit:r-2" };

    // 1. Revert to Turn 1 -> Turn 1 active, Turn 2 reverted (including forked checkpointRef turn:<runId>).
    expect((await executeCheckpointRollback({ client: fakeClient, threadId, turn: 1, restoreFiles: true, completedRunCount: 2 })).ok).toBe(true);
    const afterFirst = useCheckpointRollbackStore.getState().revertedByThread[threadId];
    expect(afterFirst).toMatchObject({ epochs: [{ targetTurn: 1, upToTurn: 2, revertedRunIds: ["r-2"] }] });
    expect(isTurnSummaryReverted(turn1, afterFirst)).toBe(false);
    expect(isTurnSummaryReverted(turn2, afterFirst)).toBe(true);
    expect(isTurnSummaryReverted(forkedTurn1, afterFirst)).toBe(false);
    expect(isTurnSummaryReverted(forkedTurn2, afterFirst)).toBe(true);
    expect(isTurnSummaryReverted(nonTurnRef, afterFirst)).toBe(false);

    // 2. Revert to Turn 0 -> both Turn 1 and Turn 2 reverted, undo slot holds Turn 1 state.
    expect((await executeCheckpointRollback({ client: fakeClient, threadId, turn: 0, restoreFiles: true, completedRunCount: 2 })).ok).toBe(true);
    const afterSecond = useCheckpointRollbackStore.getState().revertedByThread[threadId];
    expect(afterSecond).toMatchObject({ epochs: [{ targetTurn: 0, upToTurn: 2, revertedRunIds: ["r-1", "r-2"] }] });
    expect(isTurnSummaryReverted(turn1, afterSecond)).toBe(true);
    expect(isTurnSummaryReverted(turn2, afterSecond)).toBe(true);

    // 3. Reload hydration from localStorage (drops malformed records, keeps active + undoSlot swap pair).
    const persisted = JSON.parse(
      mustFind(window.localStorage.getItem(REVERTED_STORAGE_KEY), "persisted reverted state"),
    ) as Record<string, unknown>;
    persisted["t-corrupt"] = { targetTurn: -5, upToTurn: "bad", revertedRunIds: [42] };
    window.localStorage.setItem(REVERTED_STORAGE_KEY, JSON.stringify(persisted));

    vi.resetModules();
    const reloaded = await import("../../state/checkpointRollback.ts");
    const hydrated: ThreadRevertedState | undefined = reloaded.useCheckpointRollbackStore.getState().revertedByThread[threadId];
    expect(hydrated).toEqual(afterSecond);
    expect(reloaded.useCheckpointRollbackStore.getState().revertedByThread["t-corrupt"]).toBeUndefined();
    expect(reloaded.isTurnSummaryReverted(forkedTurn1, hydrated)).toBe(true);
    expect(reloaded.isTurnSummaryReverted(forkedTurn2, hydrated)).toBe(true);

    // 4. First Undo on hydrated store restores Turn 1 reverted state (Turn 1 active, Turn 2 still reverted).
    expect((await reloaded.executeCheckpointRollback({ client: fakeClient, threadId, restoreFiles: true, undo: true })).ok).toBe(true);
    const afterUndo = reloaded.useCheckpointRollbackStore.getState().revertedByThread[threadId];
    expect(afterUndo).toEqual(afterFirst);
    expect(reloaded.isTurnSummaryReverted(turn1, afterUndo)).toBe(false);
    expect(reloaded.isTurnSummaryReverted(turn2, afterUndo)).toBe(true);
    expect(reloaded.isTurnSummaryReverted(forkedTurn1, afterUndo)).toBe(false);
    expect(reloaded.isTurnSummaryReverted(forkedTurn2, afterUndo)).toBe(true);

    // 5. Reload between Undo clicks -> second Undo (Undo-of-Undo) swaps back to afterSecond!
    vi.resetModules();
    const reloaded2 = await import("../../state/checkpointRollback.ts");
    expect((await reloaded2.executeCheckpointRollback({ client: fakeClient, threadId, restoreFiles: true, undo: true })).ok).toBe(true);
    const afterUndoOfUndo = reloaded2.useCheckpointRollbackStore.getState().revertedByThread[threadId];
    expect(afterUndoOfUndo).toEqual(afterSecond);
    expect(reloaded2.isTurnSummaryReverted(turn1, afterUndoOfUndo)).toBe(true);
    expect(reloaded2.isTurnSummaryReverted(turn2, afterUndoOfUndo)).toBe(true);
  });
});
