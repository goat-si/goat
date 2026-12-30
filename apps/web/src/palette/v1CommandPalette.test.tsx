// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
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

function makeProject(id: string, title: string, workspaceRoot = `/Users/dev/${title}`, ts = "2026-11-28T00:00:00.000Z"): Project {
  return { id, title, workspaceRoot, defaultModelSelection: null, scripts: [], createdAt: ts, updatedAt: ts, deletedAt: null };
}

const SAMPLE_PROJECT = makeProject("proj-1", "goat-app");

function dispatchKey(target: EventTarget, key: string, init: KeyboardEventInit = {}): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(event);
  return event;
}

function setInputValue(input: HTMLInputElement, value: string): void {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function setupJsdomEnvironment(): void {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn((media: string) => ({
      matches: false,
      media,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
  Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
  const measureHeight = (el: Element) =>
    typeof el.className === "string" && el.className.includes("overflow-x-hidden") ? 800 : 36;
  const rect = (h: number) => ({ width: 520, height: h, top: 0, left: 0, right: 520, bottom: h, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
  Object.defineProperties(HTMLElement.prototype, {
    clientHeight: { configurable: true, get() { return measureHeight(this); } },
    offsetHeight: { configurable: true, get() { return measureHeight(this); } },
    clientWidth: { configurable: true, value: 520 },
    offsetWidth: { configurable: true, value: 520 },
  });
  HTMLElement.prototype.getBoundingClientRect = function () { return rect(measureHeight(this)); };
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    private cb: ResizeObserverCallback;
    constructor(cb: ResizeObserverCallback) { this.cb = cb; }
    observe(target: Element) {
      const h = measureHeight(target);
      const box = [{ blockSize: h, inlineSize: 520 }];
      this.cb([{ target, contentRect: rect(h), borderBoxSize: box, contentBoxSize: box, devicePixelContentBoxSize: box } as unknown as ResizeObserverEntry], this as unknown as ResizeObserver);
    }
    unobserve() {}
    disconnect() {}
  };
  if (!Element.prototype.scrollIntoView) Element.prototype.scrollIntoView = vi.fn();
}

describe("V1CommandPalette (G20 verbatim GOAT 1 CommandPalette)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let navigated: Array<{ pathname: string; search?: Record<string, unknown> }>;

  const palettes = () => document.querySelectorAll('[data-testid="command-palette"]');
  const getPalette = () => document.querySelector('[data-testid="command-palette"]')!;
  const getOptions = (rootEl: ParentNode = getPalette()) =>
    Array.from(rootEl.querySelectorAll<HTMLElement>('[role="option"]'));
  const findOption = (match: string | ((text: string) => boolean), rootEl?: ParentNode) =>
    getOptions(rootEl).find((el) => (typeof match === "string" ? (el.textContent ?? "").includes(match) : match(el.textContent ?? "")));
  const pressCmdK = (extra: KeyboardEventInit = {}) =>
    act(async () => { dispatchKey(window, "k", { metaKey: true, ...extra }); });
  const typeQuery = (value: string) =>
    act(async () => { setInputValue(getPalette().querySelector("input")!, value); });
  const clickOption = async (match: string | ((text: string) => boolean), settleMs = 0) => {
    const opt = findOption(match);
    expect(opt).toBeDefined();
    await act(async () => {
      opt!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    if (settleMs > 0) await act(async () => { await vi.advanceTimersByTimeAsync(settleMs); });
    return opt!;
  };
  const clickButton = async (pattern: RegExp, beforeClick?: () => void) => {
    const btn = Array.from(getPalette().querySelectorAll("button")).find((el) => pattern.test(el.textContent?.trim() ?? ""));
    expect(btn).toBeDefined();
    beforeClick?.();
    await act(async () => {
      btn!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
  };
  const openLocalFolderBrowse = async () => {
    await act(async () => { openCommandPalette({ open: "add-project" }); });
    expect(palettes()).toHaveLength(1);
    expect(getPalette().textContent).toContain("Local folder");
    await clickOption("Local folder");
  };

  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.clear();
    __resetThemeStoreForTests();
    __resetAppearancePrefsForTests();
    clearPalettePortStateForTests();
    setGoat2HostProjects([SAMPLE_PROJECT], null);
    setupJsdomEnvironment();
    navigated = [];
    setGoat2Navigator((options) => {
      navigated.push({
        pathname: options.to ?? "",
        ...(typeof options.search === "object" && options.search !== null ? { search: options.search as Record<string, unknown> } : {}),
      });
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => { root.unmount(); });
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
      "thread-auth": makeCard("thread-auth", "Refactor OAuth handshake", { updatedAt: "2026-11-30T12:05:00.000Z" }),
      "thread-billing": makeCard("thread-billing", "Fix billing webhook retries", { updatedAt: "2026-11-30T11:55:00.000Z" }),
    };
    const props: V1CommandPaletteProps = {
      browse: vi.fn(async (): Promise<DirectoryBrowse> => ({
        parentPath: "/Users/dev",
        entries: [{ name: "Developer", fullPath: "/Users/dev/Developer" }],
      })),
      openProjectFolder: vi.fn(async (workspaceRoot: string) => ({
        project: makeProject("proj-new", workspaceRoot.split("/").at(-1) ?? "project", workspaceRoot, "2026-11-30T12:00:00.000Z"),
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
    act(() => { root.render(createElement(V1CommandPalette, props)); });
    return props;
  }

  async function submitGitUrlClone(beforeSubmit?: () => void) {
    await act(async () => { openCommandPalette({ open: "add-project" }); });
    await clickOption("Git URL");
    await typeQuery("https://github.com/owner/repo.git");
    await clickButton(/Continue/);
    await typeQuery("/Users/dev/repo");
    await clickButton(/^(Create & )?Clone/, beforeSubmit);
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
    expect(palettes()).toHaveLength(0);

    await pressCmdK();
    expect(palettes()).toHaveLength(1);
    const input = getPalette().querySelector("input");
    expect(input).not.toBeNull();

    await act(async () => { dispatchKey(input ?? document, "Escape"); });
    expect(palettes()).toHaveLength(0);

    // Cmd+K toggles open and closed cleanly without double-toggling.
    await pressCmdK();
    expect(palettes()).toHaveLength(1);
    await pressCmdK();
    expect(palettes()).toHaveLength(0);
  });

  it("searches local threads via useThreadShells and debounced host messages via useThreadSearch", async () => {
    const searcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [{
        threadId: "thread-billing", projectId: "proj-1", title: "Fix billing webhook retries",
        updatedAt: "2026-11-30T11:55:00.000Z", source: "assistant_message",
        snippet: "Idempotency key verified for Stripe webhook payload.",
        messageId: "msg-42", messageCreatedAt: "2026-11-30T11:50:00.000Z",
      }],
    }));
    renderPalette({ searcher });

    await pressCmdK();
    await typeQuery("OAuth");
    expect(getPalette().textContent).toContain("Refactor OAuth handshake");

    await typeQuery("Idempotency");
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(searcher).toHaveBeenCalledWith(
      expect.objectContaining({ query: "Idempotency", kinds: ["user"], excludeSideChats: true }),
      expect.any(AbortSignal),
    );
    expect(getPalette().textContent).toContain("Idempotency key verified");
  });

  it("labels peer threads with their machine name, excludes workers/bots/side-chats, matches peer messages, and routes to the peer environment", async () => {
    const remoteNav: Array<{ to?: string }> = [];
    setGoat2Navigator((options) => { remoteNav.push({ ...(options.to ? { to: options.to } : {}) }); });
    const remoteCard = makeCard("t-peer-1", "Deploy checklist on Studio", {
      updatedAt: "2026-11-30T12:05:00.000Z",
      projectId: null,
      engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/Users/jun/Developer/goat" },
      machine: { nodeId: "m2", name: "Mac Studio" },
    });
    const searcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [{
        threadId: "t-peer-1", host: "m2", hostName: "Mac Studio", kind: "user",
        title: "Deploy checklist on Studio", updatedAt: "2026-11-30T12:05:00.000Z",
        source: "assistant_message", snippet: "Verified notarized build on Mac Studio",
        messageId: "msg-peer-1", messageCreatedAt: "2026-11-30T12:04:00.000Z",
      }],
    }));
    renderPalette({
      cards: () => ({
        ':remote:["m2","t-peer-1"]': remoteCard,
        "t-worker-1": makeCard("t-worker-1", "Deploy worker hidden", { updatedAt: "2026-11-30T12:06:00.000Z", kind: "worker" }),
        "t-side-1": makeCard("t-side-1", "Deploy side hidden", { updatedAt: "2026-11-30T12:06:00.000Z", sideChatOf: "thread-oauth" }),
      }),
      searcher,
    });

    await pressCmdK();
    await typeQuery("Deploy");
    const text = getPalette().textContent;
    expect(text).toContain("Deploy checklist on Studio");
    expect(text).toContain("Mac Studio");
    expect(text).not.toContain("Deploy worker hidden");
    expect(text).not.toContain("Deploy side hidden");

    await typeQuery("notarized");
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(getPalette().textContent).toContain("Verified notarized build on Mac Studio");

    await clickOption("Deploy checklist on Studio");
    expect(remoteNav.at(-1)?.to).toContain("/m2/t-peer-1");
  });

  it("opens the Add Project flow inside the SAME single CommandPalette, browses folders, and submits open_project_folder", async () => {
    const browse = vi.fn(async (partialPath: string): Promise<DirectoryBrowse> =>
      partialPath === "~/"
        ? { parentPath: "/Users/dev", entries: [{ name: "Developer", fullPath: "/Users/dev/Developer" }] }
        : { parentPath: "/Users/dev/Developer", entries: [{ name: "new-app", fullPath: "/Users/dev/Developer/new-app" }] },
    );
    const openProjectFolder = vi.fn(async (workspaceRoot: string) => ({
      project: makeProject("proj-new-app", "new-app", workspaceRoot, "2026-11-30T12:00:00.000Z"),
      created: true,
    }));
    const openNewThread = vi.fn();
    renderPalette({ browse, openProjectFolder, openNewThread });

    await openLocalFolderBrowse();
    expect(browse).toHaveBeenCalledWith("~/", "/Users/dev/goat-app");
    expect(getPalette().querySelector("input")!.value).toBe("~/");
    expect(getPalette().textContent).toContain("Developer");

    await typeQuery("/Users/dev/Developer/new-app");
    await clickButton(/^(Create & )?Add/);

    expect(openProjectFolder).toHaveBeenCalledWith("/Users/dev/Developer/new-app", { createIfMissing: true, title: "new-app" });
    expect(openNewThread).toHaveBeenCalledTimes(1);
    expect(palettes()).toHaveLength(0);
  });

  it("offers New folder for a typed name no folder has, makes it in the browsed folder and browses into it", async () => {
    const browse = vi.fn(async (partialPath: string): Promise<DirectoryBrowse> =>
      partialPath === "~/new-app/"
        ? { parentPath: "/Users/dev/new-app", entries: [] }
        : { parentPath: "/Users/dev", entries: [{ name: "Developer", fullPath: "/Users/dev/Developer" }] },
    );
    const createDirectory = vi.fn(async (parentPath: string, name: string) => ({ name, fullPath: `${parentPath}/${name}` }));
    renderPalette({ browse, createDirectory });

    await openLocalFolderBrowse();
    await typeQuery("~/Developer");
    expect(getOptions().some((el) => (el.textContent ?? "").includes("New folder"))).toBe(false);

    await typeQuery("~/new-app");
    const newFolder = await clickOption("New folder “new-app”", 50);
    expect(newFolder.textContent).toContain("/Users/dev");
    expect(createDirectory).toHaveBeenCalledWith("/Users/dev", "new-app");
    expect(getPalette().querySelector("input")!.value).toBe("~/new-app/");
    expect(browse).toHaveBeenCalledWith("~/new-app/", "/Users/dev/goat-app");
  });

  it("switches live appearance mode (System / Light / Dark) through lifted CommandPaletteThemeItems", async () => {
    renderPalette();
    expect(getThemeMode()).toBe("system");

    await pressCmdK();
    await typeQuery(">Change appearance");
    await clickOption(
      (t) => t.includes("Change appearance") && !t.includes("System") && !t.includes("Light") && !t.includes("Dark"),
      50,
    );
    expect(getPalette().textContent).toContain("Dark");
    await clickOption("Dark");

    expect(getThemeMode()).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
  });

  it("switches live color theme palettes through Cmd+K Change theme (COLOR_PALETTES_SUPPORTED = true)", async () => {
    renderPalette();
    await pressCmdK();
    await typeQuery(">Change theme");
    await clickOption("Change theme", 50);
    await clickOption("Grove");

    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("grove");
    expect(document.documentElement.style.getPropertyValue("--goat2-canvas")).toBe("#141916");
  });

  it("finds live GOAT 2 bots and settings pages in search results", async () => {
    const openBot = vi.fn();
    renderPalette({ openBot });

    await pressCmdK();
    await typeQuery("Reviewer");
    await clickOption("Reviewer");
    expect(openBot).toHaveBeenCalledWith("reviewer");

    await pressCmdK();
    await typeQuery("Appearance");
    await clickOption((t) => t.includes("Appearance") && t.includes("Settings"));
    expect(navigated.some((n) => n.pathname === "/settings/appearance")).toBe(true);
  });

  it("opens the project's latest unsettled thread when open_project_folder returns created=false and surfaces real wire demo browse refusals without oscillating", async () => {
    const openThread = vi.fn();
    const openNewThread = vi.fn();
    const openProjectFolder = vi.fn(async (workspaceRoot: string) => ({
      project: makeProject("api-server", "api-server", workspaceRoot, "2026-11-28T06:00:00.000Z"),
      created: false,
    }));
    const browse = vi.fn(async () => ({
      error: { code: "unavailable", reason: "not_available", message: "Browsing the host's folders is not available in this demo." },
    }));

    renderPalette({
      browse,
      openProjectFolder,
      openThread,
      openNewThread,
      cards: () => ({
        "t-api-latest": makeCard("t-api-latest", "Refactor billing webhooks", { projectId: "api-server", updatedAt: "2026-11-30T13:00:00.000Z" }),
      }),
    });

    await openLocalFolderBrowse();
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });

    expect(getPalette().querySelector('[role="alert"]')?.textContent).toContain("Browsing the host's folders is not available in this demo.");
    expect(browse).toHaveBeenCalledTimes(1);

    await typeQuery("/Users/you/api-server");
    await clickButton(/^(Create & )?Add/);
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
    expect(palettes()).toHaveLength(0);

    unsubscribeHost();
    await pendingConfirm;
    await pressCmdK();
    expect(palettes()).toHaveLength(1);
  });

  it("keeps Cmd+K blocked while ConfirmDialog is active even when IME isComposing or keyCode 229 is set", async () => {
    renderPalette();
    const unsubscribeHost = subscribeConfirmDialogHost(() => {});
    const pendingConfirm = requestConfirmDialog("Delete this thread?");
    expect(pendingConfirm).toBeDefined();

    const makeImeCmdK = (options: { isComposing: boolean; keyCode: number; key?: string }) => {
      const event = new KeyboardEvent("keydown", {
        key: options.key ?? "k", code: "KeyK", metaKey: true, isComposing: options.isComposing, bubbles: true, cancelable: true,
      });
      Object.defineProperty(event, "keyCode", { value: options.keyCode, configurable: true });
      return event;
    };
    const events = [
      makeImeCmdK({ isComposing: true, keyCode: 75 }),
      makeImeCmdK({ isComposing: false, keyCode: 229 }),
      makeImeCmdK({ isComposing: false, keyCode: 229, key: "Process" }),
    ];

    await act(async () => { for (const ev of events) window.dispatchEvent(ev); });
    for (const ev of events) expect(ev.defaultPrevented).toBe(true);
    expect(palettes()).toHaveLength(0);

    unsubscribeHost();
    await pendingConfirm;
  });

  it("routes Notifications and Machines settings items to live /settings/notifications and /settings/machines", async () => {
    renderPalette();
    await pressCmdK();
    await typeQuery("Thread notifications");
    await clickOption("Thread notifications");
    expect(navigated.some((n) => n.pathname === "/settings/notifications")).toBe(true);

    await pressCmdK();
    await typeQuery("Machines");
    await clickOption((t) => t.includes("Machines") && t.includes("Settings"));
    expect(navigated.some((n) => n.pathname === "/settings/machines")).toBe(true);
  });

  it("navigates to new thread screen on 'New thread without a project'", async () => {
    const openNewThread = vi.fn();
    renderPalette({ openNewThread });
    await pressCmdK();
    await typeQuery(">New thread without a project");
    await clickOption("New thread without a project");
    expect(readNewThreadDraft().projectId).toBe(GOAT2_SCRATCH_PROJECT_ID);
    expect(openNewThread).toHaveBeenCalledTimes(1);
  });

  it("exposes 'Toggle right panel' when activeThreadId is set and refuses stopSession cleanly when disconnected", async () => {
    const onToggleRightPanel = vi.fn();
    renderPalette({ activeThreadId: "thread-auth", onToggleRightPanel });
    await pressCmdK();
    await typeQuery(">Toggle right panel");
    await clickOption("Toggle right panel");
    expect(onToggleRightPanel).toHaveBeenCalledTimes(1);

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
    const addModal = () => {
      const el = document.createElement("div");
      el.setAttribute("role", "dialog");
      el.setAttribute("aria-modal", "true");
      document.body.appendChild(el);
      return el;
    };

    const modal = addModal();
    let blockedEvent!: KeyboardEvent;
    await act(async () => { blockedEvent = dispatchKey(window, "k", { metaKey: true, code: "KeyK" }); });
    expect(blockedEvent.defaultPrevented).toBe(true);
    expect(palettes()).toHaveLength(0);

    modal.remove();
    await pressCmdK({ code: "KeyK" });
    expect(palettes()).toHaveLength(1);

    const topOverlay = addModal();
    let stackedEvent!: KeyboardEvent;
    await act(async () => { stackedEvent = dispatchKey(window, "k", { metaKey: true, code: "KeyK" }); });
    expect(stackedEvent.defaultPrevented).toBe(true);
    expect(palettes()).toHaveLength(1);

    topOverlay.remove();
    await pressCmdK({ code: "KeyK" });
    expect(palettes()).toHaveLength(0);
  });
});
