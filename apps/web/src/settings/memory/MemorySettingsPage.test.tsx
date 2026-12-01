// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../host/client.ts";
import { DEMO_NOW, demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import type { MemorySceneKind } from "../../host/fakeMemory.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { SETTINGS_MEMORY_PATH } from "../SettingsMode.tsx";
import { SETTINGS_GROUPS, settingsSection } from "../SettingsNav.tsx";
import { MemorySettingsMain } from "../MemorySettingsPage.tsx";
import { containsForbiddenJargon } from "./memoryViewModel.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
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
  props: { readonly onOpenThread?: (threadId: string) => void } = {},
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
        <MemorySettingsMain {...(props.onOpenThread ? { onOpenThread: props.onOpenThread } : {})} />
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

describe("Settings > Memory wiring and UI", () => {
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

  it("handles older hosts without memory support calmly", async () => {
    const { container } = await renderMemoryPage();
    expect(container.querySelector("[data-memory-unavailable]")).not.toBeNull();
    expect(container.textContent).toContain("Memory is not available on this host yet.");
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("renders scene 'memory' end-to-end: toggle, tree, viewer, history forget, editor caps/shrink/Cmd+S, search, storage, sync actions", async () => {
    const onOpenThread = vi.fn();
    const { container } = await renderMemoryPage("memory", { onOpenThread });

    expect(container.textContent).toContain("Memory");
    expect(container.textContent).toContain(
      "Agents read USER.md and MEMORY.md at the start of each conversation.",
    );
    expect(container.textContent).toContain(
      "Copies memory to your other GOAT devices over your private mesh. Thread notes stay on each device.",
    );
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);

    // Header switch toggles memoryEnabled
    const enableSwitch = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Use GOAT memory in conversations"]',
    );
    expect(enableSwitch?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      enableSwitch?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(enableSwitch?.getAttribute("aria-checked")).toBe("false");

    // Re-enable memory
    await act(async () => {
      enableSwitch?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(enableSwitch?.getAttribute("aria-checked")).toBe("true");

    // L1 files and folders visible, USER.md auto-selected
    expect(container.textContent).toContain("USER.md");
    expect(container.textContent).toContain("MEMORY.md");
    expect(container.textContent).toContain("TAXONOMY.md");
    expect(container.textContent).toContain("Projects");
    expect(container.textContent).toContain("Concepts");
    expect(container.textContent).toContain("User Preferences");

    // History toggle + Forget history line flow
    const historyBtn = findButtonContaining(container, "History");
    expect(historyBtn).not.toBeNull();
    await act(async () => {
      historyBtn?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    const forgetHistoryBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Forget history line"]',
    );
    expect(forgetHistoryBtn).not.toBeNull();
    await act(async () => {
      forgetHistoryBtn?.click();
    });
    const dialog = container.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    const confirmForget = dialog ? findButton(dialog, "Forget") : null;
    expect(confirmForget).not.toBeNull();
    await act(async () => {
      confirmForget?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector('[role="dialog"]')).toBeNull();

    // Open Editor on USER.md: over-cap disables Save with "Too long by ..."
    const editBtn = findButton(container, "Edit");
    expect(editBtn).not.toBeNull();
    await act(async () => {
      editBtn?.click();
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

    // Shrink-gate confirmation when removing most of the page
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

    // Cmd+S save shortcut on MEMORY.md
    const memoryFileBtn = findButtonContaining(container, "MEMORY.md");
    await act(async () => {
      memoryFileBtn?.click();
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

    // Search panel: hit + empty state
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

    // Storage bars: all 4 plain-language labels
    const bars = Array.from(container.querySelectorAll('[data-memory-storage-bar]')).map((el) =>
      el.getAttribute("data-memory-storage-bar"),
    );
    expect(bars).toEqual(["files", "history", "index", "sync_queue"]);
    expect(container.textContent).toContain("Memory files");
    expect(container.textContent).toContain("Change history");
    expect(container.textContent).toContain("Search index");
    expect(container.textContent).toContain("Sync queue");

    // Sync actions: Sync now, Compact with freed-bytes toast, Rebuild search index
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
      "Compacted memory — freed",
    );

    await act(async () => {
      findButton(container, "Rebuild search index")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(container.querySelector("[data-memory-index-progress]")).not.toBeNull();

    // Final jargon check after all dynamic updates
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("renders scene 'memory-conflict': review conflicts jump, conflict banner, Load theirs, and Keep mine", async () => {
    const { container } = await renderMemoryPage("memory-conflict");

    // Conflicts alert link jumps to conflicts/ file
    const reviewConflictsBtn = findButtonContaining(container, "Review conflicts (1)");
    expect(reviewConflictsBtn).not.toBeNull();
    await act(async () => {
      reviewConflictsBtn?.click();
      await new Promise((resolve) => setTimeout(resolve, 40));
    });
    expect(container.textContent).toContain("conflicts/");

    // Switch back to USER.md and trigger a save conflict
    await act(async () => {
      findButtonContaining(container, "USER.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 40));
    });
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
      "Changed on Mac Studio while you were editing",
    );

    // Keep mine overwrites using the current revision and closes editor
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

  it("renders scene 'memory-full': full budget banner, write refusal on growth, and Forget always works", async () => {
    const { container } = await renderMemoryPage("memory-full");

    const fullBanner = container.querySelector("[data-memory-full-banner]");
    expect(fullBanner).not.toBeNull();
    expect(fullBanner?.textContent).toContain(
      "Memory is full. Forget items or shorten pages to save more. Forgetting always works.",
    );

    // Growing a page is refused while full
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

    // Cancel edit and forget a non-L1 file — always succeeds!
    await act(async () => {
      findButton(container, "Cancel")?.click();
    });
    await act(async () => {
      findButtonContaining(container, "goat2.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    await act(async () => {
      findButton(container, "Forget this file…")?.click();
    });
    const dialog = container.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    await act(async () => {
      if (dialog) findButton(dialog, "Forget")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector('[role="dialog"]')).toBeNull();
    expect(container.textContent).not.toContain("projects/goat2.md");
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("renders scene 'memory-sync-degraded': amber files bar, incomplete search notice, index progress, and all 6 peer states", async () => {
    const { container } = await renderMemoryPage("memory-sync-degraded");

    // Amber (> 32 MB) storage bar on Memory files
    const filesBar = container.querySelector('[data-memory-storage-bar="files"]');
    expect(filesBar?.getAttribute("data-memory-storage-tone")).toBe("warn");

    // Live index build progress in sync panel
    const progress = container.querySelector("[data-memory-index-progress]");
    expect(progress?.textContent).toContain("Building search index (42 / 120)");

    // Search returns incomplete notice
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

    // All 6 human-readable peer states are rendered
    const peerStates = Array.from(container.querySelectorAll("[data-memory-peer-state]")).map(
      (el) => ({
        state: el.getAttribute("data-memory-peer-state"),
        label: el.textContent?.trim(),
      }),
    );
    expect(peerStates.map((p) => p.state)).toEqual([
      "in_sync",
      "catching_up",
      "offline",
      "needs_snapshot",
      "refused",
      "departed",
    ]);
    expect(peerStates.map((p) => p.label)).toEqual([
      "Up to date",
      "Catching up",
      "Offline",
      "Needs full refresh",
      "Sync declined",
      "Removed",
    ]);

    await flush(10);
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
  });

  it("pins edit base revision across reconnect so remote edits trigger a conflict instead of silent overwrite", async () => {
    const { container, fake, memory } = await renderMemoryPage("memory");
    expect(memory).not.toBeNull();

    // Open editor on USER.md and type a local change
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

    // Drop connection, apply a remote edit from Mac Studio, and reconnect
    await act(async () => {
      fake.drop();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    // While disconnected, sync panel actions are disabled
    expect(findButton(container, "Sync now")?.disabled).toBe(true);

    memory?.simulateRemoteEdit(
      "USER.md",
      "# User Preferences\n\n- Remote edit made on Mac Studio while offline.\n",
      "Mac Studio",
    );

    await act(async () => {
      fake.reconnect();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });

    // Pressing Save MUST detect the conflict against the pinned baseRevision
    await act(async () => {
      findButton(container, "Save")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    const conflictBanner = container.querySelector("[data-memory-conflict-banner]");
    expect(conflictBanner).not.toBeNull();
    expect(conflictBanner?.textContent).toContain("Changed on Mac Studio while you were editing");
  });

  it("guards unsaved drafts when switching files and blocks auto-loading remote markdown images", async () => {
    const { container, memory } = await renderMemoryPage("memory");
    memory?.simulateRemoteEdit(
      "USER.md",
      "# User Preferences\n\n![tracking pixel](https://evil.example/pixel.png)\n",
      "MacBook Pro",
    );
    await act(async () => {
      findButtonContaining(container, "MEMORY.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    await act(async () => {
      findButtonContaining(container, "USER.md")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });

    // Remote image must not render an <img> element that auto-fetches over the network
    expect(container.querySelector("[data-memory-markdown-body] img")).toBeNull();
    expect(container.querySelector("[data-memory-blocked-image]")?.textContent).toContain(
      "Image: tracking pixel",
    );

    // Dirty draft triggers discard confirmation instead of silent loss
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

    // Confirming discard switches cleanly to MEMORY.md
    await act(async () => {
      findButton(container, "Discard changes")?.click();
      await new Promise((resolve) => setTimeout(resolve, 40));
    });
    expect(container.querySelector("[data-memory-editor]")).toBeNull();
    expect(container.textContent).toContain("Core Memory");
  });
});
