// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MEMORY_SHRINK_GATE_MIN_BYTES } from "../../host/memory.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { SETTINGS_MEMORY_PATH, SETTINGS_MEMORY_STORAGE_PATH } from "../SettingsMode.tsx";
import { HostProvider } from "../../host/HostProvider.tsx";
import { MemorySettingsMain } from "../MemorySettingsPage.tsx";
import { SETTINGS_GROUPS, settingsSection } from "../SettingsNav.tsx";
import { containsForbiddenJargon } from "./memoryViewModel.ts";
import {
  cleanups,
  findButton,
  findButtonContaining,
  getEditorMarkdown,
  openEditor,
  openProjects,
  renderMemoryPage,
  renderV2ConnectedMemoryPage,
  setEditorMarkdown,
  setNativeInputValue,
  switchTab,
  waitForCondition,
} from "./__tests__/memoryPageTestHarness.tsx";
// MemoryOverviewTab lazy-loads MemoryEditor (TipTap + ProseMirror); preloading keeps cold import latency out of individual test budgets (#6777).
import "./MemoryEditor.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 30_000 });

afterEach(() => {
  try {
    for (const cleanup of cleanups.splice(0)) {
      try {
        cleanup();
      } catch {
        // Isolate cleanup errors so one timed-out or failed test never poisons subsequent tests (#6777).
      }
    }
  } finally {
    localStorage.removeItem("goat2.memory.folders.v1.local");
    setWebLocaleForTest(null);
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    document.body.innerHTML = "";
    vi.restoreAllMocks();
  }
});

describe("Settings > Memory UI (Memory v2 + backward compatibility)", () => {
  it("registers Memory & Storage as a live section under Workspace in SettingsNav", () => {
    const section = settingsSection(SETTINGS_MEMORY_PATH);
    expect(section).not.toBeNull();
    expect(section?.label).toBe("Memory & Storage");
    expect(section?.path).toBe(SETTINGS_MEMORY_STORAGE_PATH);
    expect(section?.live).toBe(true);
    const workspaceGroup = SETTINGS_GROUPS.find((group) => group.label === "Workspace");
    expect(
      workspaceGroup?.sections.some(
        (item) => item.path === SETTINGS_MEMORY_STORAGE_PATH && item.live,
      ),
    ).toBe(true);
  });

  it("handles hosts without memory support calmly", async () => {
    const { container, fake } = await renderMemoryPage();
    expect(fake.received.some((f) => f.type === "subscribe_memory")).toBe(true);
    expect(container.querySelector("[data-memory-unavailable]")).not.toBeNull();
    expect(container.textContent).toContain("Memory couldn't be loaded from this host. If it runs an older GOAT, update it to use Memory.");
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("reloads the file tree when a refreshed memory status arrives", async () => {
    let now = "2026-12-12T20:00:00Z";
    const { container, fake, memory } = await renderMemoryPage("memory", { now: () => now });
    expect(memory).not.toBeNull();
    expect(container.textContent).not.toContain("External Added");
    const listCallsBefore = fake.received.filter((frame) => frame.type === "memory_list_files").length;

    now = "2026-12-12T20:00:01Z";
    await act(async () => {
      memory?.handleCommand({
        type: "memory_write_file",
        reqId: "external-memory-write",
        clientRequestId: "external-memory-write",
        path: "projects/external-added.md",
        content: "# External Added\n\nCreated outside the open settings page.\n",
      });
    });
    await waitForCondition(() => {
      expect(fake.received.filter((frame) => frame.type === "memory_list_files").length).toBeGreaterThan(listCallsBefore);
    });

    expect(container.textContent).not.toContain("External Added");
    openProjects(container);
    await waitForCondition(() => {
      expect(container.textContent).toContain("External Added");
    });
  });

  it("reloads the selected file when a refreshed memory status arrives", async () => {
    let now = "2026-12-12T20:10:00Z";
    const { container, fake, memory } = await renderMemoryPage("memory", { now: () => now });
    expect(memory).not.toBeNull();
    expect(container.textContent).not.toContain("External update visible probe");
    const readCallsBefore = fake.received.filter((frame) => frame.type === "memory_read_file").length;

    now = "2026-12-12T20:10:01Z";
    await act(async () => {
      memory?.handleCommand({
        type: "memory_write_file",
        reqId: "external-memory-update",
        clientRequestId: "external-memory-update",
        path: "USER.md",
        content: "# User Preferences\n\nExternal update visible probe.\n",
      });
    });
    await waitForCondition(() => {
      expect(fake.received.filter((frame) => frame.type === "memory_read_file").length).toBeGreaterThan(readCallsBefore);
      expect(container.textContent).toContain("External update visible probe");
    });
  });

  it("keeps a search-opened file outside the browse filter across host refreshes", async () => {
    let now = "2026-12-12T20:20:00Z";
    const { container, fake, memory } = await renderMemoryPage("memory", { now: () => now });
    const scopeTrigger = container.querySelector<HTMLElement>('[aria-label="Files to browse"]');
    expect(scopeTrigger).not.toBeNull();
    await act(async () => {
      scopeTrigger?.click();
    });
    let sharedOption: HTMLElement | undefined;
    await waitForCondition(() => {
      sharedOption = Array.from(document.body.querySelectorAll<HTMLElement>('[role="option"]')).find(
        (option) => option.textContent?.trim() === "Shared",
      );
      expect(sharedOption).toBeDefined();
    });
    await act(async () => {
      sharedOption?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector('[data-memory-file-item="bots/main/MEMORY.md"]')).toBeNull();
    });

    const searchInput = container.querySelector<HTMLInputElement>('input[aria-label="Search memory"]');
    expect(searchInput).not.toBeNull();
    await act(async () => {
      if (searchInput) setNativeInputValue(searchInput, "status summaries");
    });
    await act(async () => {
      findButton(container, "Search")?.click();
    });
    let hit: HTMLElement | null = null;
    await waitForCondition(() => {
      hit = container.querySelector<HTMLElement>('[data-memory-search-hit="bots/main/MEMORY.md"]');
      expect(hit).not.toBeNull();
    });
    await act(async () => {
      hit?.click();
    });
    await waitForCondition(() => {
      expect(container.textContent).toContain("Main Bot Memory");
    });

    const listCallsBefore = fake.received.filter((frame) => frame.type === "memory_list_files").length;
    now = "2026-12-12T20:20:01Z";
    await act(async () => {
      memory?.handleCommand({
        type: "memory_write_file",
        reqId: "external-refresh-while-filtered",
        clientRequestId: "external-refresh-while-filtered",
        path: "projects/refresh-trigger.md",
        content: "# Refresh Trigger\n\nExternal refresh trigger.\n",
      });
    });
    await waitForCondition(() => {
      expect(fake.received.filter((frame) => frame.type === "memory_list_files").length).toBeGreaterThan(listCallsBefore);
    });

    expect(container.textContent).toContain("bots/main/MEMORY.md");
    expect(container.textContent).toContain("Main Bot Memory");
  });

  it("moves the open file into a newly chosen browse scope", async () => {
    const { container } = await renderMemoryPage("memory");
    expect(container.textContent).toContain("User Preferences");
    const scopeTrigger = container.querySelector<HTMLElement>('[aria-label="Files to browse"]');
    await act(async () => {
      scopeTrigger?.click();
    });
    let botOption: HTMLElement | undefined;
    await waitForCondition(() => {
      botOption = Array.from(document.body.querySelectorAll<HTMLElement>('[role="option"]')).find(
        (option) => option.textContent?.trim() === "Bot: GOAT",
      );
      expect(botOption).toBeDefined();
    });
    await act(async () => {
      botOption?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector('[data-memory-file-item="USER.md"]')).toBeNull();
      expect(container.textContent).toContain("bots/main/MEMORY.md");
      expect(container.textContent).toContain("Main Bot Memory");
    });
  });

  it("renders the page and its two views on scene 'memory' end-to-end: Open Folder, Overview tree/editor/search/prompt drawer, History fallback, Configure storage/sync", async () => {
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
    });
    await waitForCondition(() => {
      expect(revealInFinder).toHaveBeenCalledWith("/Users/demo/.goat/memory");
    });

    // One row of tabs only (Memory, Storage, Archived threads, outside this page): the page is the overview, and
    // History and Configure are buttons in the title row.
    expect(container.querySelector('[role="tablist"], [role="tab"]')).toBeNull();
    const historyButton = container.querySelector<HTMLButtonElement>('[data-memory-tab="history"]');
    const configureButton = container.querySelector<HTMLButtonElement>('[data-memory-tab="configure"]');
    expect(historyButton?.closest("header")?.querySelector("h1")?.textContent).toBe("Memory");
    expect(configureButton?.closest("header")).toBe(historyButton?.closest("header"));
    expect(container.querySelector('[data-memory-panel="overview"]')).not.toBeNull();
    expect(container.querySelector('[data-settings-subpage-back="memory"]')).toBeNull();
    expect(historyButton?.getAttribute("aria-current")).toBeNull();

    await switchTab(container, "history");
    await waitForCondition(() => {
      expect(container.textContent).toContain("Recent changes");
      expect(container.querySelector('[data-memory-run-revert]')).not.toBeNull();
    });
    expect(historyButton?.getAttribute("aria-current")).toBe("page");
    expect(configureButton?.getAttribute("aria-current")).toBeNull();
    const historyPanel = container.querySelector('[data-memory-panel="history"]');
    expect(historyPanel?.getAttribute("aria-labelledby")).toBe(historyButton?.id);
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);

    // Back names the page it returns to and leaves the focus on the button that opened the view.
    const back = container.querySelector<HTMLButtonElement>('[data-settings-subpage-back="memory"]');
    expect(back?.textContent).toBe("Back to Memory");
    back?.focus();
    await switchTab(container, "overview");
    expect(document.activeElement).toBe(historyButton);
    expect(container.querySelector('[data-settings-subpage-back="memory"]')).toBeNull();

    // Header switch toggles HostSettings.memoryEnabled via update_settings
    const enableSwitch = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Use memory in conversations"]',
    );
    expect(enableSwitch?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      enableSwitch?.click();
    });
    await waitForCondition(() => {
      expect(enableSwitch?.getAttribute("aria-checked")).toBe("false");
      expect(
        fake.received.some((f) => f.type === "update_settings" && f.memoryEnabled === false),
      ).toBe(true);
    });
    await act(async () => {
      enableSwitch?.click();
    });
    await waitForCondition(() => {
      expect(enableSwitch?.getAttribute("aria-checked")).toBe("true");
    });

    // Overview tree: L1 files (with TAXONOMY filing badge), Work & Projects, Machines, People & Orgs
    // (Memory v3 files legacy companies/ and people/ there), Bots, Recent notes
    expect(container.textContent).toContain("USER.md");
    expect(container.textContent).toContain("MEMORY.md");
    expect(container.textContent).toContain("TAXONOMY.md");
    expect(container.querySelector("[data-memory-filing-tag]")).not.toBeNull();
    expect(container.textContent).toContain("Projects");
    expect(container.textContent).toContain("Machines");
    expect(container.textContent).toContain("People & Orgs");
    expect(container.textContent).toContain("Bots");
    expect(container.textContent).toContain("User Preferences");

    // Effective Prompt drawer opens with fallback slot budgets when older host lacks memory_effective_prompt
    const promptBtn = container.querySelector<HTMLButtonElement>("[data-memory-effective-prompt-btn]");
    expect(promptBtn).not.toBeNull();
    await act(async () => {
      promptBtn?.click();
    });
    let drawer: Element | null = null;
    await waitForCondition(() => {
      drawer = container.querySelector("[data-memory-prompt-drawer]");
      expect(drawer).not.toBeNull();
      expect(drawer?.textContent).toContain("Effective Prompt Preview");
    });
    expect(drawer!.textContent).toContain("Taxonomy");
    expect(drawer!.textContent).toContain("Excluded");
    expect(drawer!.textContent).not.toContain("TAXONOMY.md");
    const metaToggle = drawer!.querySelector<HTMLButtonElement>("[data-memory-prompt-meta-toggle]");
    expect(metaToggle).not.toBeNull();
    await act(async () => { metaToggle?.click(); });
    expect(drawer!.textContent).toContain("TAXONOMY.md");
    await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
    expect(container.querySelector("[data-memory-prompt-drawer]")).toBeNull();

    // Per-file Revisions toggle sends memory_read_file with includeHistory: true
    const revisionsBtn = container.querySelector<HTMLButtonElement>("[data-memory-history-toggle]");
    expect(revisionsBtn).not.toBeNull();
    await act(async () => {
      revisionsBtn?.click();
    });
    await waitForCondition(() => {
      expect(
        fake.received.some(
          (f) => f.type === "memory_read_file" && f.path === "USER.md" && f.includeHistory === true,
        ),
      ).toBe(true);
      const historyPanel = container.querySelector("[data-memory-history-panel]");
      expect(historyPanel).not.toBeNull();
      expect(historyPanel?.querySelectorAll("[data-memory-history-entry]").length).toBeGreaterThan(0);
    });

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
    });
    await waitForCondition(() => {
      expect(container.querySelector('[role="dialog"]')).toBeNull();
    });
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
    });
    await waitForCondition(() => {
      expect(container.textContent).toContain("Core Memory");
    });
    await act(async () => {
      findButtonContaining(container, "USER.md")?.click();
    });
    await waitForCondition(() => {
      expect(container.textContent).toContain("Notes line for shrink gate.");
    });

    await openEditor(container);
    expect(container.querySelector("textarea")).toBeNull();

    await act(async () => {
      setEditorMarkdown(container, "a".repeat(9000));
    });
    expect(container.querySelector("[data-memory-cap-error]")?.textContent).toContain("Too long by");
    expect(findButton(container, "Done")?.disabled).toBe(true);

    await act(async () => {
      setEditorMarkdown(container, "# Short\n");
    });
    expect(findButton(container, "Done")?.disabled).toBe(false);
    await act(async () => {
      findButton(container, "Done")?.click();
    });
    expect(container.textContent).toContain("This removes most of the page. Save anyway?");
    await act(async () => {
      findButton(container, "Save anyway")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-editor]")).toBeNull();
      expect(container.textContent).toContain("Short");
    });
    expect(
      fake.received.some(
        (f) => f.type === "memory_write_file" && f.path === "USER.md" && f.allowShrink === true,
      ),
    ).toBe(true);

    // Cmd+S save shortcut on MEMORY.md
    await act(async () => {
      findButtonContaining(container, "MEMORY.md")?.click();
    });
    await waitForCondition(() => {
      expect(container.textContent).toContain("Core Memory");
    });
    await openEditor(container);
    await act(async () => {
      setEditorMarkdown(container, `${getEditorMarkdown(container)}\n- Saved via keyboard shortcut.\n`);
    });
    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "s", metaKey: true, bubbles: true, cancelable: true }),
      );
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-editor]")).toBeNull();
      expect(container.textContent).toContain("Saved via keyboard shortcut.");
    });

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
    });
    await waitForCondition(() => {
      expect(container.textContent).toContain("people/alex.md");
      expect(container.querySelector("[data-memory-search-meta]")?.textContent).toContain("Searched");
    });

    await act(async () => {
      if (searchInput) setNativeInputValue(searchInput, "zzznomatch999");
    });
    await act(async () => {
      findButton(container, "Search")?.click();
    });
    await waitForCondition(() => {
      expect(container.textContent).toContain(
        "No matches found. That does not prove it was never saved.",
      );
    });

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
    });
    await waitForCondition(() => {
      expect(syncSwitch?.getAttribute("aria-checked")).toBe("false");
      expect(
        fake.received.some((f) => f.type === "update_settings" && f.memorySyncEnabled === false),
      ).toBe(true);
    });
    await act(async () => {
      syncSwitch?.click();
    });
    await waitForCondition(() => {
      expect(syncSwitch?.getAttribute("aria-checked")).toBe("true");
    });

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
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-sync-notice]")?.textContent).toContain(
        "Sync started.",
      );
    });

    await act(async () => {
      findButton(container, "Compact")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-compact-notice]")?.textContent).toContain(
        "Compacted memory, freed",
      );
    });

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-rebuild-index]")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-sync-notice]")?.textContent).toContain(
        "Rebuilt search index",
      );
    });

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
    });
    await waitForCondition(() => {
      expect(writeText).toHaveBeenCalledWith("/Users/demo/.goat/memory");
    });

    // Dreaming in progress banner visible on Overview
    expect(container.querySelector("[data-memory-dream-banner]")?.textContent).toContain(
      "Dreaming in progress",
    );

    // Permanent Forget modal shows .git warning when hasGitDir is true
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-forget-file]")?.click();
    });
    expect(container.querySelector("[data-memory-forget-git-warning]")).not.toBeNull();
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });

    openProjects(container);
    // Revertible Remove sends memory_remove_file (distinct from Permanent Forget)
    await act(async () => {
      findButtonContaining(container, "goat2.md")?.click();
    });
    await waitForCondition(() => {
      expect(
        sentCommands.some((c) => c.type === "memory_read_file" && c.path === "projects/goat2.md"),
      ).toBe(true);
      expect(container.querySelector("[data-memory-remove-file]")).not.toBeNull();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-remove-file]")?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-confirm-remove]")?.click();
    });
    await waitForCondition(() => {
      expect(
        sentCommands.some((c) => c.type === "memory_remove_file" && c.path === "projects/goat2.md"),
      ).toBe(true);
    });

    // History tab: loads day-grouped runs, hides updated: metadata, expands diff, and 1-click reverts
    await switchTab(container, "history");
    await waitForCondition(() => {
      expect(container.querySelectorAll("[data-memory-history-run]").length).toBeGreaterThan(0);
    });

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
    });
    await waitForCondition(() => {
      expect(sentCommands.some((c) => c.type === "memory_revert_run")).toBe(true);
      expect(container.querySelector("[data-memory-revert-notice]")).not.toBeNull();
    });

    // Configure tab: retention, Dream now/Cancel, Semantic action, and Per-bot isolation
    await switchTab(container, "configure");
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-memory-retention-option="30d"]')?.click();
    });
    await waitForCondition(() => {
      expect(
        sentCommands.some((c) => c.type === "update_settings" && c.memoryEpisodicRetention === "30d"),
      ).toBe(true);
    });

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-dream-cancel]")?.click();
    });
    await waitForCondition(() => {
      expect(sentCommands.some((c) => c.type === "memory_cancel_dream")).toBe(true);
    });

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-dream-now]")?.click();
    });
    await waitForCondition(() => {
      expect(sentCommands.some((c) => c.type === "memory_dream_now")).toBe(true);
    });

    // Per-bot Effective Prompt preview calls memory_effective_prompt
    const previewBotBtn = container.querySelector<HTMLButtonElement>("[data-memory-bot-preview]");
    if (previewBotBtn) {
      await act(async () => {
        previewBotBtn.click();
      });
      await waitForCondition(() => {
        expect(sentCommands.some((c) => c.type === "memory_effective_prompt")).toBe(true);
        expect(container.querySelector("[data-memory-prompt-drawer]")).not.toBeNull();
      });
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
    });
    await waitForCondition(() => {
      expect(container.textContent).toContain("conflicts/");
    });

    await act(async () => {
      findButtonContaining(container, "USER.md")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-file-conflicts]")).not.toBeNull();
    });

    await openEditor(container);
    await act(async () => {
      setEditorMarkdown(container, `${getEditorMarkdown(container)}\n- Local edit on MacBook.\n`);
    });
    await act(async () => {
      findButton(container, "Done")?.click();
    });

    let conflictBanner: Element | null = null;
    await waitForCondition(() => {
      conflictBanner = container.querySelector("[data-memory-conflict-banner]");
      expect(conflictBanner).not.toBeNull();
    });
    expect(conflictBanner!.textContent).toContain(
      "Changed on another device while you were editing",
    );

    // Side-by-side compare toggle
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-conflict-compare-toggle]")?.click();
    });
    expect(container.querySelector("[data-memory-conflict-compare]")).not.toBeNull();

    await act(async () => {
      findButton(container, "Keep mine")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-conflict-banner]")).toBeNull();
      expect(container.querySelector("[data-memory-editor]")).toBeNull();
      expect(container.textContent).toContain("Local edit on MacBook.");
    });
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("supports Load theirs in scene 'memory-conflict'", async () => {
    const { container } = await renderMemoryPage("memory-conflict");

    await openEditor(container);
    await act(async () => {
      setEditorMarkdown(container, `${getEditorMarkdown(container)}\n- Discarded local line.\n`);
    });
    await act(async () => {
      findButton(container, "Done")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull();
    });

    await act(async () => {
      findButton(container, "Load theirs")?.click();
    });
    expect(container.querySelector("[data-memory-conflict-banner]")).toBeNull();
    expect(getEditorMarkdown(container)).toContain("Mac Studio");
    expect(getEditorMarkdown(container)).not.toContain("Discarded local line.");
  });

  it("renders scene 'memory-full': full budget banner, write refusal on growth, and Permanent Forget always works", async () => {
    const { container } = await renderMemoryPage("memory-full");

    const fullBanner = container.querySelector("[data-memory-full-banner]");
    expect(fullBanner).not.toBeNull();
    expect(fullBanner?.textContent).toContain(
      "Memory is full. Forget items or shorten pages to save more. Forgetting always works.",
    );

    await openEditor(container);
    await act(async () => {
      setEditorMarkdown(
        container,
        `${getEditorMarkdown(container)}\n- Extra line that exceeds full budget.\n`,
      );
    });
    await act(async () => {
      findButton(container, "Done")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-editor]")).not.toBeNull();
      expect(container.textContent).toContain("Memory is full");
    });

    await act(async () => {
      findButton(container, "Cancel")?.click();
    });
    await act(async () => {
      findButtonContaining(container, "goat2.md")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-forget-file]")).not.toBeNull();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-forget-file]")?.click();
    });
    const dialog = container.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    await act(async () => {
      dialog?.querySelector<HTMLButtonElement>("[data-memory-forget-confirm]")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector('[role="dialog"]')).toBeNull();
      expect(container.textContent).not.toContain("projects/goat2.md");
    });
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
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-search-incomplete]")?.textContent).toContain(
        "Search may be incomplete (index still building)",
      );
    });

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

    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("pins edit base revision across reconnect so remote edits trigger a conflict instead of silent overwrite", async () => {
    const { container, fake, memory } = await renderMemoryPage("memory");
    expect(memory).not.toBeNull();

    await openEditor(container);
    await act(async () => {
      setEditorMarkdown(container, `${getEditorMarkdown(container)}\n- Local offline edit.\n`);
    });

    await act(async () => {
      fake.drop();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-disconnected]")).not.toBeNull();
    });

    memory?.simulateRemoteEdit(
      "USER.md",
      "# User Preferences\n\n- Remote edit made on Mac Studio while offline.\n",
      "sync:mac-studio-desk",
    );

    await act(async () => {
      fake.reconnect();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-disconnected]")).toBeNull();
    });

    await act(async () => {
      findButton(container, "Done")?.click();
    });
    await waitForCondition(() => {
      const conflictBanner = container.querySelector("[data-memory-conflict-banner]");
      expect(conflictBanner).not.toBeNull();
      expect(conflictBanner?.textContent).toContain("Changed on another device while you were editing");
    });
  });

  it("keeps an unsaved edit with its file when switching files and blocks auto-loading remote markdown images", async () => {
    const { container, memory } = await renderMemoryPage("memory");
    memory?.simulateRemoteEdit(
      "USER.md",
      "# User Preferences\n\n![tracking pixel](https://evil.example/pixel.png)\n",
      "ui",
    );
    await act(async () => {
      findButtonContaining(container, "MEMORY.md")?.click();
    });
    await waitForCondition(() => {
      expect(container.textContent).toContain("Core Memory");
    });
    await act(async () => {
      findButtonContaining(container, "USER.md")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-blocked-image]")?.textContent).toContain(
        "Image: tracking pixel",
      );
    });

    expect(container.querySelector("[data-memory-markdown-body] img")).toBeNull();

    await openEditor(container);
    await act(async () => {
      setEditorMarkdown(container, `${getEditorMarkdown(container)}\n- Unsaved draft line.\n`);
    });
    await act(async () => {
      findButtonContaining(container, "MEMORY.md")?.click();
    });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-editor]")).toBeNull();
      expect(container.textContent).toContain("Core Memory");
    });
    // The edit waits with its file, so nothing had to be asked.
    await act(async () => {
      findButtonContaining(container, "USER.md")?.click();
    });
    await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Unsaved draft line."));
    await act(async () => {
      findButton(container, "Cancel")?.click();
    });
    await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
    expect(container.textContent).not.toContain("Unsaved draft line.");
  });

  it("keeps an unsaved edit over another view and another page, and saves it against the revision it began with", async () => {
    const { container, root, fake, client, memory } = await renderMemoryPage("memory");
    await act(async () => { findButtonContaining(container, "USER.md")?.click(); });
    await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
    await openEditor(container);
    await act(async () => { setEditorMarkdown(container, getEditorMarkdown(container) + "\n- Half a line\n"); });
    await switchTab(container, "configure");
    await switchTab(container, "overview");
    await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Half a line"));

    const page = (node: ReactNode) => act(async () => {
      root.render(createElement(HostProvider, { value: { client, rawTransport: fake, now: () => new Date(), desktop: false, build: null }, children: node }));
    });
    await page(createElement("p", null, "Usage"));
    expect(container.textContent).toBe("Usage");
    memory?.simulateRemoteEdit("USER.md", "# User Preferences\n\n- From another device\n", "ui");
    await page(createElement(MemorySettingsMain));
    await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Half a line"));
    await act(async () => { findButton(container, "Done")?.click(); });
    await waitForCondition(() => expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull());
    await act(async () => { findButton(container, "Keep mine")?.click(); });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-editor]")).toBeNull();
      expect(container.textContent).toContain("Half a line");
    });
    await page(createElement("p", null, "Usage"));
    await page(createElement(MemorySettingsMain));
    await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
    expect(container.querySelector("[data-memory-editor]")).toBeNull();
  });

  /** Holds what the page sends of one kind until it is let go. */
  const holdFrames = (fake: { send(frame: never): void }, type: string) => {
    const held: Array<() => void> = [];
    const send = fake.send.bind(fake) as (frame: { type: string; path?: string }) => void;
    let holding = true;
    vi.spyOn(fake as { send(frame: { type: string }): void }, "send").mockImplementation((frame) => {
      if (holding && frame.type === type) held.push(() => send(frame)); else send(frame);
    });
    return async () => { holding = false; await act(async () => { for (const go of held.splice(0)) go(); }); };
  };
  const openFile = async (container: HTMLElement, name: string) => { await act(async () => { findButtonContaining(container, name)?.click(); }); };
  const twoEdits = async () => {
    const page = await renderMemoryPage("memory");
    const { container } = page;
    for (const [file, line] of [["MEMORY.md", "Mine for MEMORY"], ["USER.md", "Mine for USER"]] as const) {
      await openFile(container, file);
      await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
      await openEditor(container);
      await act(async () => { setEditorMarkdown(container, getEditorMarkdown(container) + "\n- " + line + "\n"); });
    }
    return page;
  };

  it("shows a late conflict only on the file it is about", async () => {
    const { container, fake, memory } = await twoEdits();
    memory?.simulateRemoteEdit("USER.md", "# User Preferences\n\n- From another device\n", "ui");
    const answer = holdFrames(fake as never, "memory_write_file");
    await act(async () => { findButton(container, "Done")?.click(); });
    await openFile(container, "MEMORY.md");
    await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for MEMORY"));
    await answer();
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
    expect(container.querySelector("[data-memory-conflict-banner]")).toBeNull();
    expect(getEditorMarkdown(container)).toContain("Mine for MEMORY");
    // The other file still has its edit, and says there what happened.
    await openFile(container, "USER.md");
    await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for USER"));
    await act(async () => { findButton(container, "Done")?.click(); });
    await waitForCondition(() => expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull());
  });

  it("never takes the text of one file into the edit of another one that is still being read", async () => {
    const { container, fake } = await twoEdits();
    const read = holdFrames(fake as never, "memory_read_file");
    // USER.md is open. MEMORY.md is chosen and not read yet, but its edit is here already.
    await openFile(container, "MEMORY.md");
    if (container.querySelector("[data-memory-editor]")) {
      await act(async () => { setEditorMarkdown(container, getEditorMarkdown(container) + "\n- typed too early\n"); });
    }
    await read();
    await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for MEMORY"));
    expect(getEditorMarkdown(container)).not.toContain("Mine for USER");
    await act(async () => { findButton(container, "Done")?.click(); });
    await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
    expect(container.textContent).toContain("Mine for MEMORY");
    await openFile(container, "USER.md");
    await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for USER"));
  });

  it("renders Korean locale cleanly across the page and its views with zero forbidden jargon or em-dashes", async () => {
    setWebLocaleForTest("ko");
    const { container } = await renderMemoryPage("memory");

    expect(container.textContent).toContain("메모리");
    expect(container.textContent).toContain("폴더 열기");
    expect(container.querySelector('[data-memory-panel="overview"]')?.getAttribute("aria-label")).toBe("개요");
    expect(container.textContent).toContain("기록");
    expect(container.textContent).toContain("설정");
    expect(container.textContent ?? "").not.toContain("—");

    await switchTab(container, "configure");
    expect(container.textContent).toContain("로컬 시맨틱 검색");
    expect(container.textContent).toContain("봇별 메모리 분리");
    expect(container.textContent ?? "").not.toContain("—");
  });

});
