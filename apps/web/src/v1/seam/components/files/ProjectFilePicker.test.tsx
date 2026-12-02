// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import type { ProjectSearchEntriesInput } from "@goat2/contracts-rs";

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
import { ProjectFilePicker } from "./ProjectFilePicker.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

interface SearchEntriesResponse {
  readonly ok: boolean;
  readonly value?: {
    readonly workspaceSearchEntries?: {
      readonly entries: Array<{ readonly path: string; readonly kind: "file" | "directory" }>;
      readonly truncated: boolean;
    };
  };
  readonly error?: { readonly message?: string };
}

function makeFakeHostClient(
  workspaceSearchEntries: (input: ProjectSearchEntriesInput) => Promise<SearchEntriesResponse>,
): HostClient {
  return {
    workspaceSearchEntries,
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
    activeThreadId: "t-active",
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

describe("ProjectFilePicker", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.useFakeTimers();
    clearPalettePortStateForTests();
    setGoat2FilesClient(null);
    setGoat2HostProjects([], null);
    useRightPanelStore
      .getState()
      .removeThread(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-active")));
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
      .removeThread(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-active")));
    vi.useRealTimers();
  });

  function renderPicker(
    client: HostClient | null,
    setOpen: (open: boolean) => void = vi.fn(),
  ) {
    const node =
      client === null
        ? createElement(ProjectFilePicker, { setOpen })
        : createElement(
            HostProvider,
            {
              value: {
                client,
                now: () => new Date(),
                desktop: false,
                build: null,
              } satisfies HostContextValue,
              children: createElement(ProjectFilePicker, { setOpen }),
            },
          );
    act(() => root.render(node));
    return { setOpen };
  }

  it("loads initial files immediately and sends debounced workspace_search_entries on typing", async () => {
    installPalettePort(makePalettePort());
    const searchMock = vi.fn(async (input: ProjectSearchEntriesInput): Promise<SearchEntriesResponse> => {
      if (input.query === "") {
        return {
          ok: true,
          value: {
            workspaceSearchEntries: {
              entries: [
                { path: "README.md", kind: "file" },
                { path: "src/App.tsx", kind: "file" },
              ],
              truncated: false,
            },
          },
        };
      }
      return {
        ok: true,
        value: {
          workspaceSearchEntries: {
            entries: [{ path: "src/components/Button.tsx", kind: "file" }],
            truncated: true,
          },
        },
      };
    });

    renderPicker(makeFakeHostClient(searchMock));
    await flushMicrotasks();

    expect(searchMock).toHaveBeenCalledTimes(1);
    expect(searchMock).toHaveBeenCalledWith({
      cwd: "/repo/goat-app",
      query: "",
      limit: 80,
      kind: "file",
    });
    expect(container.textContent).toContain("README.md");
    expect(container.textContent).toContain("App.tsx");

    const input = container.querySelector<HTMLInputElement>("input[aria-label='Search files']");
    expect(input).not.toBeNull();
    if (!input) return;

    act(() => setInputValue(input, "Button"));
    // Still debouncing before 120ms.
    expect(searchMock).toHaveBeenCalledTimes(1);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    await flushMicrotasks();

    expect(searchMock).toHaveBeenCalledTimes(2);
    expect(searchMock).toHaveBeenLastCalledWith({
      cwd: "/repo/goat-app",
      query: "Button",
      limit: 80,
      kind: "file",
    });
    expect(container.textContent).toContain("Button.tsx");
    expect(container.textContent).toContain("src/components");
    expect(container.textContent).toContain("truncated");
  });

  it("navigates with ArrowDown/ArrowUp and opens the selected file on Enter", async () => {
    installPalettePort(makePalettePort());
    const searchMock = vi.fn(async (): Promise<SearchEntriesResponse> => ({
      ok: true,
      value: {
        workspaceSearchEntries: {
          entries: [
            { path: "src/first.ts", kind: "file" },
            { path: "src/second.ts", kind: "file" },
            { path: "src/third.ts", kind: "file" },
          ],
          truncated: false,
        },
      },
    }));

    const setOpen = vi.fn();
    renderPicker(makeFakeHostClient(searchMock), setOpen);
    await flushMicrotasks();

    const input = container.querySelector<HTMLInputElement>("input[aria-label='Search files']");
    expect(input).not.toBeNull();
    if (!input) return;

    act(() => {
      dispatchKey(input, "ArrowDown");
      dispatchKey(input, "ArrowDown");
      dispatchKey(input, "ArrowUp");
    });

    const options = container.querySelectorAll<HTMLButtonElement>("[role='option']");
    expect(options[1]?.getAttribute("aria-selected")).toBe("true");

    act(() => {
      dispatchKey(input, "Enter");
    });

    const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-active"));
    const panelState = useRightPanelStore.getState().byThreadKey[scopedThreadKey(threadRef)];
    expect(panelState?.isOpen).toBe(true);
    expect(panelState?.activeSurfaceId).toBe("file:src/second.ts");
    expect(setOpen).toHaveBeenCalledWith(false);
  });

  it("opens clicked file and closes on Escape", async () => {
    installPalettePort(makePalettePort());
    const searchMock = vi.fn(async (): Promise<SearchEntriesResponse> => ({
      ok: true,
      value: {
        workspaceSearchEntries: {
          entries: [
            { path: "src/alpha.ts", kind: "file" },
            { path: "src/beta.ts", kind: "file" },
          ],
          truncated: false,
        },
      },
    }));

    const setOpen = vi.fn();
    renderPicker(makeFakeHostClient(searchMock), setOpen);
    await flushMicrotasks();

    const options = container.querySelectorAll<HTMLButtonElement>("[role='option']");
    act(() => {
      options[1]?.click();
    });

    const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-active"));
    const panelState = useRightPanelStore.getState().byThreadKey[scopedThreadKey(threadRef)];
    expect(panelState?.activeSurfaceId).toBe("file:src/beta.ts");
    expect(setOpen).toHaveBeenCalledWith(false);

    setOpen.mockClear();
    const input = container.querySelector<HTMLInputElement>("input[aria-label='Search files']");
    expect(input).not.toBeNull();
    if (!input) return;
    act(() => {
      dispatchKey(input, "Escape");
    });
    expect(setOpen).toHaveBeenCalledWith(false);
  });

  it("ignores stale out-of-order responses", async () => {
    installPalettePort(makePalettePort());
    let resolveFirst: ((res: SearchEntriesResponse) => void) | null = null;
    let resolveSecond: ((res: SearchEntriesResponse) => void) | null = null;

    const searchMock = vi.fn(
      (input: ProjectSearchEntriesInput) =>
        new Promise<SearchEntriesResponse>((resolve) => {
          if (input.query === "") {
            resolveFirst = resolve;
          } else {
            resolveSecond = resolve;
          }
        }),
    );

    renderPicker(makeFakeHostClient(searchMock));
    await flushMicrotasks();

    const input = container.querySelector<HTMLInputElement>("input[aria-label='Search files']");
    expect(input).not.toBeNull();
    if (!input) return;

    act(() => setInputValue(input, "newer"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });

    expect(resolveFirst).not.toBeNull();
    expect(resolveSecond).not.toBeNull();

    // Newer response arrives first.
    await act(async () => {
      resolveSecond?.({
        ok: true,
        value: {
          workspaceSearchEntries: {
            entries: [{ path: "src/newer.ts", kind: "file" }],
            truncated: false,
          },
        },
      });
      await Promise.resolve();
    });
    expect(container.textContent).toContain("newer.ts");

    // Stale first response arrives late and must be ignored.
    await act(async () => {
      resolveFirst?.({
        ok: true,
        value: {
          workspaceSearchEntries: {
            entries: [{ path: "src/stale.ts", kind: "file" }],
            truncated: false,
          },
        },
      });
      await Promise.resolve();
    });
    expect(container.textContent).toContain("newer.ts");
    expect(container.textContent).not.toContain("stale.ts");
  });

  it("renders honest empty, error, offline, and no-workspace states", async () => {
    // 1. No workspace folder
    act(() => installPalettePort(makePalettePort({ cwd: null, activeThreadId: null })));
    renderPicker(makeFakeHostClient(vi.fn()));
    expect(container.textContent).toContain("Open a thread with a workspace folder to search files.");

    // 2. Offline
    act(() => installPalettePort(makePalettePort({ connected: false })));
    renderPicker(null);
    expect(container.textContent).toContain("Not connected to GOAT host.");

    // 3. Empty results
    act(() => installPalettePort(makePalettePort()));
    renderPicker(
      makeFakeHostClient(async () => ({
        ok: true,
        value: { workspaceSearchEntries: { entries: [], truncated: false } },
      })),
    );
    await flushMicrotasks();
    expect(container.textContent).toContain("No matching files found.");

    // 4. Host error
    act(() => installPalettePort(makePalettePort({ cwd: "/repo/other" })));
    renderPicker(
      makeFakeHostClient(async () => ({
        ok: false,
        error: { message: "Workspace root not found." },
      })),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    await flushMicrotasks();
    expect(container.textContent).toContain("Workspace root not found.");
  });

  it("gates remote threads before any local workspace_search_entries RPC and renders remote unavailable state", async () => {
    const searchMock = vi.fn(async (): Promise<SearchEntriesResponse> => ({
      ok: true,
      value: {
        workspaceSearchEntries: {
          entries: [{ path: "LOCAL_SECRET.txt", kind: "file" }],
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

    renderPicker(makeFakeHostClient(searchMock));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    await flushMicrotasks();

    expect(searchMock).not.toHaveBeenCalled();
    const notice = container.querySelector<HTMLElement>("[data-remote-file-picker-unavailable]");
    expect(notice).not.toBeNull();
    expect(notice?.textContent).toContain("Build Server");
    expect(container.textContent).not.toContain("LOCAL_SECRET.txt");

    const input = container.querySelector<HTMLInputElement>("input[aria-label='Search files']");
    expect(input?.disabled).toBe(true);
    if (input) {
      act(() => setInputValue(input, "secret"));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(200);
      });
      await flushMicrotasks();
    }
    expect(searchMock).not.toHaveBeenCalled();
  });

  it("reactively switches to remote unavailable state and discards in-flight search when remote card arrives in hostClient after mount", async () => {
    let resolveInFlight: ((res: SearchEntriesResponse) => void) | null = null;
    const searchMock = vi.fn(
      () =>
        new Promise<SearchEntriesResponse>((resolve) => {
          resolveInFlight = resolve;
        }),
    );
    const listeners = new Set<() => void>();
    let cards: Record<string, unknown> = {};
    const reactiveClient = {
      subscribe: (listener: () => void) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      getSnapshot: () => ({ state: { cards } }),
      workspaceSearchEntries: searchMock,
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    installPalettePort(
      makePalettePort({
        cwd: "/remote/workspace",
        activeThreadId: "t-late-remote",
        cards: () => ({}),
      }),
    );

    renderPicker(reactiveClient);
    await flushMicrotasks();
    expect(container.querySelector("[data-remote-file-picker-unavailable]")).toBeNull();

    // Remote card arrives in hostClient after mount and notifies subscribers.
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

    const notice = container.querySelector<HTMLElement>("[data-remote-file-picker-unavailable]");
    expect(notice).not.toBeNull();
    expect(notice?.textContent).toContain("Late Build Box");
    const input = container.querySelector<HTMLInputElement>("input[aria-label='Search files']");
    expect(input?.disabled).toBe(true);

    // Late resolution from the pre-arrival in-flight search must be discarded.
    await act(async () => {
      resolveInFlight?.({
        ok: true,
        value: {
          workspaceSearchEntries: {
            entries: [{ path: "LOCAL_LEAK.txt", kind: "file" }],
            truncated: false,
          },
        },
      });
      await Promise.resolve();
    });
    expect(container.textContent).not.toContain("LOCAL_LEAK.txt");
  });
});
