// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import type { ProjectSearchEntriesInput, ProjectSearchEntriesResult } from "@goat2/contracts-rs";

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
import { ProjectFilePicker } from "./ProjectFilePicker.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type SearchEntriesResponse =
  | { ok: true; value: { workspaceSearchEntries: ProjectSearchEntriesResult } }
  | { ok: false; error: { message: string } };
type SearchEntries = (input: ProjectSearchEntriesInput) => Promise<SearchEntriesResponse>;

function fileResults(paths: string[], truncated = false): SearchEntriesResponse {
  const entries = paths.map((path) => ({ path, kind: "file" as const }));
  return { ok: true, value: { workspaceSearchEntries: { entries, truncated } } };
}

function makeFakeHostClient(workspaceSearchEntries: SearchEntries): HostClient {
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

  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-active"));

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

  function renderPicker(search: SearchEntries | null) {
    const setOpen = vi.fn();
    const picker = createElement(ProjectFilePicker, { setOpen });
    if (search === null) {
      act(() => root.render(picker));
      return setOpen;
    }
    const value: HostContextValue = {
      client: makeFakeHostClient(search),
      now: () => new Date(),
      desktop: false,
      build: null,
    };
    act(() => root.render(createElement(HostProvider, { value, children: picker })));
    return setOpen;
  }

  function searchInput() {
    const input = container.querySelector<HTMLInputElement>("input[aria-label='Search files']");
    expect(input).not.toBeNull();
    return input!;
  }

  function advanceDebounce() {
    return act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
  }

  it("routes workspace_search_entries with threadId and machine for a remote thread and surfaces offline errors", async () => {
    const machine = { nodeId: "remote-node", name: "mac-studio" };
    const demo = Object.values(demoWorld().threads)[0]!.card;
    const card = { ...demo, id: "t-active", machine, engine: { ...demo.engine, cwd: "/repo/goat-app" } };
    const remotePort = (overrides: Partial<PaletteHostPort> = {}) =>
      makePalettePort({ cards: () => ({ [threadKey(card.id, machine)]: card }), ...overrides });
    installPalettePort(remotePort());
    const search = vi.fn(async () => fileResults(["remote/file.ts"]));
    renderPicker(search);
    await flushMicrotasks();
    expect(search).toHaveBeenCalledWith(
      { cwd: "/repo/goat-app", query: "", limit: 80, kind: "file" },
      { threadId: "t-active", machine },
    );
    expect(container.textContent).toContain("file.ts");

    const offlineSearch = vi.fn(async (): Promise<SearchEntriesResponse> => ({
      ok: false,
      error: { message: "mac-studio is offline or unreachable" },
    }));
    installPalettePort(remotePort({ cwd: "/repo/other" }));
    renderPicker(offlineSearch);
    await advanceDebounce();
    await flushMicrotasks();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("mac-studio is offline or unreachable");
  });

  it("loads initial files immediately and sends debounced workspace_search_entries on typing", async () => {
    installPalettePort(makePalettePort());
    const searchMock = vi.fn(async (input: ProjectSearchEntriesInput) =>
      input.query === ""
        ? fileResults(["README.md", "src/App.tsx"])
        : fileResults(["src/components/Button.tsx"], true),
    );

    renderPicker(searchMock);
    await flushMicrotasks();

    expect(searchMock).toHaveBeenCalledTimes(1);
    expect(searchMock).toHaveBeenCalledWith({
      cwd: "/repo/goat-app",
      query: "",
      limit: 80,
      kind: "file",
    }, { threadId: "t-active" });
    expect(container.textContent).toContain("README.md");
    expect(container.textContent).toContain("App.tsx");

    const input = searchInput();

    act(() => setInputValue(input, "Button"));
    // Still debouncing before 120ms.
    expect(searchMock).toHaveBeenCalledTimes(1);

    await advanceDebounce();
    await flushMicrotasks();

    expect(searchMock).toHaveBeenCalledTimes(2);
    expect(searchMock).toHaveBeenLastCalledWith({
      cwd: "/repo/goat-app",
      query: "Button",
      limit: 80,
      kind: "file",
    }, { threadId: "t-active" });
    expect(container.textContent).toContain("Button.tsx");
    expect(container.textContent).toContain("src/components");
    expect(container.textContent).toContain("truncated");
  });

  it("navigates with ArrowDown/ArrowUp and opens the selected file on Enter", async () => {
    installPalettePort(makePalettePort());
    const searchMock = vi.fn(async () => fileResults(["src/first.ts", "src/second.ts", "src/third.ts"]));
    const setOpen = renderPicker(searchMock);
    await flushMicrotasks();

    const input = searchInput();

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

    const panelState = useRightPanelStore.getState().byThreadKey[scopedThreadKey(threadRef)];
    expect(panelState?.isOpen).toBe(true);
    expect(panelState?.activeSurfaceId).toBe("file:src/second.ts");
    expect(setOpen).toHaveBeenCalledWith(false);
  });

  it("opens clicked file and closes on Escape", async () => {
    installPalettePort(makePalettePort());
    const searchMock = vi.fn(async () => fileResults(["src/alpha.ts", "src/beta.ts"]));
    const setOpen = renderPicker(searchMock);
    await flushMicrotasks();

    const options = container.querySelectorAll<HTMLButtonElement>("[role='option']");
    act(() => {
      options[1]?.click();
    });

    const panelState = useRightPanelStore.getState().byThreadKey[scopedThreadKey(threadRef)];
    expect(panelState?.activeSurfaceId).toBe("file:src/beta.ts");
    expect(setOpen).toHaveBeenCalledWith(false);

    setOpen.mockClear();
    const input = searchInput();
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

    renderPicker(searchMock);
    await flushMicrotasks();

    const input = searchInput();

    act(() => setInputValue(input, "newer"));
    await advanceDebounce();

    expect(resolveFirst).not.toBeNull();
    expect(resolveSecond).not.toBeNull();

    // Newer response arrives first.
    await act(async () => {
      resolveSecond?.(fileResults(["src/newer.ts"]));
      await Promise.resolve();
    });
    expect(container.textContent).toContain("newer.ts");

    // Stale first response arrives late and must be ignored.
    await act(async () => {
      resolveFirst?.(fileResults(["src/stale.ts"]));
      await Promise.resolve();
    });
    expect(container.textContent).toContain("newer.ts");
    expect(container.textContent).not.toContain("stale.ts");
  });

  it("renders honest empty, error, offline, and no-workspace states", async () => {
    // 1. No workspace folder
    act(() => installPalettePort(makePalettePort({ cwd: null, activeThreadId: null })));
    renderPicker(vi.fn());
    expect(container.textContent).toContain("Open a thread with a workspace folder to search files.");

    // 2. Offline
    act(() => installPalettePort(makePalettePort({ connected: false })));
    renderPicker(null);
    expect(container.textContent).toContain("Not connected to GOAT host.");

    // 3. Empty results
    act(() => installPalettePort(makePalettePort()));
    renderPicker(async () => fileResults([]));
    await flushMicrotasks();
    expect(container.textContent).toContain("No matching files found.");

    // 4. Host error
    act(() => installPalettePort(makePalettePort({ cwd: "/repo/other" })));
    renderPicker(async (): Promise<SearchEntriesResponse> => ({
      ok: false,
      error: { message: "Workspace root not found." },
    }));
    await advanceDebounce();
    await flushMicrotasks();
    expect(container.textContent).toContain("Workspace root not found.");
  });
});
