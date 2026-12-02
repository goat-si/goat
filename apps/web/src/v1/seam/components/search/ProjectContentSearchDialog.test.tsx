// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import type { ProjectSearchContentsInput } from "@goat2/contracts-rs";

import type { HostClient } from "../../../../host/client.ts";
import { HostProvider, type HostContextValue } from "../../../../host/HostProvider.tsx";
import { useRightPanelStore } from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment";
import { setGoat2FilesClient } from "../../goat2/files/hostFiles.ts";
import { setGoat2HostProjects } from "../../goat2/newThreadDraft";
import {
  clearPalettePortStateForTests,
  installPalettePort,
  type PaletteHostPort,
} from "../../goat2/palette/palettePort.ts";
import { ProjectContentSearchDialog } from "./ProjectContentSearchDialog.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

interface SearchContentsResponse {
  readonly ok: boolean;
  readonly value?: {
    readonly workspaceSearchContents?: {
      readonly matches: Array<{
        readonly path: string;
        readonly lineNumber: number;
        readonly lineContent: string;
        readonly matchRanges: Array<{ readonly start: number; readonly end: number }>;
      }>;
      readonly truncated: boolean;
      readonly regexFallbackError?: string;
    };
  };
  readonly error?: { readonly message?: string };
}

function makeFakeHostClient(
  workspaceSearchContents: (input: ProjectSearchContentsInput) => Promise<SearchContentsResponse>,
): HostClient {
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

  beforeEach(() => {
    vi.useFakeTimers();
    clearPalettePortStateForTests();
    setGoat2FilesClient(null);
    setGoat2HostProjects([], null);
    useRightPanelStore
      .getState()
      .removeThread(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-search")));
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    clearPalettePortStateForTests();
    setGoat2FilesClient(null);
    setGoat2HostProjects([], null);
    useRightPanelStore
      .getState()
      .removeThread(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-search")));
    vi.useRealTimers();
  });

  function renderDialog(
    client: HostClient | null,
    onOpenChange: (open: boolean) => void = vi.fn(),
  ) {
    const node =
      client === null
        ? createElement(ProjectContentSearchDialog, { onOpenChange })
        : createElement(HostProvider, {
            value: {
              client,
              now: () => new Date(),
              desktop: false,
              build: null,
            } satisfies HostContextValue,
            children: createElement(ProjectContentSearchDialog, { onOpenChange }),
          });
    act(() => root.render(node));
    return { onOpenChange };
  }

  it("does not query on empty input, runs workspace_search_contents with flags, and highlights matchRanges", async () => {
    installPalettePort(makePalettePort());
    const searchMock = vi.fn(
      async (): Promise<SearchContentsResponse> => ({
        ok: true,
        value: {
          workspaceSearchContents: {
            matches: [
              {
                path: "src/App.tsx",
                lineNumber: 42,
                lineContent: "  const searchTarget = findTarget();",
                matchRanges: [
                  { start: 8, end: 20 },
                  { start: 27, end: 33 },
                ],
              },
            ],
            truncated: false,
          },
        },
      }),
    );

    renderDialog(makeFakeHostClient(searchMock));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    expect(searchMock).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Type to search across files in this workspace.");

    const input = container.querySelector<HTMLInputElement>(
      "input[aria-label='Search workspace contents']",
    );
    expect(input).not.toBeNull();
    if (!input) return;

    act(() => setInputValue(input, "Target"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    await flushMicrotasks();

    expect(searchMock).toHaveBeenCalledTimes(1);
    expect(searchMock).toHaveBeenCalledWith({
      cwd: "/repo/goat-app",
      query: "Target",
      limit: 200,
      caseSensitive: false,
      wholeWord: false,
      useRegex: false,
    });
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
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    await flushMicrotasks();

    expect(searchMock).toHaveBeenLastCalledWith({
      cwd: "/repo/goat-app",
      query: "Target",
      limit: 200,
      caseSensitive: true,
      wholeWord: true,
      useRegex: true,
    });
  });

  it("navigates with keyboard and opens the selected match at exact lineNumber on Enter or click", async () => {
    installPalettePort(makePalettePort());
    const searchMock = vi.fn(
      async (): Promise<SearchContentsResponse> => ({
        ok: true,
        value: {
          workspaceSearchContents: {
            matches: [
              {
                path: "src/one.ts",
                lineNumber: 12,
                lineContent: "export const one = 1;",
                matchRanges: [{ start: 13, end: 16 }],
              },
              {
                path: "src/two.ts",
                lineNumber: 77,
                lineContent: "export const two = 2;",
                matchRanges: [{ start: 13, end: 16 }],
              },
            ],
            truncated: false,
          },
        },
      }),
    );

    const onOpenChange = vi.fn();
    renderDialog(makeFakeHostClient(searchMock), onOpenChange);

    const input = container.querySelector<HTMLInputElement>(
      "input[aria-label='Search workspace contents']",
    );
    expect(input).not.toBeNull();
    if (!input) return;

    act(() => setInputValue(input, "const"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    await flushMicrotasks();

    act(() => {
      dispatchKey(input, "ArrowDown");
      dispatchKey(input, "Enter");
    });

    const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-search"));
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
    renderDialog(
      makeFakeHostClient(async () => ({
        ok: true,
        value: {
          workspaceSearchContents: {
            matches: [
              {
                path: "src/regex.ts",
                lineNumber: 5,
                lineContent: "const pattern = '[unclosed';",
                matchRanges: [{ start: 17, end: 26 }],
              },
            ],
            truncated: true,
            regexFallbackError: "unclosed character class",
          },
        },
      })),
    );
    const input = container.querySelector<HTMLInputElement>(
      "input[aria-label='Search workspace contents']",
    );
    expect(input).not.toBeNull();
    if (!input) return;

    act(() => setInputValue(input, "[unclosed"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    await flushMicrotasks();

    expect(container.textContent).toContain("unclosed character class");
    expect(container.textContent).toContain("truncated");

    // 2. Empty results
    renderDialog(
      makeFakeHostClient(async () => ({
        ok: true,
        value: { workspaceSearchContents: { matches: [], truncated: false } },
      })),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    await flushMicrotasks();
    expect(container.textContent).toContain("No matching lines found.");

    // 3. Error state
    renderDialog(
      makeFakeHostClient(async () => ({
        ok: false,
        error: { message: "Search index timed out." },
      })),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    await flushMicrotasks();
    expect(container.textContent).toContain("Search index timed out.");

    // 4. No workspace folder
    act(() => installPalettePort(makePalettePort({ cwd: null, activeThreadId: null })));
    renderDialog(makeFakeHostClient(vi.fn()));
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

    renderDialog(makeFakeHostClient(searchMock));
    const input = container.querySelector<HTMLInputElement>(
      "input[aria-label='Search workspace contents']",
    );
    expect(input).not.toBeNull();
    if (!input) return;

    act(() => setInputValue(input, "old"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });

    act(() => setInputValue(input, "fresh"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });

    expect(resolveFirst).not.toBeNull();
    expect(resolveSecond).not.toBeNull();

    // Newer response arrives first
    await act(async () => {
      resolveSecond?.({
        ok: true,
        value: {
          workspaceSearchContents: {
            matches: [
              {
                path: "src/fresh.ts",
                lineNumber: 9,
                lineContent: "const fresh = true;",
                matchRanges: [{ start: 6, end: 11 }],
              },
            ],
            truncated: false,
          },
        },
      });
      await Promise.resolve();
    });
    expect(container.textContent).toContain("src/fresh.ts:9");

    // Stale response arrives later and must be discarded
    await act(async () => {
      resolveFirst?.({
        ok: true,
        value: {
          workspaceSearchContents: {
            matches: [
              {
                path: "src/old.ts",
                lineNumber: 3,
                lineContent: "const old = true;",
                matchRanges: [{ start: 6, end: 9 }],
              },
            ],
            truncated: false,
          },
        },
      });
      await Promise.resolve();
    });
    expect(container.textContent).toContain("src/fresh.ts:9");
    expect(container.textContent).not.toContain("src/old.ts:3");
  });

  it("gates remote threads before any local workspace_search_contents RPC and renders remote unavailable state", async () => {
    const searchMock = vi.fn(async (): Promise<SearchContentsResponse> => ({
      ok: true,
      value: {
        workspaceSearchContents: {
          matches: [
            {
              path: "src/local.ts",
              lineNumber: 1,
              lineContent: "LOCAL_LEAK",
              matchRanges: [{ start: 0, end: 10 }],
            },
          ],
          truncated: false,
        },
      },
    }));
    installPalettePort(
      makePalettePort({
        cwd: "/remote/workspace",
        activeThreadId: "t-remote",
        cards: () => ({
          "t-remote": {
            id: "t-remote",
            engine: { cwd: "/remote/workspace" },
            machine: { nodeId: "peer-build", name: "Build Server" },
          } as never,
        }),
      }),
    );

    renderDialog(makeFakeHostClient(searchMock));
    const notice = container.querySelector<HTMLElement>("[data-remote-content-search-unavailable]");
    expect(notice).not.toBeNull();
    expect(notice?.textContent).toContain("Build Server");

    const input = container.querySelector<HTMLInputElement>(
      "input[aria-label='Search workspace contents']",
    );
    expect(input?.disabled).toBe(true);
    if (input) {
      act(() => setInputValue(input, "LOCAL_LEAK"));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(250);
      });
      await flushMicrotasks();
    }
    expect(searchMock).not.toHaveBeenCalled();
    expect(container.textContent).not.toContain("LOCAL_LEAK");
  });

  it("reactively switches to remote unavailable state and cancels pending search when remote card arrives in hostClient after mount", async () => {
    const searchMock = vi.fn(async (): Promise<SearchContentsResponse> => ({
      ok: true,
      value: {
        workspaceSearchContents: {
          matches: [
            {
              path: "src/local.ts",
              lineNumber: 1,
              lineContent: "LOCAL_LEAK",
              matchRanges: [{ start: 0, end: 10 }],
            },
          ],
          truncated: false,
        },
      },
    }));
    const listeners = new Set<() => void>();
    let cards: Record<string, unknown> = {};
    const reactiveClient = {
      subscribe: (listener: () => void) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      getSnapshot: () => ({ state: { cards } }),
      workspaceSearchContents: searchMock,
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    installPalettePort(
      makePalettePort({
        cwd: "/remote/workspace",
        activeThreadId: "t-late-remote",
        cards: () => ({}),
      }),
    );

    renderDialog(reactiveClient);
    const input = container.querySelector<HTMLInputElement>(
      "input[aria-label='Search workspace contents']",
    );
    expect(input).not.toBeNull();
    expect(input?.disabled).toBe(false);

    // User types while debounce timer is pending, before remote card arrives.
    if (input) {
      act(() => setInputValue(input, "LOCAL_LEAK"));
    }

    // Remote card arrives before debounce fires -> cancels timer and disables search.
    cards = {
      "t-late-remote": {
        id: "t-late-remote",
        engine: { cwd: "/remote/workspace" },
        machine: { nodeId: "peer-late", name: "Late Build Box" },
      },
    };
    act(() => {
      for (const listener of listeners) listener();
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    await flushMicrotasks();

    expect(searchMock).not.toHaveBeenCalled();
    const notice = container.querySelector<HTMLElement>("[data-remote-content-search-unavailable]");
    expect(notice).not.toBeNull();
    expect(notice?.textContent).toContain("Late Build Box");
    expect(input?.disabled).toBe(true);
    expect(container.textContent).not.toContain("LOCAL_LEAK");
  });
});
