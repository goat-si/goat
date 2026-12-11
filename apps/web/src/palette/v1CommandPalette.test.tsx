// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from "vitest";
import type { DirectoryBrowse, Project, ThreadCard } from "@goat2/contracts-rs";
import { openCommandPalette } from "../commandPaletteBus";
import { toastManager } from "../components/ui/toast";
import { __resetThemeStoreForTests, getThemeMode } from "../hooks/useTheme";
import { __resetAppearancePrefsForTests } from "../hooks/useAppearancePrefs";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router";
import { threadEnvironment } from "../state/threads";
import {
  requestConfirmDialog,
  resetConfirmDialogForTests,
  subscribeConfirmDialogHost,
} from "../confirmDialog";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { GOAT2_SCRATCH_PROJECT_ID, readNewThreadDraft, setGoat2HostProjects } from "../newThreadDraft";
import { clearPalettePortStateForTests } from "./palettePort";
import type { HostThreadSearcher } from "./search";
import { V1CommandPalette, type V1CommandPaletteProps } from "./V1CommandPalette";
import { OpenCommandPaletteDialog } from "../components/CommandPalette";
// The surface is a deferred chunk (Perf-R6): load it once so the test renders it synchronously.
beforeAll(() => OpenCommandPaletteDialog.preload(), 30_000);

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(id: string, title: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    botId: null,
    title,
    projectId: "proj-1",
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full-access",
      cwd: "/Users/dev/goat-app",
    },
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    archivedAt: null,
    updatedAt: "2026-11-30T12:00:00.000Z",
    appliedSeq: 1,
    ...overrides,
  } as unknown as ThreadCard;
}

const SAMPLE_PROJECT: Project = {
  id: "proj-1",
  title: "goat-app",
  workspaceRoot: "/Users/dev/goat-app",
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-11-28T00:00:00.000Z",
  updatedAt: "2026-11-28T00:00:00.000Z",
  deletedAt: null,
};

function dispatchKey(
  target: EventTarget,
  key: string,
  init: KeyboardEventInit = {},
): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    key,
    bubbles: true,
    cancelable: true,
    ...init,
  });
  target.dispatchEvent(event);
  return event;
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function mockMatchMedia(dark = false): void {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn((query: string) => ({
      matches: dark && query === "(prefers-color-scheme: dark)",
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
}

describe("V1CommandPalette (G20 verbatim GOAT 1 CommandPalette)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let navigated: Array<{ pathname: string; search?: Record<string, unknown> }>;

  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.clear();
    __resetThemeStoreForTests();
    __resetAppearancePrefsForTests();
    clearPalettePortStateForTests();
    setGoat2HostProjects([SAMPLE_PROJECT], null);
    mockMatchMedia(false);
    Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
    // LegendList measures its scroll container (overflow-x-hidden) and each item wrapper div via ResizeObserver/getBoundingClientRect.
    // Give the scroll container an 800px viewport and rows a 36px height so all submenu rows render in jsdom.
    const measureHeight = (el: Element) =>
      typeof el.className === "string" && el.className.includes("overflow-x-hidden") ? 800 : 36;
    Object.defineProperty(HTMLElement.prototype, "clientHeight", {
      configurable: true,
      get() {
        return measureHeight(this);
      },
    });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: 520 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
      configurable: true,
      get() {
        return measureHeight(this);
      },
    });
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 520 });
    HTMLElement.prototype.getBoundingClientRect = function () {
      const h = measureHeight(this);
      return {
        width: 520,
        height: h,
        top: 0,
        left: 0,
        right: 520,
        bottom: h,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      } as DOMRect;
    };
    (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
      private cb: ResizeObserverCallback;
      constructor(cb: ResizeObserverCallback) {
        this.cb = cb;
      }
      observe(target: Element) {
        const h = measureHeight(target);
        this.cb(
          [
            {
              target,
              contentRect: { width: 520, height: h, top: 0, left: 0, right: 520, bottom: h, x: 0, y: 0, toJSON: () => ({}) },
              borderBoxSize: [{ blockSize: h, inlineSize: 520 }],
              contentBoxSize: [{ blockSize: h, inlineSize: 520 }],
              devicePixelContentBoxSize: [{ blockSize: h, inlineSize: 520 }],
            } as unknown as ResizeObserverEntry,
          ],
          this as unknown as ResizeObserver,
        );
      }
      unobserve() {}
      disconnect() {}
    };
    if (!Element.prototype.scrollIntoView) {
      Element.prototype.scrollIntoView = vi.fn();
    }
    navigated = [];
    setGoat2Navigator((options) => {
      navigated.push({
        pathname: options.to ?? "",
        ...(typeof options.search === "object" && options.search !== null
          ? { search: options.search as Record<string, unknown> }
          : {}),
      });
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    clearPalettePortStateForTests();
    resetConfirmDialogForTests();
    setGoat2HostProjects([], null);
    __resetThemeStoreForTests();
    __resetAppearancePrefsForTests();
    localStorage.clear();
    vi.useRealTimers();
  });

  function renderPalette(overrides: Partial<V1CommandPaletteProps> = {}) {
    const cards: Record<string, ThreadCard> = {
      "thread-auth": makeCard("thread-auth", "Refactor OAuth handshake", {
        updatedAt: "2026-11-30T12:05:00.000Z",
      }),
      "thread-billing": makeCard("thread-billing", "Fix billing webhook retries", {
        updatedAt: "2026-11-30T11:55:00.000Z",
      }),
    };
    const props: V1CommandPaletteProps = {
      browse: vi.fn(async (): Promise<DirectoryBrowse> => ({
        parentPath: "/Users/dev",
        entries: [{ name: "Developer", fullPath: "/Users/dev/Developer" }],
      })),
      openProjectFolder: vi.fn(async (workspaceRoot: string) => ({
        project: {
          id: "proj-new",
          title: workspaceRoot.split("/").at(-1) ?? "project",
          workspaceRoot,
          defaultModelSelection: null,
          scripts: [],
          createdAt: "2026-11-30T12:00:00.000Z",
          updatedAt: "2026-11-30T12:00:00.000Z",
          deletedAt: null,
        },
        created: true,
      })),
      cards: () => cards,
      openThread: vi.fn(),
      openNewThread: vi.fn(),
      openBot: vi.fn(),
      projectsUnavailable: () => null,
      searcher: null,
      connected: true,
      bots: [
        { botId: "main", name: "GOAT", purpose: "Main assistant", role: "main", threadId: "t-main" },
        { botId: "reviewer", name: "Reviewer", purpose: "Reviews pull requests", role: "member", threadId: "t-rev" },
      ],
      cwd: "/Users/dev/goat-app",
      activeThreadId: null,
      ...overrides,
    };

    act(() => {
      root.render(createElement(V1CommandPalette, props));
    });
    return props;
  }

  async function submitGitUrlClone(beforeSubmit?: () => void) {
    await act(async () => { openCommandPalette({ open: "add-project" }); });
    let palette = document.querySelector('[data-testid="command-palette"]')!;
    const urlOption = Array.from(palette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("Git URL"),
    ) as HTMLElement;
    expect(urlOption).toBeDefined();
    await act(async () => { urlOption.click(); });
    palette = document.querySelector('[data-testid="command-palette"]')!;
    await act(async () => {
      const input = palette.querySelector("input")!;
      setInputValue(input, "https://github.com/owner/repo.git");
    });
    const continueButton = Array.from(palette.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Continue"),
    );
    expect(continueButton).toBeDefined();
    await act(async () => { continueButton!.click(); });
    palette = document.querySelector('[data-testid="command-palette"]')!;
    await act(async () => {
      const input = palette.querySelector("input")!;
      setInputValue(input, "/Users/dev/repo");
    });
    const button = Array.from(palette.querySelectorAll("button")).find((el) =>
      /^(Create & )?Clone/.test(el.textContent?.trim() ?? ""),
    );
    expect(button).toBeDefined();
    beforeSubmit?.();
    await act(async () => { button!.click(); await Promise.resolve(); });
  }

  it("starts a Git URL clone and closes without opening a thread", async () => {
    const cloneProject = vi.fn(async () => ({
      ok: true as const,
      cloneId: "clone-1",
      snapshot: {
        cloneId: "clone-1", projectId: null, remoteUrl: "https://github.com/owner/repo.git",
        destinationPath: "/Users/dev/repo", phase: "running" as const, stage: "connecting" as const,
        percent: null, detail: null, stalled: false, error: null, errorReason: null,
        startedAt: "2026-11-30T12:00:00.000Z", endedAt: null, sequence: 1,
      },
    }));
    const openNewThread = vi.fn();
    renderPalette({ cloneProject, openNewThread });
    await submitGitUrlClone(() => expect(openNewThread).not.toHaveBeenCalled());
    expect(cloneProject).toHaveBeenCalledWith(expect.objectContaining({
      remoteUrl: "https://github.com/owner/repo.git", destinationPath: "/Users/dev/repo",
    }));
    expect(document.querySelector('[data-testid="command-palette"]')).toBeNull();
    expect(openNewThread).not.toHaveBeenCalled();
  });

  it("keeps the palette open and reports clone admission failures", async () => {
    const cloneProject = vi.fn(async () => ({
      ok: false as const, reason: "invalid_url", error: "Remote URL rejected",
    }));
    const toastSpy = vi.spyOn(toastManager, "add");
    renderPalette({ cloneProject });
    await submitGitUrlClone();
    expect(cloneProject).toHaveBeenCalledTimes(1);
    expect(document.querySelector('[data-testid="command-palette"]')).not.toBeNull();
    expect(toastSpy).toHaveBeenCalledWith(expect.objectContaining({
      title: "Clone failed", description: expect.stringContaining("Invalid repository URL"),
    }));
    toastSpy.mockRestore();
  });

  it("opens on Cmd+K, renders exactly one lifted CommandPalette dialog, and closes on Escape", async () => {
    renderPalette();
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(0);

    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });

    const dialogs = document.querySelectorAll('[data-testid="command-palette"]');
    expect(dialogs).toHaveLength(1);
    const input = dialogs[0]!.querySelector("input");
    expect(input).not.toBeNull();

    // Pressing Escape closes cleanly.
    await act(async () => {
      dispatchKey(input ?? document, "Escape");
    });
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(0);

    // Pressing Cmd+K toggles open, pressing Cmd+K again toggles closed (no double-toggle).
    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(1);
    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(0);
  });

  it("searches local threads via useThreadShells and debounced host messages via useThreadSearch", async () => {
    const searcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [
        {
          threadId: "thread-billing",
          projectId: "proj-1",
          title: "Fix billing webhook retries",
          updatedAt: "2026-11-30T11:55:00.000Z",
          source: "assistant_message",
          snippet: "Idempotency key verified for Stripe webhook payload.",
          messageId: "msg-42",
          messageCreatedAt: "2026-11-30T11:50:00.000Z",
        },
      ],
    }));

    renderPalette({ searcher });

    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    const palette = document.querySelector('[data-testid="command-palette"]')!;
    const input = palette.querySelector("input")!;

    // Type query matching local thread title
    await act(async () => {
      setInputValue(input, "OAuth");
    });
    expect(palette.textContent).toContain("Refactor OAuth handshake");

    // Type query matching remote message snippet
    await act(async () => {
      setInputValue(input, "Idempotency");
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(searcher).toHaveBeenCalledWith(
      expect.objectContaining({ query: "Idempotency", kinds: ["user"], excludeSideChats: true }),
      expect.any(AbortSignal),
    );
    expect(palette.textContent).toContain("Idempotency key verified");
  });

  it("labels peer threads with their machine name, excludes workers/bots/side-chats, matches peer messages, and routes to the peer environment", async () => {
    const navigated: Array<{ to?: string }> = [];
    setGoat2Navigator((options) => {
      navigated.push({ ...(options.to ? { to: options.to } : {}) });
    });
    const remoteCard: ThreadCard = makeCard("t-peer-1", "Deploy checklist on Studio", {
      updatedAt: "2026-11-30T12:05:00.000Z",
      projectId: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-6" },
        runtimeMode: "full-access",
        cwd: "/Users/jun/Developer/goat",
      },
      machine: { nodeId: "m2", name: "Mac Studio" },
    });
    const workerCard: ThreadCard = makeCard("t-worker-1", "Deploy worker hidden", {
      updatedAt: "2026-11-30T12:06:00.000Z",
      kind: "worker",
    });
    const sideCard: ThreadCard = makeCard("t-side-1", "Deploy side hidden", {
      updatedAt: "2026-11-30T12:06:00.000Z",
      sideChatOf: "thread-oauth",
    });
    const searcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [
        {
          threadId: "t-peer-1",
          host: "m2",
          hostName: "Mac Studio",
          kind: "user",
          title: "Deploy checklist on Studio",
          updatedAt: "2026-11-30T12:05:00.000Z",
          source: "assistant_message",
          snippet: "Verified notarized build on Mac Studio",
          messageId: "msg-peer-1",
          messageCreatedAt: "2026-11-30T12:04:00.000Z",
        },
      ],
    }));

    renderPalette({
      cards: () => ({
        ":remote:[\"m2\",\"t-peer-1\"]": remoteCard,
        "t-worker-1": workerCard,
        "t-side-1": sideCard,
      }),
      searcher,
    });

    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    const palette = document.querySelector('[data-testid="command-palette"]')!;
    const input = palette.querySelector("input")!;

    await act(async () => {
      setInputValue(input, "Deploy");
    });
    expect(palette.textContent).toContain("Deploy checklist on Studio");
    expect(palette.textContent).toContain("Mac Studio");
    expect(palette.textContent).not.toContain("Deploy worker hidden");
    expect(palette.textContent).not.toContain("Deploy side hidden");

    // Remote message search hit joins by peer environmentId ("m2")
    await act(async () => {
      setInputValue(input, "notarized");
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(palette.textContent).toContain("Verified notarized build on Mac Studio");

    const peerRow = [...palette.querySelectorAll<HTMLElement>('[role="option"]')].find((el) =>
      el.textContent?.includes("Deploy checklist on Studio"),
    );
    expect(peerRow).toBeDefined();
    await act(async () => {
      peerRow!.click();
    });
    expect(navigated.at(-1)?.to).toContain("/m2/t-peer-1");
  });

  it("opens the Add Project flow inside the SAME single CommandPalette, browses folders, and submits open_project_folder", async () => {
    const browse = vi.fn(async (partialPath: string): Promise<DirectoryBrowse> => {
      if (partialPath === "~/") {
        return {
          parentPath: "/Users/dev",
          entries: [{ name: "Developer", fullPath: "/Users/dev/Developer" }],
        };
      }
      return {
        parentPath: "/Users/dev/Developer",
        entries: [{ name: "new-app", fullPath: "/Users/dev/Developer/new-app" }],
      };
    });
    const openProjectFolder = vi.fn(async (workspaceRoot: string) => ({
      project: {
        id: "proj-new-app",
        title: "new-app",
        workspaceRoot,
        defaultModelSelection: null,
        scripts: [],
        createdAt: "2026-11-30T12:00:00.000Z",
        updatedAt: "2026-11-30T12:00:00.000Z",
        deletedAt: null,
      },
      created: true,
    }));
    const openNewThread = vi.fn();

    renderPalette({ browse, openProjectFolder, openNewThread });

    await act(async () => {
      openCommandPalette({ open: "add-project" });
    });

    const palettes = document.querySelectorAll('[data-testid="command-palette"]');
    expect(palettes).toHaveLength(1);
    const palette = palettes[0]!;
    expect(palette.textContent).toContain("Local folder");

    // Click "Local folder" option to enter filesystem browse view
    const localFolderOption = Array.from(palette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("Local folder"),
    ) as HTMLElement | undefined;
    expect(localFolderOption).toBeDefined();

    await act(async () => {
      localFolderOption!.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(browse).toHaveBeenCalledWith("~/", "/Users/dev/goat-app");
    const browseInput = palette.querySelector("input")!;
    expect(browseInput.value).toBe("~/");
    expect(palette.textContent).toContain("Developer");

    // Type path to add and click the Add submit button
    await act(async () => {
      setInputValue(browseInput, "/Users/dev/Developer/new-app");
    });

    const submitBtn = Array.from(palette.querySelectorAll("button")).find((btn) =>
      /^(Create & )?Add/.test(btn.textContent?.trim() ?? ""),
    );
    expect(submitBtn).toBeDefined();

    await act(async () => {
      submitBtn!.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(openProjectFolder).toHaveBeenCalledWith("/Users/dev/Developer/new-app", { createIfMissing: true, title: "new-app" });
    expect(openNewThread).toHaveBeenCalledTimes(1);
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(0);
  });

  it("offers New folder for a typed name no folder has, makes it in the browsed folder and browses into it", async () => {
    const browse = vi.fn(async (partialPath: string): Promise<DirectoryBrowse> =>
      partialPath === "~/new-app/"
        ? { parentPath: "/Users/dev/new-app", entries: [] }
        : { parentPath: "/Users/dev", entries: [{ name: "Developer", fullPath: "/Users/dev/Developer" }] },
    );
    const createDirectory = vi.fn(async (parentPath: string, name: string) => ({ name, fullPath: parentPath + "/" + name }));
    renderPalette({ browse, createDirectory });
    await act(async () => {
      openCommandPalette({ open: "add-project" });
    });
    const palette = document.querySelector('[data-testid="command-palette"]')!;
    const localFolderOption = Array.from(palette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("Local folder"),
    ) as HTMLElement;
    await act(async () => {
      localFolderOption.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    const input = palette.querySelector("input")!;
    await act(async () => {
      setInputValue(input, "~/Developer");
    });
    const options = () => Array.from(palette.querySelectorAll('[role="option"]')).map((el) => el.textContent ?? "");
    expect(options().some((text) => text.includes("New folder"))).toBe(false);
    await act(async () => {
      setInputValue(input, "~/new-app");
    });
    const newFolder = Array.from(palette.querySelectorAll<HTMLElement>('[role="option"]')).find((el) =>
      el.textContent?.includes("New folder “new-app”"),
    );
    expect(newFolder).toBeDefined();
    expect(newFolder!.textContent).toContain("/Users/dev");
    // The made folder is browsed into once its listing is in.
    await act(async () => {
      newFolder!.click();
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(createDirectory).toHaveBeenCalledWith("/Users/dev", "new-app");
    // A browse navigation remounts the input.
    expect(palette.querySelector("input")!.value).toBe("~/new-app/");
    expect(browse).toHaveBeenCalledWith("~/new-app/", "/Users/dev/goat-app");
  });

  it("switches live appearance mode (System / Light / Dark) through lifted CommandPaletteThemeItems", async () => {
    renderPalette();
    expect(getThemeMode()).toBe("system");

    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    const palette = document.querySelector('[data-testid="command-palette"]')!;
    const input = palette.querySelector("input")!;

    await act(async () => {
      setInputValue(input, ">Change appearance");
    });
    const appearanceOption = Array.from(palette.querySelectorAll('[role="option"]')).find(
      (el) =>
        el.textContent?.includes("Change appearance") &&
        !el.textContent?.includes("System") &&
        !el.textContent?.includes("Light") &&
        !el.textContent?.includes("Dark"),
    ) as HTMLElement | undefined;
    expect(appearanceOption).toBeDefined();

    await act(async () => {
      appearanceOption!.click();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });

    const refreshedPalette = document.querySelector('[data-testid="command-palette"]')!;
    expect(refreshedPalette.textContent).toContain("Dark");
    const darkOption = Array.from(refreshedPalette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("Dark"),
    ) as HTMLElement | undefined;
    expect(darkOption).toBeDefined();

    await act(async () => {
      darkOption!.click();
    });

    expect(getThemeMode()).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
  });

  it("switches live color theme palettes through Cmd+K Change theme (COLOR_PALETTES_SUPPORTED = true)", async () => {
    renderPalette();

    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    const palette = document.querySelector('[data-testid="command-palette"]')!;
    const input = palette.querySelector("input")!;

    await act(async () => {
      setInputValue(input, ">Change theme");
    });
    const changeThemeOption = Array.from(palette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("Change theme"),
    ) as HTMLElement | undefined;
    expect(changeThemeOption).toBeDefined();

    await act(async () => {
      changeThemeOption!.click();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });

    const refreshedPalette = document.querySelector('[data-testid="command-palette"]')!;
    const groveOption = Array.from(refreshedPalette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("Grove"),
    ) as HTMLElement | undefined;
    expect(groveOption).toBeDefined();

    await act(async () => {
      groveOption!.click();
    });

    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("grove");
    expect(document.documentElement.style.getPropertyValue("--goat2-canvas")).toContain("oklch(");
  });

  it("finds live GOAT 2 bots and settings pages in search results", async () => {
    const openBot = vi.fn();
    renderPalette({ openBot });

    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    const palette = document.querySelector('[data-testid="command-palette"]')!;
    const input = palette.querySelector("input")!;

    // Bot search -> openBot
    await act(async () => {
      setInputValue(input, "Reviewer");
    });
    const botOption = Array.from(palette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("Reviewer"),
    ) as HTMLElement | undefined;
    expect(botOption).toBeDefined();
    await act(async () => {
      botOption!.click();
    });
    expect(openBot).toHaveBeenCalledWith("reviewer");

    // Reopen and search settings -> navigate to /settings/appearance
    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    const palette2 = document.querySelector('[data-testid="command-palette"]')!;
    const input2 = palette2.querySelector("input")!;
    await act(async () => {
      setInputValue(input2, "Appearance");
    });
    const settingsOption = Array.from(palette2.querySelectorAll('[role="option"]')).find(
      (el) => el.textContent?.includes("Appearance") && el.textContent?.includes("Settings"),
    ) as HTMLElement | undefined;
    expect(settingsOption).toBeDefined();
    await act(async () => {
      settingsOption!.click();
    });
    expect(navigated.some((n) => n.pathname === "/settings/appearance")).toBe(true);
  });

  it("opens the project's latest unsettled thread when open_project_folder returns created=false and surfaces real wire demo browse refusals without oscillating", async () => {
    const openThread = vi.fn();
    const openNewThread = vi.fn();
    const openProjectFolder = vi.fn(async (workspaceRoot: string) => ({
      project: {
        id: "api-server",
        title: "api-server",
        workspaceRoot,
        defaultModelSelection: null,
        scripts: [],
        createdAt: "2026-11-28T06:00:00.000Z",
        updatedAt: "2026-11-28T06:00:00.000Z",
        deletedAt: null,
      },
      created: false,
    }));
    // Real wire error shape emitted by fakeHost.ts / host when browse_directory is unavailable.
    const browse = vi.fn(async () => ({
      error: {
        code: "unavailable",
        reason: "not_available",
        message: "Browsing the host's folders is not available in this demo.",
      },
    }));

    renderPalette({
      browse,
      openProjectFolder,
      openThread,
      openNewThread,
      cards: () => ({
        "t-api-latest": makeCard("t-api-latest", "Refactor billing webhooks", {
          projectId: "api-server",
          updatedAt: "2026-11-30T13:00:00.000Z",
        }),
      }),
    });

    await act(async () => {
      openCommandPalette({ open: "add-project" });
    });

    const palette = document.querySelector('[data-testid="command-palette"]')!;
    const localFolderOption = Array.from(palette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("Local folder"),
    ) as HTMLElement;
    await act(async () => {
      localFolderOption.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });

    const alert = palette.querySelector('[role="alert"]');
    expect(alert?.textContent).toContain("Browsing the host's folders is not available in this demo.");
    // Must not re-subscribe / oscillate after canReadFiles flips false.
    expect(browse).toHaveBeenCalledTimes(1);

    // Submitting an already-known folder still succeeds via open_project_folder and opens its latest unsettled thread.
    const browseInput = palette.querySelector("input")!;
    await act(async () => {
      setInputValue(browseInput, "/Users/you/api-server");
    });
    const submitBtn = Array.from(palette.querySelectorAll("button")).find((btn) =>
      /^(Create & )?Add/.test(btn.textContent?.trim() ?? ""),
    )!;
    await act(async () => {
      submitBtn.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(openProjectFolder).toHaveBeenCalledWith("/Users/you/api-server", { createIfMissing: true, title: "api-server" });
    expect(openThread).toHaveBeenCalledWith("t-api-latest");
    expect(openNewThread).not.toHaveBeenCalled();
  });

  it("blocks Cmd+K and Cmd+P via capture-phase guard while a ConfirmDialog is active", async () => {
    renderPalette();
    const unsubscribeHost = subscribeConfirmDialogHost(() => {});
    const pendingConfirm = requestConfirmDialog("Delete this thread?");
    expect(pendingConfirm).toBeDefined();

    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
      dispatchKey(window, "p", { metaKey: true });
    });
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(0);

    // Once the confirm dialog closes, Cmd+K opens cleanly again.
    unsubscribeHost();
    await pendingConfirm;
    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(1);
  });

  it("keeps Cmd+K blocked while ConfirmDialog is active even when IME isComposing or keyCode 229 is set", async () => {
    renderPalette();
    const unsubscribeHost = subscribeConfirmDialogHost(() => {});
    const pendingConfirm = requestConfirmDialog("Delete this thread?");
    expect(pendingConfirm).toBeDefined();

    const makeImeCmdK = (options: { isComposing: boolean; keyCode: number; key?: string }) => {
      const event = new KeyboardEvent("keydown", {
        key: options.key ?? "k",
        code: "KeyK",
        metaKey: true,
        isComposing: options.isComposing,
        bubbles: true,
        cancelable: true,
      });
      Object.defineProperty(event, "keyCode", { value: options.keyCode, configurable: true });
      return event;
    };

    const composingEvent = makeImeCmdK({ isComposing: true, keyCode: 75 });
    const keyCode229Event = makeImeCmdK({ isComposing: false, keyCode: 229 });
    const processKey229Event = makeImeCmdK({ isComposing: false, keyCode: 229, key: "Process" });

    await act(async () => {
      window.dispatchEvent(composingEvent);
      window.dispatchEvent(keyCode229Event);
      window.dispatchEvent(processKey229Event);
    });

    expect(composingEvent.defaultPrevented).toBe(true);
    expect(keyCode229Event.defaultPrevented).toBe(true);
    expect(processKey229Event.defaultPrevented).toBe(true);
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(0);

    unsubscribeHost();
    await pendingConfirm;
  });

  it("routes Notifications and Machines settings items to live /settings/notifications and /settings/machines", async () => {
    renderPalette();
    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    const palette = document.querySelector('[data-testid="command-palette"]')!;
    const input = palette.querySelector("input")!;

    await act(async () => {
      setInputValue(input, "Thread notifications");
    });
    const notifOption = Array.from(palette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("Thread notifications"),
    ) as HTMLElement | undefined;
    expect(notifOption).toBeDefined();
    await act(async () => {
      notifOption!.click();
    });
    expect(navigated.some((n) => n.pathname === "/settings/notifications")).toBe(true);

    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    const palette2 = document.querySelector('[data-testid="command-palette"]')!;
    const input2 = palette2.querySelector("input")!;
    await act(async () => {
      setInputValue(input2, "Machines");
    });
    const machinesOption = Array.from(palette2.querySelectorAll('[role="option"]')).find(
      (el) => el.textContent?.includes("Machines") && el.textContent?.includes("Settings"),
    ) as HTMLElement | undefined;
    expect(machinesOption).toBeDefined();
    await act(async () => {
      machinesOption!.click();
    });
    expect(navigated.some((n) => n.pathname === "/settings/machines")).toBe(true);
  });

  it("navigates to new thread screen on 'New thread without a project'", async () => {
    const openNewThread = vi.fn();
    renderPalette({ openNewThread });

    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    const palette = document.querySelector('[data-testid="command-palette"]')!;
    const input = palette.querySelector("input")!;

    await act(async () => {
      setInputValue(input, ">New thread without a project");
    });
    const scratchOption = Array.from(palette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("New thread without a project"),
    ) as HTMLElement | undefined;
    expect(scratchOption).toBeDefined();

    await act(async () => {
      scratchOption!.click();
      await Promise.resolve();
    });
    expect(readNewThreadDraft().projectId).toBe(GOAT2_SCRATCH_PROJECT_ID);
    expect(openNewThread).toHaveBeenCalledTimes(1);
  });

  it("exposes 'Toggle right panel' when activeThreadId is set and refuses stopSession cleanly when disconnected", async () => {
    const onToggleRightPanel = vi.fn();
    renderPalette({ activeThreadId: "thread-auth", onToggleRightPanel });

    await act(async () => {
      dispatchKey(window, "k", { metaKey: true });
    });
    const palette = document.querySelector('[data-testid="command-palette"]')!;
    const input = palette.querySelector("input")!;

    await act(async () => {
      setInputValue(input, ">Toggle right panel");
    });
    const togglePanelOption = Array.from(palette.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes("Toggle right panel"),
    ) as HTMLElement | undefined;
    expect(togglePanelOption).toBeDefined();

    await act(async () => {
      togglePanelOption!.click();
      await Promise.resolve();
    });
    expect(onToggleRightPanel).toHaveBeenCalledTimes(1);

    // Without a connected HostClient installed, stopSession fails cleanly with host connection error.
    const result = await threadEnvironment.stopSession.run(null as never, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { threadId: "thread-auth" },
    });
    expect(result._tag).toBe("Failure");
    if (result._tag === "Failure") {
      expect(String(result.cause)).toContain("Not connected to GOAT host.");
      expect(String(result.cause)).not.toContain("branch");
    }
  });

  it("blocks Cmd+K over a generic modal dialog, toggles closed when unobstructed, and blocks when an overlay sits above the palette", async () => {
    renderPalette();
    const modal = document.createElement("div");
    modal.setAttribute("role", "dialog");
    modal.setAttribute("aria-modal", "true");
    document.body.appendChild(modal);

    let blockedEvent!: KeyboardEvent;
    await act(async () => {
      blockedEvent = dispatchKey(window, "k", { metaKey: true, code: "KeyK" });
    });
    expect(blockedEvent.defaultPrevented).toBe(true);
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(0);

    // Once the generic modal closes, Cmd+K opens the palette.
    modal.remove();
    await act(async () => {
      dispatchKey(window, "k", { metaKey: true, code: "KeyK" });
    });
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(1);

    // While a separate overlay sits above the open palette, Cmd+K must not close the palette underneath.
    const topOverlay = document.createElement("div");
    topOverlay.setAttribute("role", "dialog");
    topOverlay.setAttribute("aria-modal", "true");
    document.body.appendChild(topOverlay);
    let stackedEvent!: KeyboardEvent;
    await act(async () => {
      stackedEvent = dispatchKey(window, "k", { metaKey: true, code: "KeyK" });
    });
    expect(stackedEvent.defaultPrevented).toBe(true);
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(1);

    // Removing the upper overlay lets Cmd+K close the palette cleanly.
    topOverlay.remove();
    await act(async () => {
      dispatchKey(window, "k", { metaKey: true, code: "KeyK" });
    });
    expect(document.querySelectorAll('[data-testid="command-palette"]')).toHaveLength(0);
  });
});
