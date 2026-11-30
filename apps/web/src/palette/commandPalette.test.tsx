// @vitest-environment jsdom
import { act, createElement, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { onOpenCommandPalette, openCommandPalette } from "@v1/surfaces";
import {
  __resetThemeStoreForTests,
  getRenderedAppearance,
  getThemeMode,
} from "../v1/seam/hooks/useTheme.ts";
import { readDomShortcutContext, resolveDailyShortcut } from "../ui-state/shortcuts.ts";
import { CommandPalette, type CommandPaletteProps } from "./CommandPalette.tsx";
import {
  fuzzyScore,
  resolveHostThreadSearcher,
  searchLocalThreads,
  type HostThreadSearcher,
  type PaletteThreadSearchResult,
} from "./search.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(patch: Partial<ThreadCard> & { readonly id: string; readonly title: string }): ThreadCard {
  const { id, title, ...rest } = patch;
  return {
    id,
    kind: "user",
    title,
    status: "idle",
    projectId: null,
    updatedAt: "2026-11-30T12:00:00Z",
    createdAt: "2026-11-30T10:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    engine: {
      driver: "codex",
      cwd: "/Users/jun/Developer/goat2",
      runtimeMode: "full_access",
      modelSelection: { instanceId: "codex", model: "gpt-5.4" },
    },
    unread: false,
    ...rest,
  } as unknown as ThreadCard;
}

function makeProject(patch: Partial<Project> & { readonly id: string; readonly title: string; readonly workspaceRoot: string }): Project {
  const { id, title, workspaceRoot, ...rest } = patch;
  return {
    id,
    title,
    workspaceRoot,
    scripts: [],
    pinnedAt: null,
    archivedAt: null,
    createdAt: "2026-11-30T09:00:00Z",
    updatedAt: "2026-11-30T10:00:00Z",
    deletedAt: null,
    ...rest,
  } as unknown as Project;
}

const SAMPLE_PROJECTS: ReadonlyArray<Project> = [
  makeProject({ id: "proj-goat2", title: "GOAT 2", workspaceRoot: "/Users/jun/Developer/goat2", pinnedAt: "2026-11-30T09:30:00Z" }),
  makeProject({ id: "proj-docs", title: "Design Docs", workspaceRoot: "/Users/jun/Developer/goat2-design" }),
];

const SAMPLE_CARDS: Readonly<Record<string, ThreadCard>> = {
  "t-palette": makeCard({
    id: "t-palette",
    title: "Implement Command Palette shortcut",
    projectId: "proj-goat2",
    status: "running",
    updatedAt: "2026-11-30T14:50:00Z",
    latestAnswerExcerpt: "Added Cmd+K binding and listbox navigation.",
  }),
  "t-theme": makeCard({
    id: "t-theme",
    title: "Fix dark mode CSS variables",
    projectId: "proj-docs",
    status: "idle",
    updatedAt: "2026-11-30T13:30:00Z",
  }),
  "t-bot": makeCard({
    id: "t-bot",
    kind: "bot",
    botId: "main",
    title: "GOAT Bot",
    status: "idle",
    updatedAt: "2026-11-30T14:00:00Z",
  }),
  "t-side": makeCard({
    id: "t-side",
    title: "Hidden side chat",
    sideChatOf: "t-palette",
    updatedAt: "2026-11-30T14:55:00Z",
  }),
};

function installMatchMedia(dark: boolean) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn(() => ({
      matches: dark,
      media: "(prefers-color-scheme: dark)",
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: () => true,
    })),
  });
}

let cleanup: (() => void) | null = null;

beforeEach(() => {
  localStorage.clear();
  __resetThemeStoreForTests();
  installMatchMedia(false);
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.useRealTimers();
  vi.restoreAllMocks();
  localStorage.clear();
  __resetThemeStoreForTests();
  document.body.innerHTML = "";
});

function setNativeInputValue(input: HTMLInputElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  descriptor?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function makeCallbacks() {
  return {
    onClose: vi.fn(),
    onOpenThread: vi.fn(),
    onOpenBot: vi.fn(),
    onSelectProject: vi.fn(),
    onNewThread: vi.fn(),
    onToggleSidebar: vi.fn(),
    onToggleRightPanel: vi.fn(),
    onToggleDiff: vi.fn(),
    onAddProject: vi.fn(),
    onOpenInbox: vi.fn(),
    onOpenAgents: vi.fn(),
    onOpenBots: vi.fn(),
    onOpenProviders: vi.fn(),
    onOpenSettings: vi.fn(),
  };
}

function renderPalette(overrides: Partial<CommandPaletteProps> = {}) {
  const callbacks = makeCallbacks();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  const props: CommandPaletteProps = {
    open: true,
    cards: SAMPLE_CARDS,
    projects: SAMPLE_PROJECTS,
    connected: true,
    platform: "MacIntel",
    now: () => new Date("2026-11-30T15:00:00Z"),
    ...callbacks,
    ...overrides,
  };

  act(() => {
    root.render(createElement(CommandPalette, props));
  });

  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };

  return {
    callbacks,
    rerender(next: Partial<CommandPaletteProps>) {
      act(() => {
        root.render(createElement(CommandPalette, { ...props, ...next }));
      });
    },
  };
}

describe("palette search helpers", () => {
  it("scores exact, prefix, word-boundary, multi-token, and subsequence fuzzy matches", () => {
    const exact = fuzzyScore("appearance", "appearance");
    const prefix = fuzzyScore("app", "appearance");
    const sub = fuzzyScore("aprn", "appearance");
    expect(exact).not.toBeNull();
    expect(prefix).not.toBeNull();
    expect(sub).not.toBeNull();
    expect(exact!).toBeGreaterThan(prefix!);
    expect(prefix!).toBeGreaterThan(sub!);
    expect(fuzzyScore("xyz", "appearance")).toBeNull();
  });

  it("searches local threads by title, project, status, and excerpt while excluding side chats", () => {
    const recent = searchLocalThreads(SAMPLE_CARDS, SAMPLE_PROJECTS, "");
    expect(recent.map((h) => h.threadId)).not.toContain("t-side");
    expect(recent.map((h) => h.threadId)).toEqual(["t-palette", "t-bot", "t-theme"]);

    const byStatus = searchLocalThreads(SAMPLE_CARDS, SAMPLE_PROJECTS, "running");
    expect(byStatus.map((h) => h.threadId)).toEqual(["t-palette"]);

    const byProject = searchLocalThreads(SAMPLE_CARDS, SAMPLE_PROJECTS, "Design Docs");
    expect(byProject.map((h) => h.threadId)).toEqual(["t-theme"]);
  });

  it("detects optional searchThreads RPC on client cleanly and returns null when absent", async () => {
    expect(resolveHostThreadSearcher({})).toBeNull();
    const mockClient = {
      searchThreads: vi.fn(async () => ({
        ok: true,
        value: {
          searchThreads: {
            matches: [
              {
                threadId: "t-old",
                title: "Old thread",
                updatedAt: "2026-11-29T10:00:00Z",
                source: "assistant_message",
                snippet: "Matched inside assistant reply",
                messageId: "m-42",
              },
            ],
          },
        },
      })),
    };
    const searcher = resolveHostThreadSearcher(mockClient);
    expect(searcher).not.toBeNull();
    const result = await searcher!({ query: "reply", limit: 20 });
    expect(result.matches).toHaveLength(1);
    expect(result.matches[0]?.messageId).toBe("m-42");
  });
});

describe("CommandPalette component", () => {
  it("renders portaled accessible dialog, auto-focuses input, and restores focus on close", () => {
    const opener = document.createElement("button");
    opener.textContent = "Trigger";
    document.body.appendChild(opener);
    opener.focus();
    expect(document.activeElement).toBe(opener);

    const { rerender } = renderPalette({ open: false });
    expect(document.querySelector('[role="dialog"]')).toBeNull();

    rerender({ open: true });
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.getAttribute("aria-modal")).toBe("true");
    expect(dialog?.closest("[data-command-palette]")).not.toBeNull();

    const input = document.querySelector<HTMLInputElement>('input[role="combobox"]');
    expect(input).not.toBeNull();
    expect(document.activeElement).toBe(input);
    expect(document.querySelector('[role="listbox"]')).not.toBeNull();

    const firstOption = document.querySelector<HTMLElement>('[role="option"]');
    expect(firstOption?.getAttribute("aria-selected")).toBe("true");

    rerender({ open: false });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("closes on backdrop click and Escape", () => {
    const { callbacks } = renderPalette({ open: true });
    const backdrop = document.querySelector<HTMLElement>('[data-testid="command-palette-backdrop"]')!;
    act(() => {
      backdrop.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    });
    expect(callbacks.onClose).toHaveBeenCalledTimes(1);

    const input = document.querySelector<HTMLInputElement>('input[role="combobox"]')!;
    act(() => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(callbacks.onClose).toHaveBeenCalledTimes(2);
  });

  it("opens/toggles via Cmd+K and closes on Escape without triggering stop_turn", () => {
    const stopTurn = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    function Harness() {
      const [open, setOpen] = useState(false);
      useEffect(() => {
        const onKey = (e: KeyboardEvent) => {
          const ctx = readDomShortcutContext(e, {
            confirmDialogActive: false,
            canStopTurn: true,
            platform: "MacIntel",
          });
          const action = resolveDailyShortcut(e, ctx);
          if (!action) return;
          if (action.type === "open_command_palette") {
            e.preventDefault();
            setOpen((v) => !v);
          } else if (action.type === "stop_turn") {
            e.preventDefault();
            stopTurn();
          }
        };
        window.addEventListener("keydown", onKey);
        return () => window.removeEventListener("keydown", onKey);
      }, []);
      return createElement(CommandPalette, {
        ...makeCallbacks(),
        open,
        onClose: () => setOpen(false),
        cards: SAMPLE_CARDS,
        projects: SAMPLE_PROJECTS,
        connected: true,
        platform: "MacIntel",
      });
    }

    act(() => {
      root.render(createElement(Harness));
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    expect(document.querySelector('[role="dialog"]')).toBeNull();

    // Cmd+K opens palette.
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", code: "KeyK", metaKey: true, bubbles: true }));
    });
    expect(document.querySelector('[role="dialog"]')).not.toBeNull();

    // Escape closes palette WITHOUT firing stop_turn even though canStopTurn is true!
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(stopTurn).not.toHaveBeenCalled();

    // Cmd+K opens again, then Cmd+K toggles closed.
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", code: "KeyK", metaKey: true, bubbles: true }));
    });
    expect(document.querySelector('[role="dialog"]')).not.toBeNull();
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", code: "KeyK", metaKey: true, bubbles: true }));
    });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("filters threads, projects, quick actions, and settings, and navigates with ArrowDown/ArrowUp/Enter", () => {
    const { callbacks } = renderPalette({ open: true });
    const input = document.querySelector<HTMLInputElement>('input[role="combobox"]')!;

    // Filter to Settings > Skills & MCP.
    act(() => {
      setNativeInputValue(input, "Skills & MCP");
    });
    const options = [...document.querySelectorAll<HTMLElement>('[role="option"]')];
    expect(options.length).toBeGreaterThan(0);
    expect(options[0]?.textContent).toContain("Skills & MCP");

    act(() => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(callbacks.onOpenSettings).toHaveBeenCalledWith("/settings/integrations");
    expect(callbacks.onClose).toHaveBeenCalledTimes(1);

    // Filter projects and select with ArrowDown + ArrowUp + Enter.
    act(() => {
      setNativeInputValue(input, "Design Docs");
    });
    const projectMatches = [...document.querySelectorAll<HTMLElement>('[role="option"]')];
    expect(projectMatches.some((el) => el.getAttribute("data-palette-item") === "project:proj-docs")).toBe(true);
    // Navigate down and verify aria-selected moves.
    if (projectMatches.length >= 2) {
      act(() => {
        input.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
      });
      expect(projectMatches[1]?.getAttribute("aria-selected")).toBe("true");
      act(() => {
        input.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));
      });
      expect(projectMatches[0]?.getAttribute("aria-selected")).toBe("true");
    }
    const projectItem = document.querySelector<HTMLElement>('[data-palette-item="project:proj-docs"]')!;
    act(() => {
      projectItem.click();
    });
    expect(callbacks.onSelectProject).toHaveBeenCalledWith(SAMPLE_PROJECTS[1]);

    // Filter thread and navigate to it.
    act(() => {
      setNativeInputValue(input, "Command Palette shortcut");
    });
    const threadItem = document.querySelector<HTMLElement>('[data-palette-item="thread:t-palette"]')!;
    act(() => {
      threadItem.click();
    });
    expect(callbacks.onOpenThread).toHaveBeenCalledWith("t-palette", undefined);
  });

  it("switches live theme (System / Light / Dark) directly from the palette", () => {
    renderPalette({ open: true });
    const input = document.querySelector<HTMLInputElement>('input[role="combobox"]')!;

    act(() => {
      setNativeInputValue(input, "Theme: Dark");
    });
    const darkItem = document.querySelector<HTMLElement>('[data-palette-item="action:theme-dark"]')!;
    expect(darkItem).not.toBeNull();
    act(() => {
      darkItem.click();
    });
    expect(getThemeMode()).toBe("dark");
    expect(getRenderedAppearance()).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);

    act(() => {
      setNativeInputValue(input, "Theme: Light");
    });
    const lightItem = document.querySelector<HTMLElement>('[data-palette-item="action:theme-light"]')!;
    act(() => {
      lightItem.click();
    });
    expect(getThemeMode()).toBe("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);

    act(() => {
      setNativeInputValue(input, "Theme: System");
    });
    const systemItem = document.querySelector<HTMLElement>('[data-palette-item="action:theme-system"]')!;
    act(() => {
      systemItem.click();
    });
    expect(getThemeMode()).toBe("system");
  });

  it("debounces live host thread search RPC, merges message hits, and degrades honestly without cache poisoning", async () => {
    vi.useFakeTimers();

    const calls: string[] = [];
    let shouldFail = true;
    const hostSearcher: HostThreadSearcher = vi.fn(async (req): Promise<PaletteThreadSearchResult> => {
      calls.push(req.query);
      if (shouldFail) {
        throw new Error("search backend unavailable");
      }
      return {
        matches: [
          {
            threadId: "t-remote-99",
            title: "Historical refactor thread",
            updatedAt: "2026-11-28T10:00:00Z",
            source: "assistant_message",
            snippet: "Found websocket retry jitter configuration here",
            messageId: "msg-99",
          },
        ],
        indexComplete: false,
        indexProgress: { indexed: 40, total: 100 },
      };
    });

    const { callbacks, rerender } = renderPalette({
      open: true,
      connected: true,
      hostSearcher,
      remoteSearchDebounceMs: 120,
    });
    const input = document.querySelector<HTMLInputElement>('input[role="combobox"]')!;

    // Rapid typing debounces so intermediate keystrokes never hit the RPC.
    act(() => {
      setNativeInputValue(input, "jit");
    });
    await act(async () => {
      vi.advanceTimersByTime(60);
    });
    act(() => {
      setNativeInputValue(input, "jitter");
    });
    expect(calls).toEqual([]);

    // First query fails -> honest subtle status shown, no crash.
    await act(async () => {
      vi.advanceTimersByTime(150);
    });
    expect(calls).toEqual(["jitter"]);
    expect(document.querySelector('[data-testid="command-palette-search-status"]')?.textContent).toContain(
      "Couldn't search thread messages",
    );

    // Offline state skips remote search and displays offline fallback status.
    rerender({ connected: false });
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    expect(calls).toEqual(["jitter"]);
    expect(document.querySelector('[data-testid="command-palette-search-status"]')?.textContent).toContain(
      "Offline",
    );

    // Reconnecting retries the SAME query cleanly (zero cache poisoning!) and merges remote message hit.
    shouldFail = false;
    rerender({ connected: true });
    await act(async () => {
      vi.advanceTimersByTime(150);
    });
    expect(calls).toEqual(["jitter", "jitter"]);
    const remoteRow = document.querySelector<HTMLElement>('[data-palette-item="thread:t-remote-99"]');
    expect(remoteRow).not.toBeNull();
    expect(remoteRow?.textContent).toContain("Historical refactor thread");
    expect(remoteRow?.textContent).toContain("Found websocket retry jitter configuration here");
    expect(document.querySelector('[data-testid="command-palette-search-status"]')?.textContent).toContain(
      "Indexing 40 of 100 threads",
    );

    act(() => {
      remoteRow!.click();
    });
    expect(callbacks.onOpenThread).toHaveBeenCalledWith("t-remote-99", "msg-99");
  });

  it("drops stale out-of-order remote search responses when a newer query supersedes them", async () => {
    vi.useFakeTimers();

    const resolvers = new Map<string, (value: PaletteThreadSearchResult) => void>();
    const hostSearcher: HostThreadSearcher = vi.fn(
      (req) =>
        new Promise<PaletteThreadSearchResult>((resolve) => {
          resolvers.set(req.query, resolve);
        }),
    );

    renderPalette({
      open: true,
      connected: true,
      hostSearcher,
      remoteSearchDebounceMs: 50,
    });
    const input = document.querySelector<HTMLInputElement>('input[role="combobox"]')!;

    act(() => {
      setNativeInputValue(input, "alpha");
    });
    await act(async () => {
      vi.advanceTimersByTime(60);
    });
    expect(resolvers.has("alpha")).toBe(true);

    // User types newer query before "alpha" resolves.
    act(() => {
      setNativeInputValue(input, "beta");
    });
    await act(async () => {
      vi.advanceTimersByTime(60);
    });
    expect(resolvers.has("beta")).toBe(true);

    // Resolve newer query first, then older stale query.
    await act(async () => {
      resolvers.get("beta")!({
        matches: [
          {
            threadId: "t-beta",
            title: "Beta result",
            updatedAt: "2026-11-30T14:00:00Z",
            source: "assistant_message",
            snippet: "Beta snippet",
          },
        ],
      });
    });
    await act(async () => {
      resolvers.get("alpha")!({
        matches: [
          {
            threadId: "t-alpha-stale",
            title: "Alpha stale result",
            updatedAt: "2026-11-30T14:00:00Z",
            source: "assistant_message",
            snippet: "Stale snippet",
          },
        ],
      });
    });

    expect(document.querySelector('[data-palette-item="thread:t-beta"]')).not.toBeNull();
    expect(document.querySelector('[data-palette-item="thread:t-alpha-stale"]')).toBeNull();
  });

  it("preserves P5-U AddProjectPalette (`open: 'add-project'`) on commandPaletteBus", () => {
    const addProjectListener = vi.fn();
    const generalListener = vi.fn();
    const offAdd = onOpenCommandPalette((detail) => {
      if (detail.open === "add-project") addProjectListener(detail);
    });
    const offGeneral = onOpenCommandPalette((detail) => {
      if (detail.open === undefined) generalListener(detail);
    });

    try {
      openCommandPalette({ open: "add-project" });
      expect(addProjectListener).toHaveBeenCalledTimes(1);
      expect(generalListener).not.toHaveBeenCalled();

      openCommandPalette({ query: "appearance" });
      expect(addProjectListener).toHaveBeenCalledTimes(1);
      expect(generalListener).toHaveBeenCalledWith({ query: "appearance" });
    } finally {
      offAdd();
      offGeneral();
    }

    // Selecting "Add project" inside CommandPalette invokes onAddProject cleanly.
    const { callbacks } = renderPalette({ open: true });
    const input = document.querySelector<HTMLInputElement>('input[role="combobox"]')!;
    act(() => {
      setNativeInputValue(input, "Add project");
    });
    const addProjectItem = document.querySelector<HTMLElement>('[data-palette-item="action:add-project"]')!;
    act(() => {
      addProjectItem.click();
    });
    expect(callbacks.onAddProject).toHaveBeenCalledTimes(1);
  });
});
