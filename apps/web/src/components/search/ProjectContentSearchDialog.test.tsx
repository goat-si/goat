// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import type { ProjectContentMatch, ProjectSearchContentsInput, ProjectSearchContentsResult } from "@goat2/contracts-rs";

import { demoWorld } from "../../host/demoWorld.ts";
import { threadKey } from "../../host/threadIdentity.ts";
import type { HostClient } from "../../host/client.ts";
import { HostProvider, type HostContextValue } from "../../host/HostProvider.tsx";
import { useRightPanelStore } from "../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../../environment";
import { setGoat2FilesClient } from "../../files/hostFiles.ts";
import { setGoat2HostProjects } from "../../newThreadDraft";
import {
  clearPalettePortStateForTests,
  installPalettePort,
  type PaletteHostPort,
} from "../../palette/palettePort.ts";
import { ProjectContentSearchDialog } from "./ProjectContentSearchDialog.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type SearchContentsResponse =
  | { ok: true; value: { workspaceSearchContents: ProjectSearchContentsResult } }
  | { ok: false; error: { message: string } };
type SearchContents = (input: ProjectSearchContentsInput) => Promise<SearchContentsResponse>;

function match(
  path: string,
  lineNumber: number,
  lineContent: string,
  ...ranges: [number, number][]
): ProjectContentMatch {
  return { path, lineNumber, lineContent, matchRanges: ranges.map(([start, end]) => ({ start, end })) };
}

function contentResults(
  matches: ProjectContentMatch[],
  options: Partial<Pick<ProjectSearchContentsResult, "truncated" | "regexFallbackError">> = {},
): SearchContentsResponse {
  return { ok: true, value: { workspaceSearchContents: { matches, truncated: false, ...options } } };
}

function makeFakeHostClient(workspaceSearchContents: SearchContents): HostClient {
  return {
    workspaceSearchContents,
    setDocumentHidden: () => {},
  } as unknown as HostClient;
}

function makePalettePort(overrides: Partial<PaletteHostPort> = {}): PaletteHostPort {
  return {
    browse: async () => ({ error: { message: "unused" } }),
    openProjectFolder: async () => ({ error: "unused" }),
    cards: () => ({}),
    openThread: () => {},
    openNewThread: () => {},
    openBot: () => {},
    projectsUnavailable: () => null,
    searcher: null,
    connected: true,
    bots: [],
    cwd: "/repo/goat-app",
    activeThreadId: "t-search",
    ...overrides,
  };
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function dispatchKey(target: EventTarget, key: string): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  target.dispatchEvent(event);
  return event;
}

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("ProjectContentSearchDialog", () => {
  let container: HTMLDivElement;
  let root: Root;

  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-search"));

  function resetWorkspace() {
    clearPalettePortStateForTests();
    setGoat2FilesClient(null);
    setGoat2HostProjects([], null);
    useRightPanelStore.getState().removeThread(threadRef);
  }

  beforeEach(() => {
    vi.useFakeTimers();
    resetWorkspace();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    resetWorkspace();
    vi.useRealTimers();
  });

  function renderDialog(search: SearchContents) {
    const onOpenChange = vi.fn();
    const dialog = createElement(ProjectContentSearchDialog, { onOpenChange });
    const value: HostContextValue = {
      client: makeFakeHostClient(search),
      now: () => new Date(),
      desktop: false,
      build: null,
    };
    act(() => root.render(createElement(HostProvider, { value, children: dialog })));
    return onOpenChange;
  }

  function searchInput() {
    const input = container.querySelector<HTMLInputElement>("input[aria-label='Search workspace contents']");
    expect(input).not.toBeNull();
    return input!;
  }

  function advanceDebounce() {
    return act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
  }

  async function runSearch(input: HTMLInputElement, query: string) {
    act(() => setInputValue(input, query));
    await advanceDebounce();
    await flushMicrotasks();
  }

  it("routes workspace_search_contents with threadId and machine for a remote thread and surfaces offline errors", async () => {
    const machine = { nodeId: "remote-node", name: "mac-studio" };
    const demo = Object.values(demoWorld().threads)[0]!.card;
    const card = { ...demo, id: "t-search", machine, engine: { ...demo.engine, cwd: "/repo/goat-app" } };
    installPalettePort(makePalettePort({ cards: () => ({ [threadKey(card.id, machine)]: card }) }));
    const search = vi.fn(async () =>
      contentResults([match("remote/app.ts", 7, "const remoteHit = 1;", [6, 15])]),
    );
    renderDialog(search);
    const input = searchInput();
    await runSearch(input, "remoteHit");
    expect(search).toHaveBeenCalledWith(
      { cwd: "/repo/goat-app", query: "remoteHit", limit: 200, caseSensitive: false, wholeWord: false, useRegex: false },
      { threadId: "t-search", machine },
    );
    expect(container.textContent).toContain("remote/app.ts:7");

    const offlineSearch = vi.fn(async (): Promise<SearchContentsResponse> => ({
      ok: false,
      error: { message: "mac-studio is offline or unreachable" },
    }));
    renderDialog(offlineSearch);
    await runSearch(input, "remoteOffline");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("mac-studio is offline or unreachable");
  });

  it("does not query on empty input, runs workspace_search_contents with flags, and highlights matchRanges", async () => {
    installPalettePort(makePalettePort());
    const searchMock = vi.fn(async () =>
      contentResults([match("src/App.tsx", 42, "  const searchTarget = findTarget();", [8, 20], [27, 33])]),
    );

    renderDialog(searchMock);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    expect(searchMock).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Type to search across files in this workspace.");

    const input = searchInput();

    await runSearch(input, "Target");

    expect(searchMock).toHaveBeenCalledTimes(1);
    expect(searchMock).toHaveBeenCalledWith({
      cwd: "/repo/goat-app",
      query: "Target",
      limit: 200,
      caseSensitive: false,
      wholeWord: false,
      useRegex: false,
    }, { threadId: "t-search" });
    expect(container.textContent).toContain("src/App.tsx:42");

    const marks = Array.from(container.querySelectorAll("mark")).map((node) => node.textContent);
    expect(marks).toEqual(["searchTarget", "Target"]);

    // Toggle Match case, Whole word, and Regex and verify updated flags.
    const caseBtn = container.querySelector<HTMLButtonElement>("button[aria-label='Match case']");
    const wordBtn = container.querySelector<HTMLButtonElement>(
      "button[aria-label='Match whole word']",
    );
    const regexBtn = container.querySelector<HTMLButtonElement>(
      "button[aria-label='Use regular expression']",
    );
    expect(caseBtn?.getAttribute("aria-pressed")).toBe("false");
    expect(wordBtn?.getAttribute("aria-pressed")).toBe("false");
    expect(regexBtn?.getAttribute("aria-pressed")).toBe("false");

    act(() => {
      caseBtn?.click();
      wordBtn?.click();
      regexBtn?.click();
    });
    await advanceDebounce();
    await flushMicrotasks();

    expect(searchMock).toHaveBeenLastCalledWith({
      cwd: "/repo/goat-app",
      query: "Target",
      limit: 200,
      caseSensitive: true,
      wholeWord: true,
      useRegex: true,
    }, { threadId: "t-search" });
  });

  it("navigates with keyboard and opens the selected match at exact lineNumber on Enter or click", async () => {
    installPalettePort(makePalettePort());
    const searchMock = vi.fn(async () =>
      contentResults([
        match("src/one.ts", 12, "export const one = 1;", [13, 16]),
        match("src/two.ts", 77, "export const two = 2;", [13, 16]),
      ]),
    );
    const onOpenChange = renderDialog(searchMock);

    const input = searchInput();

    await runSearch(input, "const");

    act(() => {
      dispatchKey(input, "ArrowDown");
      dispatchKey(input, "Enter");
    });

    const panelAfterEnter = useRightPanelStore.getState().byThreadKey[scopedThreadKey(threadRef)];
    expect(panelAfterEnter?.isOpen).toBe(true);
    expect(panelAfterEnter?.activeSurfaceId).toBe("file:src/two.ts");
    const activeSurface = panelAfterEnter?.surfaces.find(
      (surface) => surface.id === "file:src/two.ts",
    );
    expect(activeSurface?.kind === "file" ? activeSurface.revealLine : null).toBe(77);
    expect(onOpenChange).toHaveBeenCalledWith(false);

    // Click first item
    onOpenChange.mockClear();
    const options = container.querySelectorAll<HTMLButtonElement>("[role='option']");
    act(() => {
      options[0]?.click();
    });
    const panelAfterClick = useRightPanelStore.getState().byThreadKey[scopedThreadKey(threadRef)];
    expect(panelAfterClick?.activeSurfaceId).toBe("file:src/one.ts");
    const clickedSurface = panelAfterClick?.surfaces.find(
      (surface) => surface.id === "file:src/one.ts",
    );
    expect(clickedSurface?.kind === "file" ? clickedSurface.revealLine : null).toBe(12);
    expect(onOpenChange).toHaveBeenCalledWith(false);

    // Escape closes
    onOpenChange.mockClear();
    act(() => {
      dispatchKey(input, "Escape");
    });
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("renders regexFallbackError, truncation notice, empty, error, and no-workspace states", async () => {
    // 1. regexFallbackError + truncated
    installPalettePort(makePalettePort());
    renderDialog(async () =>
      contentResults(
        [match("src/regex.ts", 5, "const pattern = '[unclosed';", [17, 26])],
        { truncated: true, regexFallbackError: "unclosed character class" },
      ),
    );
    const input = searchInput();

    await runSearch(input, "[unclosed");

    expect(container.textContent).toContain("unclosed character class");
    expect(container.textContent).toContain("truncated");

    // 2. Empty results
    renderDialog(async () => contentResults([]));
    await advanceDebounce();
    await flushMicrotasks();
    expect(container.textContent).toContain("No matching lines found.");

    // 3. Error state
    renderDialog(async (): Promise<SearchContentsResponse> => ({
      ok: false,
      error: { message: "Search index timed out." },
    }));
    await advanceDebounce();
    await flushMicrotasks();
    expect(container.textContent).toContain("Search index timed out.");

    // 4. No workspace folder
    act(() => installPalettePort(makePalettePort({ cwd: null, activeThreadId: null })));
    renderDialog(vi.fn());
    expect(container.textContent).toContain(
      "Open a thread with a workspace folder to search contents.",
    );
  });

  it("ignores stale out-of-order content search responses", async () => {
    installPalettePort(makePalettePort());
    let resolveFirst: ((res: SearchContentsResponse) => void) | null = null;
    let resolveSecond: ((res: SearchContentsResponse) => void) | null = null;

    const searchMock = vi.fn(
      (input: ProjectSearchContentsInput) =>
        new Promise<SearchContentsResponse>((resolve) => {
          if (input.query === "old") {
            resolveFirst = resolve;
          } else {
            resolveSecond = resolve;
          }
        }),
    );

    renderDialog(searchMock);
    const input = searchInput();

    act(() => setInputValue(input, "old"));
    await advanceDebounce();

    act(() => setInputValue(input, "fresh"));
    await advanceDebounce();

    expect(resolveFirst).not.toBeNull();
    expect(resolveSecond).not.toBeNull();

    // Newer response arrives first
    await act(async () => {
      resolveSecond?.(contentResults([match("src/fresh.ts", 9, "const fresh = true;", [6, 11])]));
      await Promise.resolve();
    });
    expect(container.textContent).toContain("src/fresh.ts:9");

    // Stale response arrives later and must be discarded
    await act(async () => {
      resolveFirst?.(contentResults([match("src/old.ts", 3, "const old = true;", [6, 9])]));
      await Promise.resolve();
    });
    expect(container.textContent).toContain("src/fresh.ts:9");
    expect(container.textContent).not.toContain("src/old.ts:3");
  });
});
