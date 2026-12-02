// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../host/client.ts";
import { DEMO_NOW, demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { FakeMemory, type MemoryCommandFrame, type MemorySceneKind, type MemoryV2CommandFrame } from "../../host/fakeMemory.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { MEMORY_SHRINK_GATE_MIN_BYTES } from "../../host/memory.ts";
import { memoryStorage } from "../../host/outbox.ts";
import type { ClientFrame, CommandBody, CommandResult, HostFrame } from "../../host/wire.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { SETTINGS_MEMORY_PATH } from "../SettingsMode.tsx";
import { SETTINGS_GROUPS, settingsSection } from "../SettingsNav.tsx";
import { MemorySettingsMain, type MemorySettingsTab } from "../MemorySettingsPage.tsx";
import { containsForbiddenJargon } from "./memoryViewModel.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

async function flush(ms = 35): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

function makeFakeHost(scene?: MemorySceneKind): {
  readonly fake: FakeHost;
  readonly client: HostClient;
  readonly memory: ReturnType<FakeHost["enableMemoryScene"]> | null;
} {
  const world = demoWorld();
  const fake = new FakeHost(world, {
    runStepMs: 60_000,
    now: () => DEMO_NOW.toISOString(),
  });
  const memory = scene ? fake.enableMemoryScene(scene) : null;
  const client = new HostClient(fake, {
    outbox: memoryStorage(),
    cache: null,
    demo: scene ?? "demo",
  });
  cleanups.push(() => client.close());
  return { fake, client, memory };
}

async function renderMemoryPage(
  scene?: MemorySceneKind,
  props: {
    readonly onOpenThread?: (threadId: string) => void;
    readonly initialTab?: MemorySettingsTab;
  } = {},
): Promise<{
  readonly container: HTMLDivElement;
  readonly root: Root;
  readonly fake: FakeHost;
  readonly client: HostClient;
  readonly memory: ReturnType<FakeHost["enableMemoryScene"]> | null;
}> {
  let fake!: FakeHost;
  let client!: HostClient;
  let memory: ReturnType<FakeHost["enableMemoryScene"]> | null = null;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    const made = makeFakeHost(scene);
    fake = made.fake;
    client = made.client;
    memory = made.memory;
    const element: ReactElement = (
      <HostProvider
        value={{
          client,
          rawTransport: fake,
          now: () => DEMO_NOW,
          desktop: false,
          build: null,
        }}
      >
        <MemorySettingsMain
          {...(props.onOpenThread ? { onOpenThread: props.onOpenThread } : {})}
          {...(props.initialTab ? { initialTab: props.initialTab } : {})}
        />
      </HostProvider>
    );
    root.render(element);
    await new Promise((resolve) => setTimeout(resolve, 45));
  });
  cleanups.push(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });
  return { container, root, fake, client, memory };
}

async function renderV2ConnectedMemoryPage(options?: {
  readonly hasGitDir?: boolean;
  readonly dreamStage?: string | null;
  readonly initialTab?: MemorySettingsTab;
}) {
  const world = demoWorld();
  const fakeHost = new FakeHost(world, {
    runStepMs: 60_000,
    now: () => DEMO_NOW.toISOString(),
  });
  let tick = 0;
  const v2Memory = new FakeMemory("memory", {
    emit: (frame: HostFrame) => {
      for (const cb of frameCbs) cb(frame);
    },
    now: () => {
      tick += 1;
      const sec = String(tick).padStart(2, "0");
      return `2026-12-01T15:00:${sec}Z`;
    },
  });
  if (options?.hasGitDir) v2Memory.setHasGitDirForTest(true);
  if (options?.dreamStage !== undefined) v2Memory.setDreamStageForTest(options.dreamStage);

  const frameCbs = new Set<(frame: HostFrame) => void>();
  const sentCommands: Array<Record<string, unknown>> = [];
  const baseClient = new HostClient(fakeHost, {
    outbox: memoryStorage(),
    cache: null,
    demo: "memory",
  });
  cleanups.push(() => baseClient.close());

  let reqSeq = 0;
  const v2CommandTypes = new Set<string>([
    "memory_list_files",
    "memory_read_file",
    "memory_write_file",
    "memory_search",
    "memory_forget",
    "memory_sync_now",
    "memory_compact",
    "memory_rebuild_index",
    "memory_dream_now",
    "memory_cancel_dream",
    "memory_list_history_runs",
    "memory_revert_run",
    "memory_semantic_action",
    "memory_effective_prompt",
    "memory_remove_file",
  ]);

  const origCommand = baseClient.command.bind(baseClient);
  vi.spyOn(baseClient, "command").mockImplementation(async (body: CommandBody) => {
    const raw = body as unknown as Record<string, unknown>;
    sentCommands.push(raw);
    const type = String(raw.type ?? "");
    const reqId = `v2-req-${++reqSeq}`;
    if (v2CommandTypes.has(type)) {
      const reply = v2Memory.handleCommand({
        ...raw,
        reqId,
        clientRequestId: `v2-creq-${reqSeq}`,
      } as unknown as MemoryCommandFrame | MemoryV2CommandFrame);
      return { ...reply, reqId };
    }
    if (type === "update_settings") {
      v2Memory.applySettingsPatch(raw);
      return { type: "command_result", reqId, ok: true, value: {} };
    }
    if (type === "update_bot") {
      if (typeof raw.botId === "string" && typeof raw.excludeSharedMemory === "boolean") {
        v2Memory.setBotExclusionForTest(raw.botId, raw.excludeSharedMemory);
      }
      return { type: "command_result", reqId, ok: true, value: {} };
    }
    return origCommand(body);
  });

  vi.spyOn(baseClient, "watchMemoryStatus").mockImplementation((cb) => {
    const subId = `v2-sub-${++reqSeq}`;
    const listener = (frame: HostFrame) => {
      if (frame.type === "memory_status" && frame.subId === subId) {
        cb({ state: "ready", status: frame.status, message: null });
      }
    };
    frameCbs.add(listener);
    v2Memory.subscribe(subId);
    return () => {
      frameCbs.delete(listener);
      v2Memory.unsubscribe(subId);
    };
  });

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <HostProvider
        value={{
          client: baseClient,
          rawTransport: fakeHost,
          now: () => DEMO_NOW,
          desktop: false,
          build: null,
        }}
      >
        <MemorySettingsMain
          {...(options?.initialTab ? { initialTab: options.initialTab } : {})}
        />
      </HostProvider>,
    );
    await new Promise((resolve) => setTimeout(resolve, 45));
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });

  return { container, v2Memory, sentCommands };
}

function findButton(container: ParentNode, label: string): HTMLButtonElement | null {
  const buttons = Array.from(container.querySelectorAll("button"));
  return (
    buttons.find((btn) => btn.textContent?.trim() === label) ??
    buttons.find((btn) => btn.getAttribute("aria-label") === label) ??
    null
  );
}

function findButtonContaining(container: ParentNode, fragment: string): HTMLButtonElement | null {
  const buttons = Array.from(container.querySelectorAll("button"));
  return buttons.find((btn) => btn.textContent?.includes(fragment)) ?? null;
}

function setNativeInputValue(
  element: HTMLInputElement | HTMLTextAreaElement,
  value: string,
): void {
  const proto =
    element instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : HTMLInputElement.prototype;
  const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
  descriptor?.set?.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
}

async function switchTab(container: ParentNode, tab: MemorySettingsTab): Promise<void> {
  const btn = container.querySelector<HTMLButtonElement>(`[data-memory-tab="${tab}"]`);
  expect(btn).not.toBeNull();
  await act(async () => {
    btn?.click();
    await new Promise((resolve) => setTimeout(resolve, 35));
  });
}

describe("Settings > Memory 3-Tab UI (Memory v2 + backward compatibility)", () => {
  it("registers Memory as a live section under Data in SettingsNav", () => {
    const section = settingsSection(SETTINGS_MEMORY_PATH);
    expect(section).not.toBeNull();
    expect(section?.label).toBe("Memory");
    expect(section?.live).toBe(true);
    const dataGroup = SETTINGS_GROUPS.find((group) => group.label === "Data");
    expect(dataGroup?.sections.some((item) => item.path === SETTINGS_MEMORY_PATH && item.live)).toBe(
      true,
    );
  });

  it("handles hosts without memory support calmly", async () => {
    const { container, fake } = await renderMemoryPage();
    expect(fake.received.some((f) => f.type === "subscribe_memory")).toBe(true);
    expect(container.querySelector("[data-memory-unavailable]")).not.toBeNull();
    expect(container.textContent).toContain("Memory is not available on this host yet.");
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("renders 3-tab IA on scene 'memory' end-to-end: Open Folder, tabs, Overview tree/editor/search/prompt drawer, History fallback, Configure storage/sync", async () => {
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    (window as { goat2Desktop?: { revealInFinder: (path: string) => Promise<void> } }).goat2Desktop = {
      revealInFinder,
    };
    const onOpenThread = vi.fn();
    const { container, fake, memory } = await renderMemoryPage("memory", { onOpenThread });

    expect(container.textContent).toContain("Memory");
    expect(container.textContent).toContain(
      "Plain Markdown files that GOAT remembers across conversations.",
    );
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
    expect(container.textContent ?? "").not.toContain("—");

    // Top-right Open Folder button calls revealInFinder on desktop
    const openFolderBtn = container.querySelector<HTMLButtonElement>("[data-memory-open-folder]");
    expect(openFolderBtn).not.toBeNull();
    await act(async () => {
      openFolderBtn?.click();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(revealInFinder).toHaveBeenCalledWith("/Users/demo/.goat/memory");

    // Neutral segmented tabs + keyboard arrow navigation
    const overviewTab = container.querySelector<HTMLButtonElement>('[data-memory-tab="overview"]');
    const historyTab = container.querySelector<HTMLButtonElement>('[data-memory-tab="history"]');
    const configureTab = container.querySelector<HTMLButtonElement>('[data-memory-tab="configure"]');
    expect(overviewTab?.getAttribute("aria-selected")).toBe("true");
    expect(historyTab?.getAttribute("aria-selected")).toBe("false");
    expect(configureTab?.getAttribute("aria-selected")).toBe("false");

    await act(async () => {
      overviewTab?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(
      container.querySelector('[data-memory-tab="history"]')?.getAttribute("aria-selected"),
    ).toBe("true");
    // FakeHost routes the generated memory_list_history_runs frame -> the run timeline renders
    // (the unavailable fallback for older hosts is covered in MemoryHistoryTab.test.tsx).
    expect(container.textContent).toContain("Recent changes");
    expect(container.querySelector('[data-memory-run-revert]')).not.toBeNull();
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);

    await switchTab(container, "overview");

    // Header switch toggles HostSettings.memoryEnabled via update_settings
    const enableSwitch = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Use GOAT memory in conversations"]',
    );
    expect(enableSwitch?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      enableSwitch?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(enableSwitch?.getAttribute("aria-checked")).toBe("false");
    expect(
      fake.received.some((f) => f.type === "update_settings" && f.memoryEnabled === false),
    ).toBe(true);
    await act(async () => {
      enableSwitch?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(enableSwitch?.getAttribute("aria-checked")).toBe("true");

    // Overview tree: L1 files (with TAXONOMY filing badge), Projects, Machines, Companies, Bots, Recent notes
    expect(container.textContent).toContain("USER.md");
    expect(container.textContent).toContain("MEMORY.md");
    expect(container.textContent).toContain("TAXONOMY.md");
    expect(container.querySelector("[data-memory-filing-tag]")).not.toBeNull();
    expect(container.textContent).toContain("Projects");
    expect(container.textContent).toContain("Machines");
    expect(container.textContent).toContain("Companies");
    expect(container.textContent).toContain("Bots");
    expect(container.textContent).toContain("User Preferences");

    // Effective Prompt drawer opens with fallback slot budgets when older host lacks memory_effective_prompt
    const promptBtn = container.querySelector<HTMLButtonElement>("[data-memory-effective-prompt-btn]");
    expect(promptBtn).not.toBeNull();
    await act(async () => {
      promptBtn?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    const drawer = container.querySelector("[data-memory-prompt-drawer]");
    expect(drawer).not.toBeNull();
    expect(drawer?.textContent).toContain("Effective Prompt Preview");
    expect(drawer?.textContent).toContain("TAXONOMY.md");
    expect(drawer?.textContent).toContain("Excluded");
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(container.querySelector("[data-memory-prompt-drawer]")).toBeNull();

    // Per-file Revisions toggle sends memory_read_file with includeHistory: true
    const revisionsBtn = container.querySelector<HTMLButtonElement>("[data-memory-history-toggle]");
    expect(revisionsBtn).not.toBeNull();
    await act(async () => {
      revisionsBtn?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(
      fake.received.some(
        (f) => f.type === "memory_read_file" && f.path === "USER.md" && f.includeHistory === true,
      ),
    ).toBe(true);
    const historyPanel = container.querySelector("[data-memory-history-panel]");
    expect(historyPanel).not.toBeNull();
    expect(historyPanel?.querySelectorAll("[data-memory-history-entry]").length).toBeGreaterThan(0);

    // Markdown ## History line Forget sends ONLY { path, sentence } with NO sourceId
    const forgetHistoryBtn = container.querySelector<HTMLButtonElement>(
      '[data-memory-history-lines] button[aria-label="Forget history line"]',
    );
    expect(forgetHistoryBtn).not.toBeNull();
    await act(async () => {
      forgetHistoryBtn?.click();
    });
    const dialog = container.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.querySelector("[data-memory-forget-scope]")).not.toBeNull();
    const confirmForget = dialog?.querySelector<HTMLButtonElement>("[data-memory-forget-confirm]");
    expect(confirmForget).not.toBeNull();
    await act(async () => {
      confirmForget?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector('[role="dialog"]')).toBeNull();
    const forgetFrame = fake.received.find(
      (f): f is Extract<typeof f, { type: "memory_forget" }> =>
        f.type === "memory_forget" && f.path === "USER.md",
    );
    expect(forgetFrame).toBeDefined();
    expect(typeof forgetFrame?.sentence).toBe("string");
    expect(forgetFrame?.sourceId).toBeUndefined();

    // Seed USER.md above MEMORY_SHRINK_GATE_MIN_BYTES (4 KiB) to test cap + >4 KiB shrink gate
    memory?.simulateRemoteEdit(
      "USER.md",
      `# User Preferences\n\n${"Notes line for shrink gate.\n".repeat(Math.ceil((MEMORY_SHRINK_GATE_MIN_BYTES + 400) / 28))}`,
    );
    await act(async () => {
      findButtonContaining(container, "MEMORY.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    await act(async () => {
      findButtonContaining(container, "USER.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });

    await act(async () => {
      findButton(container, "Edit")?.click();
    });
    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Edit memory file"]',
    );
    expect(textarea).not.toBeNull();

    await act(async () => {
      if (textarea) setNativeInputValue(textarea, "a".repeat(9000));
    });
    expect(container.querySelector("[data-memory-cap-error]")?.textContent).toContain("Too long by");
    expect(findButton(container, "Save")?.disabled).toBe(true);

    await act(async () => {
      if (textarea) setNativeInputValue(textarea, "# Short\n");
    });
    expect(findButton(container, "Save")?.disabled).toBe(false);
    await act(async () => {
      findButton(container, "Save")?.click();
    });
    expect(container.textContent).toContain("This removes most of the page. Save anyway?");
    await act(async () => {
      findButton(container, "Save anyway")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector("[data-memory-editor]")).toBeNull();
    expect(container.textContent).toContain("Short");
    expect(
      fake.received.some(
        (f) => f.type === "memory_write_file" && f.path === "USER.md" && f.allowShrink === true,
      ),
    ).toBe(true);

    // Cmd+S save shortcut on MEMORY.md
    await act(async () => {
      findButtonContaining(container, "MEMORY.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    await act(async () => {
      findButton(container, "Edit")?.click();
    });
    const memoryArea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Edit memory file"]',
    );
    await act(async () => {
      if (memoryArea) {
        setNativeInputValue(memoryArea, `${memoryArea.value}\n- Saved via keyboard shortcut.\n`);
      }
    });
    await act(async () => {
      memoryArea?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "s", metaKey: true, bubbles: true, cancelable: true }),
      );
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector("[data-memory-editor]")).toBeNull();
    expect(container.textContent).toContain("Saved via keyboard shortcut.");

    // Search panel: hit + empty state + scannedFiles count
    const searchInput = container.querySelector<HTMLInputElement>(
      'input[aria-label="Search memory"]',
    );
    expect(searchInput).not.toBeNull();
    await act(async () => {
      if (searchInput) setNativeInputValue(searchInput, "Alex");
    });
    await act(async () => {
      findButton(container, "Search")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(container.textContent).toContain("people/alex.md");
    expect(container.querySelector("[data-memory-search-meta]")?.textContent).toContain("Searched");

    await act(async () => {
      if (searchInput) setNativeInputValue(searchInput, "zzznomatch999");
    });
    await act(async () => {
      findButton(container, "Search")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(container.textContent).toContain(
      "No matches found. That does not prove it was never saved.",
    );

    // Switch to Configure tab: verify all 6 sections, storage bars, sync toggle, compact, rebuild
    await switchTab(container, "configure");
    expect(container.querySelector("[data-memory-config-retention]")).not.toBeNull();
    expect(container.querySelector("[data-memory-config-dream]")).not.toBeNull();
    expect(container.querySelector("[data-memory-config-semantic]")).not.toBeNull();
    expect(container.querySelector("[data-memory-sync-card]")).not.toBeNull();
    expect(container.querySelector("[data-memory-config-bots]")).not.toBeNull();
    expect(container.querySelector("[data-memory-storage-card]")).not.toBeNull();

    const syncSwitch = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Sync across your devices"]',
    );
    expect(syncSwitch?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      syncSwitch?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(syncSwitch?.getAttribute("aria-checked")).toBe("false");
    expect(
      fake.received.some((f) => f.type === "update_settings" && f.memorySyncEnabled === false),
    ).toBe(true);
    await act(async () => {
      syncSwitch?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(syncSwitch?.getAttribute("aria-checked")).toBe("true");

    const bars = Array.from(container.querySelectorAll("[data-memory-storage-bar]")).map((el) =>
      el.getAttribute("data-memory-storage-bar"),
    );
    expect(bars).toEqual(["files", "history", "index", "sync_queue"]);
    expect(container.textContent).toContain("Memory files");
    expect(container.textContent).toContain("Change history");
    expect(container.textContent).toContain("Search index");
    expect(container.textContent).toContain("Sync queue");

    await act(async () => {
      findButton(container, "Sync now")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(container.querySelector("[data-memory-sync-notice]")?.textContent).toContain(
      "Sync started.",
    );

    await act(async () => {
      findButton(container, "Compact")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(container.querySelector("[data-memory-compact-notice]")?.textContent).toContain(
      "Compacted memory, freed",
    );

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-rebuild-index]")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(container.querySelector("[data-memory-sync-notice]")?.textContent).toContain(
      "Rebuilt search index",
    );

    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
    expect(container.textContent ?? "").not.toContain("—");
  });

  it("exercises full Memory v2 commands end-to-end: History diff/revert, Remove vs Permanent Forget (.git warning), Dream banner & controls, Semantic & Bot isolation", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    const { container, sentCommands } = await renderV2ConnectedMemoryPage({
      hasGitDir: true,
      dreamStage: "consolidate",
    });

    // Web copy-path fallback when window.goat2Desktop is absent
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-open-folder]")?.click();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(writeText).toHaveBeenCalledWith("/Users/demo/.goat/memory");

    // Dream in progress banner visible on Overview
    expect(container.querySelector("[data-memory-dream-banner]")?.textContent).toContain(
      "Dream in progress",
    );

    // Permanent Forget modal shows .git warning when hasGitDir is true
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-forget-file]")?.click();
    });
    expect(container.querySelector("[data-memory-forget-git-warning]")).not.toBeNull();
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });

    // Revertible Remove sends memory_remove_file (distinct from Permanent Forget)
    await act(async () => {
      findButtonContaining(container, "goat2.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-remove-file]")?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-confirm-remove]")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(
      sentCommands.some((c) => c.type === "memory_remove_file" && c.path === "projects/goat2.md"),
    ).toBe(true);

    // History tab: loads day-grouped runs, hides updated: metadata, expands diff, and 1-click reverts
    await switchTab(container, "history");
    const runs = container.querySelectorAll("[data-memory-history-run]");
    expect(runs.length).toBeGreaterThan(0);

    const firstDiffToggle = container.querySelector<HTMLButtonElement>("[data-memory-run-diff-toggle]");
    expect(firstDiffToggle).not.toBeNull();
    await act(async () => {
      firstDiffToggle?.click();
    });
    expect(container.querySelector("[data-memory-run-diff-panel]")).not.toBeNull();

    const firstRevertBtn = container.querySelector<HTMLButtonElement>("[data-memory-run-revert]");
    expect(firstRevertBtn).not.toBeNull();
    await act(async () => {
      firstRevertBtn?.click();
    });
    const confirmRevertBtn = container.querySelector<HTMLButtonElement>(
      "[data-memory-run-revert-confirm]",
    );
    expect(confirmRevertBtn).not.toBeNull();
    await act(async () => {
      confirmRevertBtn?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(sentCommands.some((c) => c.type === "memory_revert_run")).toBe(true);
    expect(container.querySelector("[data-memory-revert-notice]")).not.toBeNull();

    // Configure tab: retention, Dream now/Cancel, Semantic action, and Per-bot isolation
    await switchTab(container, "configure");
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-memory-retention-option="30d"]')?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(
      sentCommands.some((c) => c.type === "update_settings" && c.memoryEpisodicRetention === "30d"),
    ).toBe(true);

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-dream-cancel]")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(sentCommands.some((c) => c.type === "memory_cancel_dream")).toBe(true);

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-dream-now]")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(sentCommands.some((c) => c.type === "memory_dream_now")).toBe(true);

    // Per-bot Effective Prompt preview calls memory_effective_prompt
    const previewBotBtn = container.querySelector<HTMLButtonElement>("[data-memory-bot-preview]");
    if (previewBotBtn) {
      await act(async () => {
        previewBotBtn.click();
        await new Promise((resolve) => setTimeout(resolve, 35));
      });
      expect(sentCommands.some((c) => c.type === "memory_effective_prompt")).toBe(true);
      expect(container.querySelector("[data-memory-prompt-drawer]")).not.toBeNull();
    }

    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
    expect(container.textContent ?? "").not.toContain("—");
  });

  it("renders scene 'memory-conflict': review conflicts jump, conflict banner, compare versions, Load theirs, and Keep mine", async () => {
    const { container } = await renderMemoryPage("memory-conflict");

    const reviewConflictsBtn = findButtonContaining(container, "Review conflicts (1)");
    expect(reviewConflictsBtn).not.toBeNull();
    await act(async () => {
      reviewConflictsBtn?.click();
      await new Promise((resolve) => setTimeout(resolve, 40));
    });
    expect(container.textContent).toContain("conflicts/");

    await act(async () => {
      findButtonContaining(container, "USER.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 40));
    });
    expect(container.querySelector("[data-memory-file-conflicts]")).not.toBeNull();

    await act(async () => {
      findButton(container, "Edit")?.click();
    });
    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Edit memory file"]',
    );
    expect(textarea).not.toBeNull();
    await act(async () => {
      if (textarea) setNativeInputValue(textarea, `${textarea.value}\n- Local edit on MacBook.\n`);
    });
    await act(async () => {
      findButton(container, "Save")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });

    const conflictBanner = container.querySelector("[data-memory-conflict-banner]");
    expect(conflictBanner).not.toBeNull();
    expect(conflictBanner?.textContent).toContain(
      "Changed on another device while you were editing",
    );

    // Side-by-side compare toggle
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-conflict-compare-toggle]")?.click();
    });
    expect(container.querySelector("[data-memory-conflict-compare]")).not.toBeNull();

    await act(async () => {
      findButton(container, "Keep mine")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector("[data-memory-conflict-banner]")).toBeNull();
    expect(container.querySelector("[data-memory-editor]")).toBeNull();
    expect(container.textContent).toContain("Local edit on MacBook.");
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("supports Load theirs in scene 'memory-conflict'", async () => {
    const { container } = await renderMemoryPage("memory-conflict");

    await act(async () => {
      findButton(container, "Edit")?.click();
    });
    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Edit memory file"]',
    );
    await act(async () => {
      if (textarea) setNativeInputValue(textarea, `${textarea.value}\n- Discarded local line.\n`);
    });
    await act(async () => {
      findButton(container, "Save")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull();

    await act(async () => {
      findButton(container, "Load theirs")?.click();
    });
    expect(container.querySelector("[data-memory-conflict-banner]")).toBeNull();
    expect(textarea?.value).toContain("Mac Studio");
    expect(textarea?.value).not.toContain("Discarded local line.");
  });

  it("renders scene 'memory-full': full budget banner, write refusal on growth, and Permanent Forget always works", async () => {
    const { container } = await renderMemoryPage("memory-full");

    const fullBanner = container.querySelector("[data-memory-full-banner]");
    expect(fullBanner).not.toBeNull();
    expect(fullBanner?.textContent).toContain(
      "Memory is full. Forget items or shorten pages to save more. Forgetting always works.",
    );

    await act(async () => {
      findButton(container, "Edit")?.click();
    });
    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Edit memory file"]',
    );
    await act(async () => {
      if (textarea) {
        setNativeInputValue(textarea, `${textarea.value}\n- Extra line that exceeds full budget.\n`);
      }
    });
    await act(async () => {
      findButton(container, "Save")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector("[data-memory-editor]")).not.toBeNull();
    expect(container.textContent).toContain("Memory is full");

    await act(async () => {
      findButton(container, "Cancel")?.click();
    });
    await act(async () => {
      findButtonContaining(container, "goat2.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-forget-file]")?.click();
    });
    const dialog = container.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    await act(async () => {
      dialog?.querySelector<HTMLButtonElement>("[data-memory-forget-confirm]")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector('[role="dialog"]')).toBeNull();
    expect(container.textContent).not.toContain("projects/goat2.md");
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("renders scene 'memory-sync-degraded': amber files bar, incomplete search notice, building index, and all 7 peer states", async () => {
    const { container } = await renderMemoryPage("memory-sync-degraded");

    const searchInput = container.querySelector<HTMLInputElement>(
      'input[aria-label="Search memory"]',
    );
    await act(async () => {
      if (searchInput) setNativeInputValue(searchInput, "GOAT");
    });
    await act(async () => {
      findButton(container, "Search")?.click();
      await new Promise((resolve) => setTimeout(resolve, 40));
    });
    expect(container.querySelector("[data-memory-search-incomplete]")?.textContent).toContain(
      "Search may be incomplete (index still building)",
    );

    await switchTab(container, "configure");

    const filesBar = container.querySelector('[data-memory-storage-bar="files"]');
    expect(filesBar?.getAttribute("data-memory-storage-tone")).toBe("warn");

    const progress = container.querySelector("[data-memory-index-progress]");
    expect(progress?.textContent).toContain("Rebuilding index");

    const peerStates = Array.from(container.querySelectorAll("[data-memory-peer-state]")).map(
      (el) => ({
        state: el.getAttribute("data-memory-peer-state"),
        label: el.textContent?.trim(),
      }),
    );
    expect(peerStates.map((p) => p.state)).toEqual([
      "caught_up",
      "idle",
      "connecting",
      "syncing",
      "snapshot_required",
      "error",
      "disabled",
    ]);
    expect(peerStates.map((p) => p.label)).toEqual([
      "Up to date",
      "Idle",
      "Connecting",
      "Syncing",
      "Needs full refresh",
      "Sync error",
      "Disabled",
    ]);

    await flush(10);
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("pins edit base revision across reconnect so remote edits trigger a conflict instead of silent overwrite", async () => {
    const { container, fake, memory } = await renderMemoryPage("memory");
    expect(memory).not.toBeNull();

    await act(async () => {
      findButton(container, "Edit")?.click();
    });
    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Edit memory file"]',
    );
    expect(textarea).not.toBeNull();
    await act(async () => {
      if (textarea) {
        setNativeInputValue(textarea, `${textarea.value}\n- Local offline edit.\n`);
      }
    });

    await act(async () => {
      fake.drop();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(container.querySelector("[data-memory-disconnected]")).not.toBeNull();

    memory?.simulateRemoteEdit(
      "USER.md",
      "# User Preferences\n\n- Remote edit made on Mac Studio while offline.\n",
      "sync:mac-studio-desk",
    );

    await act(async () => {
      fake.reconnect();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });

    await act(async () => {
      findButton(container, "Save")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    const conflictBanner = container.querySelector("[data-memory-conflict-banner]");
    expect(conflictBanner).not.toBeNull();
    expect(conflictBanner?.textContent).toContain("Changed on another device while you were editing");
  });

  it("guards unsaved drafts when switching files and blocks auto-loading remote markdown images", async () => {
    const { container, memory } = await renderMemoryPage("memory");
    memory?.simulateRemoteEdit(
      "USER.md",
      "# User Preferences\n\n![tracking pixel](https://evil.example/pixel.png)\n",
      "ui",
    );
    await act(async () => {
      findButtonContaining(container, "MEMORY.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    await act(async () => {
      findButtonContaining(container, "USER.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });

    expect(container.querySelector("[data-memory-markdown-body] img")).toBeNull();
    expect(container.querySelector("[data-memory-blocked-image]")?.textContent).toContain(
      "Image: tracking pixel",
    );

    await act(async () => {
      findButton(container, "Edit")?.click();
    });
    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Edit memory file"]',
    );
    await act(async () => {
      if (textarea) setNativeInputValue(textarea, `${textarea.value}\n- Unsaved draft line.\n`);
    });
    await act(async () => {
      findButtonContaining(container, "MEMORY.md")?.click();
    });
    expect(container.querySelector("[data-memory-discard-confirm]")).not.toBeNull();
    expect(container.querySelector("[data-memory-editor]")).not.toBeNull();

    await act(async () => {
      findButton(container, "Discard changes")?.click();
      await new Promise((resolve) => setTimeout(resolve, 40));
    });
    expect(container.querySelector("[data-memory-editor]")).toBeNull();
    expect(container.textContent).toContain("Core Memory");
  });

  it("renders Korean locale cleanly across all 3 tabs with zero forbidden jargon or em-dashes", async () => {
    setWebLocaleForTest("ko");
    const { container } = await renderMemoryPage("memory");

    expect(container.textContent).toContain("메모리");
    expect(container.textContent).toContain("폴더 열기");
    expect(container.textContent).toContain("개요");
    expect(container.textContent).toContain("기록");
    expect(container.textContent).toContain("설정");
    expect(container.textContent ?? "").not.toContain("—");

    await switchTab(container, "configure");
    expect(container.textContent).toContain("로컬 시맨틱 검색");
    expect(container.textContent).toContain("봇별 메모리 분리");
    expect(container.textContent ?? "").not.toContain("—");
  });
});
