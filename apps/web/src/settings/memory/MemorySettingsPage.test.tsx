// @vitest-environment jsdom
import { act } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MEMORY_SHRINK_GATE_MIN_BYTES } from "../../host/memory.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { SETTINGS_MEMORY_PATH, SETTINGS_MEMORY_STORAGE_PATH } from "../SettingsMode.tsx";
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
import "./MemoryEditor.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 30_000 });

afterEach(() => {
  try {
    for (const cleanup of cleanups.splice(0)) {
      try { cleanup(); } catch { /* isolate cleanup errors */ }
    }
  } finally {
    localStorage.removeItem("goat2.memory.folders.v1.local");
    setWebLocaleForTest(null);
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    document.body.innerHTML = "";
    vi.restoreAllMocks();
  }
});

const click = async (el: Element | null | undefined) => {
  await act(async () => { (el as HTMLElement | null | undefined)?.click(); });
};
const clickSel = (root: ParentNode, sel: string) => click(root.querySelector(sel));
const clickBtn = (root: ParentNode, label: string) => click(findButton(root, label));
const clickBtnContaining = (root: ParentNode, frag: string) => click(findButtonContaining(root, frag));
const setDraft = (container: HTMLElement, md: string) => act(async () => { setEditorMarkdown(container, md); });
const pressKey = (key: string, init?: KeyboardEventInit) =>
  act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, ...init })); });

const expectCleanCopy = (root: ParentNode, noEmDash = false) => {
  const text = root.textContent ?? "";
  expect(containsForbiddenJargon(text)).toBe(false);
  if (noEmDash) expect(text).not.toContain("—");
};

async function selectBrowseScope(container: ParentNode, optionLabel: string) {
  const trigger = container.querySelector<HTMLElement>('[aria-label="Files to browse"]');
  expect(trigger).not.toBeNull();
  await click(trigger);
  let option: HTMLElement | undefined;
  await waitForCondition(() => {
    option = Array.from(document.body.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (el) => el.textContent?.trim() === optionLabel,
    );
    expect(option).toBeDefined();
  });
  await click(option);
}

async function searchMemory(container: ParentNode, query: string) {
  const input = container.querySelector<HTMLInputElement>('input[aria-label="Search memory"]');
  expect(input).not.toBeNull();
  await act(async () => { if (input) setNativeInputValue(input, query); });
  await clickBtn(container, "Search");
}

async function externalWrite(
  memory: Awaited<ReturnType<typeof renderMemoryPage>>["memory"],
  reqId: string,
  path: string,
  content: string,
) {
  await act(async () => {
    memory?.handleCommand({ type: "memory_write_file", reqId, clientRequestId: reqId, path, content });
  });
}

async function assertSwitchRoundTrip(
  container: ParentNode,
  received: ReadonlyArray<Record<string, unknown>>,
  ariaLabel: string,
  field: "memoryEnabled" | "memorySyncEnabled",
) {
  const sw = container.querySelector<HTMLButtonElement>(`button[role="switch"][aria-label="${ariaLabel}"]`);
  expect(sw?.getAttribute("aria-checked")).toBe("true");
  await click(sw);
  await waitForCondition(() => {
    expect(sw?.getAttribute("aria-checked")).toBe("false");
    expect(received.some((f) => f.type === "update_settings" && f[field] === false)).toBe(true);
  });
  await click(sw);
  await waitForCondition(() => expect(sw?.getAttribute("aria-checked")).toBe("true"));
}

describe("Settings > Memory UI (Memory v2 + backward compatibility)", () => {
  it("registers Memory & Storage as a live section under Workspace in SettingsNav", () => {
    const section = settingsSection(SETTINGS_MEMORY_PATH);
    expect(section).toMatchObject({ label: "Memory & Storage", path: SETTINGS_MEMORY_STORAGE_PATH, live: true });
    const workspaceGroup = SETTINGS_GROUPS.find((g) => g.label === "Workspace");
    expect(workspaceGroup?.sections.some((item) => item.path === SETTINGS_MEMORY_STORAGE_PATH && item.live)).toBe(true);
  });

  it("handles hosts without memory support calmly", async () => {
    const { container, fake } = await renderMemoryPage();
    expect(fake.received.some((f) => f.type === "subscribe_memory")).toBe(true);
    expect(container.querySelector("[data-memory-unavailable]")).not.toBeNull();
    expect(container.textContent).toContain("Memory couldn't be loaded from this host. If it runs an older GOAT, update it to use Memory.");
    expectCleanCopy(container);
  });

  it("reloads the file tree when a refreshed memory status arrives", async () => {
    let now = "2026-12-12T20:00:00Z";
    const { container, fake, memory } = await renderMemoryPage("memory", { now: () => now });
    expect(memory).not.toBeNull();
    expect(container.textContent).not.toContain("External Added");
    const listBefore = fake.received.filter((f) => f.type === "memory_list_files").length;

    now = "2026-12-12T20:00:01Z";
    await externalWrite(memory, "external-memory-write", "projects/external-added.md", "# External Added\n\nCreated outside the open settings page.\n");
    await waitForCondition(() => {
      expect(fake.received.filter((f) => f.type === "memory_list_files").length).toBeGreaterThan(listBefore);
    });
    expect(container.textContent).not.toContain("External Added");
    openProjects(container);
    await waitForCondition(() => expect(container.textContent).toContain("External Added"));
  });

  it("reloads the selected file when a refreshed memory status arrives", async () => {
    let now = "2026-12-12T20:10:00Z";
    const { container, fake, memory } = await renderMemoryPage("memory", { now: () => now });
    expect(memory).not.toBeNull();
    expect(container.textContent).not.toContain("External update visible probe");
    const readBefore = fake.received.filter((f) => f.type === "memory_read_file").length;

    now = "2026-12-12T20:10:01Z";
    await externalWrite(memory, "external-memory-update", "USER.md", "# User Preferences\n\nExternal update visible probe.\n");
    await waitForCondition(() => {
      expect(fake.received.filter((f) => f.type === "memory_read_file").length).toBeGreaterThan(readBefore);
      expect(container.textContent).toContain("External update visible probe");
    });
  });

  it("keeps a search-opened file outside the browse filter across host refreshes", async () => {
    let now = "2026-12-12T20:20:00Z";
    const { container, fake, memory } = await renderMemoryPage("memory", { now: () => now });
    await selectBrowseScope(container, "Shared");
    await waitForCondition(() => expect(container.querySelector('[data-memory-file-item="bots/main/MEMORY.md"]')).toBeNull());

    await searchMemory(container, "status summaries");
    let hit: HTMLElement | null = null;
    await waitForCondition(() => {
      hit = container.querySelector<HTMLElement>('[data-memory-search-hit="bots/main/MEMORY.md"]');
      expect(hit).not.toBeNull();
    });
    await click(hit);
    await waitForCondition(() => expect(container.textContent).toContain("Main Bot Memory"));

    const listBefore = fake.received.filter((f) => f.type === "memory_list_files").length;
    now = "2026-12-12T20:20:01Z";
    await externalWrite(memory, "external-refresh-while-filtered", "projects/refresh-trigger.md", "# Refresh Trigger\n\nExternal refresh trigger.\n");
    await waitForCondition(() => expect(fake.received.filter((f) => f.type === "memory_list_files").length).toBeGreaterThan(listBefore));
    expect(container.textContent).toContain("bots/main/MEMORY.md");
    expect(container.textContent).toContain("Main Bot Memory");
  });

  it("moves the open file into a newly chosen browse scope", async () => {
    const { container } = await renderMemoryPage("memory");
    expect(container.textContent).toContain("User Preferences");
    await selectBrowseScope(container, "Bot: GOAT");
    await waitForCondition(() => {
      expect(container.querySelector('[data-memory-file-item="USER.md"]')).toBeNull();
      expect(container.textContent).toContain("bots/main/MEMORY.md");
      expect(container.textContent).toContain("Main Bot Memory");
    });
  });

  it("renders the page and its two views on scene 'memory' end-to-end: Open Folder, Overview tree/editor/search/prompt drawer, History fallback, Configure storage/sync", async () => {
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    (window as { goat2Desktop?: { revealInFinder: (path: string) => Promise<void> } }).goat2Desktop = { revealInFinder };
    const { container, fake, memory } = await renderMemoryPage("memory", { onOpenThread: vi.fn() });

    expect(container.textContent).toContain("Memory");
    expect(container.textContent).toContain("Plain Markdown files that GOAT remembers across conversations.");
    expectCleanCopy(container, true);

    const openFolderBtn = container.querySelector<HTMLButtonElement>("[data-memory-open-folder]");
    expect(openFolderBtn).not.toBeNull();
    await click(openFolderBtn);
    await waitForCondition(() => expect(revealInFinder).toHaveBeenCalledWith("/Users/demo/.goat/memory"));

    // Header subpage buttons, no nested tablist
    expect(container.querySelector('[role="tablist"], [role="tab"]')).toBeNull();
    const historyBtn = container.querySelector<HTMLButtonElement>('[data-memory-tab="history"]');
    const configureBtn = container.querySelector<HTMLButtonElement>('[data-memory-tab="configure"]');
    expect(historyBtn?.closest("header")?.querySelector("h1")?.textContent).toBe("Memory");
    expect(configureBtn?.closest("header")).toBe(historyBtn?.closest("header"));
    expect(container.querySelector('[data-memory-panel="overview"]')).not.toBeNull();
    expect(container.querySelector('[data-settings-subpage-back="memory"]')).toBeNull();
    expect(historyBtn?.getAttribute("aria-current")).toBeNull();

    await switchTab(container, "history");
    await waitForCondition(() => {
      expect(container.textContent).toContain("Recent changes");
      expect(container.querySelector("[data-memory-run-revert]")).not.toBeNull();
    });
    expect(historyBtn?.getAttribute("aria-current")).toBe("page");
    expect(configureBtn?.getAttribute("aria-current")).toBeNull();
    expect(container.querySelector('[data-memory-panel="history"]')?.getAttribute("aria-labelledby")).toBe(historyBtn?.id);
    expectCleanCopy(container);

    const back = container.querySelector<HTMLButtonElement>('[data-settings-subpage-back="memory"]');
    expect(back?.textContent).toBe("Back to Memory");
    back?.focus();
    await switchTab(container, "overview");
    expect(document.activeElement).toBe(historyBtn);
    expect(container.querySelector('[data-settings-subpage-back="memory"]')).toBeNull();

    await assertSwitchRoundTrip(container, fake.received as ReadonlyArray<Record<string, unknown>>, "Use memory in conversations", "memoryEnabled");

    for (const label of ["USER.md", "MEMORY.md", "TAXONOMY.md", "Projects", "Machines", "People & Orgs", "Bots", "User Preferences"]) {
      expect(container.textContent).toContain(label);
    }
    expect(container.querySelector("[data-memory-filing-tag]")).not.toBeNull();

    // Effective Prompt drawer with fallback slot budgets + Escape close
    const promptBtn = container.querySelector<HTMLButtonElement>("[data-memory-effective-prompt-btn]");
    expect(promptBtn).not.toBeNull();
    await click(promptBtn);
    let drawer: Element | null = null;
    await waitForCondition(() => {
      drawer = container.querySelector("[data-memory-prompt-drawer]");
      expect(drawer?.textContent).toContain("Effective Prompt Preview");
    });
    expect(drawer!.textContent).toContain("Taxonomy");
    expect(drawer!.textContent).toContain("Excluded");
    expect(drawer!.textContent).not.toContain("TAXONOMY.md");
    const metaToggle = drawer!.querySelector<HTMLButtonElement>("[data-memory-prompt-meta-toggle]");
    expect(metaToggle).not.toBeNull();
    await click(metaToggle);
    expect(drawer!.textContent).toContain("TAXONOMY.md");
    await pressKey("Escape");
    expect(container.querySelector("[data-memory-prompt-drawer]")).toBeNull();

    // Per-file Revisions toggle
    const revisionsBtn = container.querySelector<HTMLButtonElement>("[data-memory-history-toggle]");
    expect(revisionsBtn).not.toBeNull();
    await click(revisionsBtn);
    await waitForCondition(() => {
      expect(fake.received.some((f) => f.type === "memory_read_file" && f.path === "USER.md" && f.includeHistory === true)).toBe(true);
      expect(container.querySelectorAll("[data-memory-history-panel] [data-memory-history-entry]").length).toBeGreaterThan(0);
    });

    // Markdown ## History line Forget sends ONLY { path, sentence } with NO sourceId
    const forgetHistoryBtn = container.querySelector<HTMLButtonElement>('[data-memory-history-lines] button[aria-label="Forget history line"]');
    expect(forgetHistoryBtn).not.toBeNull();
    await click(forgetHistoryBtn);
    const dialog = container.querySelector('[role="dialog"]');
    expect(dialog?.querySelector("[data-memory-forget-scope]")).not.toBeNull();
    const confirmForget = dialog?.querySelector<HTMLButtonElement>("[data-memory-forget-confirm]");
    expect(confirmForget).not.toBeNull();
    await click(confirmForget);
    await waitForCondition(() => expect(container.querySelector('[role="dialog"]')).toBeNull());
    const forgetFrame = fake.received.find(
      (f): f is Extract<typeof f, { type: "memory_forget" }> => f.type === "memory_forget" && f.path === "USER.md",
    );
    expect(forgetFrame).toBeDefined();
    expect(typeof forgetFrame?.sentence).toBe("string");
    expect(forgetFrame?.sourceId).toBeUndefined();

    // Seed USER.md above MEMORY_SHRINK_GATE_MIN_BYTES (4 KiB) to test cap + >4 KiB shrink gate
    memory?.simulateRemoteEdit(
      "USER.md",
      `# User Preferences\n\n${"Notes line for shrink gate.\n".repeat(Math.ceil((MEMORY_SHRINK_GATE_MIN_BYTES + 400) / 28))}`,
    );
    await clickBtnContaining(container, "MEMORY.md");
    await waitForCondition(() => expect(container.textContent).toContain("Core Memory"));
    await clickBtnContaining(container, "USER.md");
    await waitForCondition(() => expect(container.textContent).toContain("Notes line for shrink gate."));

    await openEditor(container);
    expect(container.querySelector("textarea")).toBeNull();

    await setDraft(container, "a".repeat(9000));
    expect(container.querySelector("[data-memory-cap-error]")?.textContent).toContain("Too long by");
    expect(findButton(container, "Done")?.disabled).toBe(true);

    await setDraft(container, "# Short\n");
    expect(findButton(container, "Done")?.disabled).toBe(false);
    await clickBtn(container, "Done");
    expect(container.textContent).toContain("This removes most of the page. Save anyway?");
    await clickBtn(container, "Save anyway");
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-editor]")).toBeNull();
      expect(container.textContent).toContain("Short");
    });
    expect(fake.received.some((f) => f.type === "memory_write_file" && f.path === "USER.md" && f.allowShrink === true)).toBe(true);

    // Cmd+S save shortcut on MEMORY.md
    await clickBtnContaining(container, "MEMORY.md");
    await waitForCondition(() => expect(container.textContent).toContain("Core Memory"));
    await openEditor(container);
    await setDraft(container, `${getEditorMarkdown(container)}\n- Saved via keyboard shortcut.\n`);
    await pressKey("s", { metaKey: true, cancelable: true });
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-editor]")).toBeNull();
      expect(container.textContent).toContain("Saved via keyboard shortcut.");
    });

    // Search panel: hit + empty state + scannedFiles count
    await searchMemory(container, "Alex");
    await waitForCondition(() => {
      expect(container.textContent).toContain("people/alex.md");
      expect(container.querySelector("[data-memory-search-meta]")?.textContent).toContain("Searched");
    });
    await searchMemory(container, "zzznomatch999");
    await waitForCondition(() => {
      expect(container.textContent).toContain("No matches found. That does not prove it was never saved.");
    });

    // Configure tab: 6 sections, storage bars, sync toggle, compact, rebuild
    await switchTab(container, "configure");
    for (const sel of [
      "[data-memory-config-retention]", "[data-memory-config-dream]", "[data-memory-config-semantic]",
      "[data-memory-sync-card]", "[data-memory-config-bots]", "[data-memory-storage-card]",
    ]) {
      expect(container.querySelector(sel)).not.toBeNull();
    }
    await assertSwitchRoundTrip(container, fake.received as ReadonlyArray<Record<string, unknown>>, "Sync across your devices", "memorySyncEnabled");

    expect(Array.from(container.querySelectorAll("[data-memory-storage-bar]")).map((el) => el.getAttribute("data-memory-storage-bar")))
      .toEqual(["files", "history", "index", "sync_queue"]);
    for (const label of ["Memory files", "Change history", "Search index", "Sync queue"]) {
      expect(container.textContent).toContain(label);
    }

    await clickBtn(container, "Sync now");
    await waitForCondition(() => expect(container.querySelector("[data-memory-sync-notice]")?.textContent).toContain("Sync started."));
    await clickBtn(container, "Compact");
    await waitForCondition(() => expect(container.querySelector("[data-memory-compact-notice]")?.textContent).toContain("Compacted memory, freed"));
    await clickSel(container, "[data-memory-rebuild-index]");
    await waitForCondition(() => expect(container.querySelector("[data-memory-sync-notice]")?.textContent).toContain("Rebuilt search index"));
    expectCleanCopy(container, true);
  });

  it("exercises full Memory v2 commands end-to-end: History diff/revert, Remove vs Permanent Forget (.git warning), Dream banner & controls, Semantic & Bot isolation", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const { container, sentCommands } = await renderV2ConnectedMemoryPage({ hasGitDir: true, dreamStage: "consolidate" });

    // Web copy-path fallback when window.goat2Desktop is absent
    await clickSel(container, "[data-memory-open-folder]");
    await waitForCondition(() => expect(writeText).toHaveBeenCalledWith("/Users/demo/.goat/memory"));
    expect(container.querySelector("[data-memory-dream-banner]")?.textContent).toContain("Dreaming in progress");

    // Permanent Forget modal shows .git warning when hasGitDir is true
    await clickSel(container, "[data-memory-forget-file]");
    expect(container.querySelector("[data-memory-forget-git-warning]")).not.toBeNull();
    await pressKey("Escape");

    // Revertible Remove sends memory_remove_file (distinct from Permanent Forget)
    openProjects(container);
    await clickBtnContaining(container, "goat2.md");
    await waitForCondition(() => {
      expect(sentCommands.some((c) => c.type === "memory_read_file" && c.path === "projects/goat2.md")).toBe(true);
      expect(container.querySelector("[data-memory-remove-file]")).not.toBeNull();
    });
    await clickSel(container, "[data-memory-remove-file]");
    await clickSel(container, "[data-memory-confirm-remove]");
    await waitForCondition(() => {
      expect(sentCommands.some((c) => c.type === "memory_remove_file" && c.path === "projects/goat2.md")).toBe(true);
    });

    // History tab: day-grouped runs, diff toggle, 1-click revert
    await switchTab(container, "history");
    await waitForCondition(() => expect(container.querySelectorAll("[data-memory-history-run]").length).toBeGreaterThan(0));
    const diffToggle = container.querySelector<HTMLButtonElement>("[data-memory-run-diff-toggle]");
    expect(diffToggle).not.toBeNull();
    await click(diffToggle);
    expect(container.querySelector("[data-memory-run-diff-panel]")).not.toBeNull();

    const revertBtn = container.querySelector<HTMLButtonElement>("[data-memory-run-revert]");
    expect(revertBtn).not.toBeNull();
    await click(revertBtn);
    const confirmRevertBtn = container.querySelector<HTMLButtonElement>("[data-memory-run-revert-confirm]");
    expect(confirmRevertBtn).not.toBeNull();
    await click(confirmRevertBtn);
    await waitForCondition(() => {
      expect(sentCommands.some((c) => c.type === "memory_revert_run")).toBe(true);
      expect(container.querySelector("[data-memory-revert-notice]")).not.toBeNull();
    });

    // Configure tab: retention, Dream cancel/now, per-bot prompt preview
    await switchTab(container, "configure");
    await clickSel(container, '[data-memory-retention-option="30d"]');
    await waitForCondition(() => expect(sentCommands.some((c) => c.type === "update_settings" && c.memoryEpisodicRetention === "30d")).toBe(true));
    await clickSel(container, "[data-memory-dream-cancel]");
    await waitForCondition(() => expect(sentCommands.some((c) => c.type === "memory_cancel_dream")).toBe(true));
    await clickSel(container, "[data-memory-dream-now]");
    await waitForCondition(() => expect(sentCommands.some((c) => c.type === "memory_dream_now")).toBe(true));

    const previewBotBtn = container.querySelector<HTMLButtonElement>("[data-memory-bot-preview]");
    if (previewBotBtn) {
      await click(previewBotBtn);
      await waitForCondition(() => {
        expect(sentCommands.some((c) => c.type === "memory_effective_prompt")).toBe(true);
        expect(container.querySelector("[data-memory-prompt-drawer]")).not.toBeNull();
      });
    }
    expectCleanCopy(container, true);
  });

  it("renders scene 'memory-conflict': review conflicts jump, conflict banner, compare versions, Load theirs, and Keep mine", async () => {
    const { container } = await renderMemoryPage("memory-conflict");
    const reviewBtn = findButtonContaining(container, "Review conflicts (1)");
    expect(reviewBtn).not.toBeNull();
    await click(reviewBtn);
    await waitForCondition(() => expect(container.textContent).toContain("conflicts/"));

    await clickBtnContaining(container, "USER.md");
    await waitForCondition(() => expect(container.querySelector("[data-memory-file-conflicts]")).not.toBeNull());

    await openEditor(container);
    await setDraft(container, `${getEditorMarkdown(container)}\n- Local edit on MacBook.\n`);
    await clickBtn(container, "Done");

    let banner: Element | null = null;
    await waitForCondition(() => {
      banner = container.querySelector("[data-memory-conflict-banner]");
      expect(banner).not.toBeNull();
    });
    expect(banner!.textContent).toContain("Changed on another device while you were editing");

    await clickSel(container, "[data-memory-conflict-compare-toggle]");
    expect(container.querySelector("[data-memory-conflict-compare]")).not.toBeNull();

    await clickBtn(container, "Keep mine");
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-conflict-banner]")).toBeNull();
      expect(container.querySelector("[data-memory-editor]")).toBeNull();
      expect(container.textContent).toContain("Local edit on MacBook.");
    });
    expectCleanCopy(container);
  });

  it("supports Load theirs in scene 'memory-conflict'", async () => {
    const { container } = await renderMemoryPage("memory-conflict");
    await openEditor(container);
    await setDraft(container, `${getEditorMarkdown(container)}\n- Discarded local line.\n`);
    await clickBtn(container, "Done");
    await waitForCondition(() => expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull());

    await clickBtn(container, "Load theirs");
    expect(container.querySelector("[data-memory-conflict-banner]")).toBeNull();
    expect(getEditorMarkdown(container)).toContain("Mac Studio");
    expect(getEditorMarkdown(container)).not.toContain("Discarded local line.");
  });

  it("renders scene 'memory-full': full budget banner, write refusal on growth, and Permanent Forget always works", async () => {
    const { container } = await renderMemoryPage("memory-full");
    expect(container.querySelector("[data-memory-full-banner]")?.textContent).toContain(
      "Memory is full. Forget items or shorten pages to save more. Forgetting always works.",
    );

    await openEditor(container);
    await setDraft(container, `${getEditorMarkdown(container)}\n- Extra line that exceeds full budget.\n`);
    await clickBtn(container, "Done");
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-editor]")).not.toBeNull();
      expect(container.textContent).toContain("Memory is full");
    });

    await clickBtn(container, "Cancel");
    await clickBtnContaining(container, "goat2.md");
    await waitForCondition(() => expect(container.querySelector("[data-memory-forget-file]")).not.toBeNull());
    await clickSel(container, "[data-memory-forget-file]");
    const dialog = container.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    await clickSel(dialog!, "[data-memory-forget-confirm]");
    await waitForCondition(() => {
      expect(container.querySelector('[role="dialog"]')).toBeNull();
      expect(container.textContent).not.toContain("projects/goat2.md");
    });
    expectCleanCopy(container);
  });

  it("renders scene 'memory-sync-degraded': amber files bar, incomplete search notice, building index, and all 7 peer states", async () => {
    const { container } = await renderMemoryPage("memory-sync-degraded");
    await searchMemory(container, "GOAT");
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-search-incomplete]")?.textContent).toContain(
        "Search may be incomplete (index still building)",
      );
    });

    await switchTab(container, "configure");
    expect(container.querySelector('[data-memory-storage-bar="files"]')?.getAttribute("data-memory-storage-tone")).toBe("warn");
    expect(container.querySelector("[data-memory-index-progress]")?.textContent).toContain("Rebuilding index");

    const peerStates = Array.from(container.querySelectorAll("[data-memory-peer-state]")).map((el) => [
      el.getAttribute("data-memory-peer-state"),
      el.textContent?.trim(),
    ]);
    expect(peerStates).toEqual([
      ["caught_up", "Up to date"],
      ["idle", "Idle"],
      ["connecting", "Connecting"],
      ["syncing", "Syncing"],
      ["snapshot_required", "Needs full refresh"],
      ["error", "Sync error"],
      ["disabled", "Disabled"],
    ]);
    expectCleanCopy(container);
  });

  it("pins edit base revision across reconnect so remote edits trigger a conflict instead of silent overwrite", async () => {
    const { container, fake, memory } = await renderMemoryPage("memory");
    expect(memory).not.toBeNull();
    await openEditor(container);
    await setDraft(container, `${getEditorMarkdown(container)}\n- Local offline edit.\n`);

    await act(async () => { fake.drop(); });
    await waitForCondition(() => expect(container.querySelector("[data-memory-disconnected]")).not.toBeNull());
    memory?.simulateRemoteEdit("USER.md", "# User Preferences\n\n- Remote edit made on Mac Studio while offline.\n", "sync:mac-studio-desk");
    await act(async () => { fake.reconnect(); });
    await waitForCondition(() => expect(container.querySelector("[data-memory-disconnected]")).toBeNull());

    await clickBtn(container, "Done");
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-conflict-banner]")?.textContent).toContain(
        "Changed on another device while you were editing",
      );
    });
  });

  it("keeps an unsaved edit with its file when switching files and blocks auto-loading remote markdown images", async () => {
    const { container, memory } = await renderMemoryPage("memory");
    memory?.simulateRemoteEdit("USER.md", "# User Preferences\n\n![tracking pixel](https://evil.example/pixel.png)\n", "ui");
    await clickBtnContaining(container, "MEMORY.md");
    await waitForCondition(() => expect(container.textContent).toContain("Core Memory"));
    await clickBtnContaining(container, "USER.md");
    await waitForCondition(() => expect(container.querySelector("[data-memory-blocked-image]")?.textContent).toContain("Image: tracking pixel"));
    expect(container.querySelector("[data-memory-markdown-body] img")).toBeNull();

    await openEditor(container);
    await setDraft(container, `${getEditorMarkdown(container)}\n- Unsaved draft line.\n`);
    await clickBtnContaining(container, "MEMORY.md");
    await waitForCondition(() => {
      expect(container.querySelector("[data-memory-editor]")).toBeNull();
      expect(container.textContent).toContain("Core Memory");
    });
    await clickBtnContaining(container, "USER.md");
    await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Unsaved draft line."));
    await clickBtn(container, "Cancel");
    await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
    expect(container.textContent).not.toContain("Unsaved draft line.");
  });

  it("renders Korean locale cleanly across the page and its views with zero forbidden jargon or em-dashes", async () => {
    setWebLocaleForTest("ko");
    const { container } = await renderMemoryPage("memory");
    for (const label of ["메모리", "폴더 열기", "기록", "설정"]) expect(container.textContent).toContain(label);
    expect(container.querySelector('[data-memory-panel="overview"]')?.getAttribute("aria-label")).toBe("개요");
    expect(container.textContent ?? "").not.toContain("—");

    await switchTab(container, "configure");
    expect(container.textContent).toContain("로컬 시맨틱 검색");
    expect(container.textContent).toContain("봇별 메모리 분리");
    expect(container.textContent ?? "").not.toContain("—");
  });
});
