// @vitest-environment jsdom
// Targeted regression tests verifying Round 1 pre-merge review P1 & P2 fixes.
import * as fs from "node:fs";
import * as path from "node:path";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../host/client.ts";
import { DEMO_NOW, demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { FakeMemory, type MemoryCommandFrame, type MemoryV2CommandFrame } from "../../host/fakeMemory.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import {
  MEMORY_FILES_HARD_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_SYNC_JOURNAL_HARD_BYTES,
  MEMORY_SYNC_JOURNAL_TARGET_BYTES,
  type MemoryStatusSnapshot,
} from "../../host/memory.ts";
import { memoryStorage } from "../../host/outbox.ts";
import type { CommandBody, HostFrame } from "../../host/wire.ts";
import { MemorySettingsMain } from "../MemorySettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function makeLegacyStatus(overrides?: Partial<MemoryStatusSnapshot>): MemoryStatusSnapshot {
  return {
    enabled: true,
    syncEnabled: true,
    deviceId: "legacy-host",
    fileCount: 3,
    conflictCount: 0,
    tombstoneCount: 0,
    indexState: "ready",
    budget: {
      filesBytes: 8192,
      filesTargetBytes: MEMORY_FILES_TARGET_BYTES,
      filesHardBytes: MEMORY_FILES_HARD_BYTES,
      historyBytes: 1024,
      indexBytes: 4096,
      syncJournalBytes: 2048,
      syncJournalTargetBytes: MEMORY_SYNC_JOURNAL_TARGET_BYTES,
      syncJournalHardBytes: MEMORY_SYNC_JOURNAL_HARD_BYTES,
      inboxOps: 0,
      inboxBytes: 0,
      overTarget: false,
      overHardCap: false,
    },
    sync: {
      enabled: true,
      protocolVersion: 1,
      localSeq: 1,
      journalOps: 1,
      journalBytes: 2048,
      inboxOps: 0,
      snapshotNeeded: false,
      peers: [],
    },
    updatedAt: "2026-12-02T10:00:00Z",
    ...overrides,
  };
}

describe("Settings > Memory P1/P2 regression proofs", () => {
  it("P1-4: memoryStyles.css forces !important on :focus-visible outline and outline-offset so inline all: unset never hides focus rings", () => {
    const css = fs.readFileSync(path.resolve(__dirname, "./memoryStyles.css"), "utf8");
    expect(css).toMatch(/:focus-visible[\s\S]*outline:\s*2px solid var\(--goat2-focus-ring\)\s*!important;/);
    expect(css).toMatch(/:focus-visible[\s\S]*outline-offset:\s*2px\s*!important;/);
  });

  it("P1-2 & P1-3 & P2-4: live memory_status push supersedes semantic action reply, manual dream clears Dream-in-progress banner, and Rebuild index triggers semantic rebuild", async () => {
    const world = demoWorld();
    const fakeHost = new FakeHost(world, { runStepMs: 60_000, now: () => DEMO_NOW.toISOString() });
    let tick = 0;
    const v2Memory = new FakeMemory("memory", {
      emit: (frame: HostFrame) => {
        for (const cb of statusCbs) cb(frame);
      },
      now: () => {
        tick += 1;
        return `2026-12-02T10:00:${String(tick).padStart(2, "0")}Z`;
      },
    });
    const statusCbs = new Set<(frame: HostFrame) => void>();
    const sentCommands: Array<Record<string, unknown>> = [];
    const client = new HostClient(fakeHost, { outbox: memoryStorage(), cache: null, demo: "memory" });
    cleanups.push(() => client.close());

    let reqSeq = 0;
    vi.spyOn(client, "command").mockImplementation(async (body: CommandBody) => {
      const raw = body as unknown as Record<string, unknown>;
      sentCommands.push(raw);
      const reqId = `reg-req-${++reqSeq}`;
      const reply = v2Memory.handleCommand({
        ...raw,
        reqId,
        clientRequestId: `reg-creq-${reqSeq}`,
      } as unknown as MemoryCommandFrame | MemoryV2CommandFrame);
      return { ...reply, reqId };
    });

    let activeSubId = "";
    vi.spyOn(client, "watchMemoryStatus").mockImplementation((cb) => {
      activeSubId = `reg-sub-${++reqSeq}`;
      const listener = (frame: HostFrame) => {
        if (frame.type === "memory_status" && frame.subId === activeSubId) {
          cb({ state: "ready", status: frame.status, message: null });
        }
      };
      statusCbs.add(listener);
      v2Memory.subscribe(activeSubId);
      return () => {
        statusCbs.delete(listener);
        v2Memory.unsubscribe(activeSubId);
      };
    });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <HostProvider value={{ client, rawTransport: fakeHost, now: () => DEMO_NOW, desktop: false, build: null }}>
          <MemorySettingsMain initialTab="configure" />
        </HostProvider>,
      );
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    // P1-3: Click Dream now -> completes with dreamStage: null -> Cancel does NOT stick, Overview has NO "Dream in progress" banner!
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-dream-now]")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector("[data-memory-dream-cancel]")).toBeNull();

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-settings-subpage-back="memory"]')?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(container.querySelector("[data-memory-dream-banner]")).toBeNull();

    // P1-2: Semantic download returns downloading state; a subsequent live ready_warm push MUST immediately replace it!
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-memory-tab="configure"]')?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    await act(async () => {
      const downloadingStatus = {
        ...v2Memory.getStatus(),
        updatedAt: "2026-12-02T10:05:00Z",
        semantic: {
          enabled: true,
          state: "not_downloaded" as const,
          modelId: "hotchpotch/bekko-embedding-v1-a8m",
          indexedChunks: 0,
          staleFiles: 0,
          ramBytes: 0,
        },
      };
      for (const cb of statusCbs) cb({ type: "memory_status", subId: activeSubId, status: downloadingStatus });
      await new Promise((resolve) => setTimeout(resolve, 25));
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-semantic-download]")?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    await act(async () => {
      const readyPush = {
        ...v2Memory.getStatus(),
        updatedAt: "2026-12-02T10:06:00Z",
        semantic: {
          enabled: true,
          state: "ready_warm" as const,
          modelId: "hotchpotch/bekko-embedding-v1-a8m",
          downloadPercent: 100,
          indexedChunks: 55,
          staleFiles: 0,
          ramBytes: 89 * 1024 * 1024,
        },
      };
      for (const cb of statusCbs) cb({ type: "memory_status", subId: activeSubId, status: readyPush });
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(container.querySelector('[data-memory-semantic-state="ready_warm"]')).not.toBeNull();
    expect(container.textContent).toContain("Ready · Warm");

    // P2-4: Rebuild index also invokes memory_semantic_action("rebuild") when semantic is enabled
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-rebuild-index]")?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(sentCommands.some((c) => c.type === "memory_rebuild_index")).toBe(true);
    expect(sentCommands.some((c) => c.type === "memory_semantic_action" && c.action === "rebuild")).toBe(true);
  });

  it("P2-1 & P2-3: older host without v2 status fields hides Open Folder, disables v2-only Configure controls, and labels fallback prompt as Local estimate", async () => {
    const world = demoWorld();
    const fakeHost = new FakeHost(world, { runStepMs: 60_000, now: () => DEMO_NOW.toISOString() });
    const client = new HostClient(fakeHost, { outbox: memoryStorage(), cache: null, demo: "legacy" });
    cleanups.push(() => client.close());

    vi.spyOn(client, "watchMemoryStatus").mockImplementation((cb) => {
      cb({ state: "ready", status: makeLegacyStatus(), message: null });
      return () => {};
    });
    vi.spyOn(client, "command").mockImplementation(async (body: CommandBody) => {
      if (body.type === "memory_list_files") {
        return {
          type: "command_result",
          reqId: "r1",
          ok: true,
          value: {
            memoryFiles: [
              {
                path: "USER.md",
                kind: "l1",
                bytes: 40,
                revision: "rev-1",
                updatedAt: "2026-12-02T10:00:00Z",
                synced: true,
                virtualMerged: false,
                hasConflict: false,
              },
            ],
          },
        };
      }
      if (body.type === "memory_read_file") {
        return {
          type: "command_result",
          reqId: "r2",
          ok: true,
          value: {
            memoryFile: {
              path: "USER.md",
              kind: "l1",
              content: "# User\n- Prefers concise summaries.\n",
              revision: "rev-1",
              bytes: 40,
              updatedAt: "2026-12-02T10:00:00Z",
              synced: true,
              virtualMerged: false,
              conflicts: [],
            },
          },
        };
      }
      return {
        type: "command_result",
        reqId: "r3",
        ok: false,
        error: { code: "unavailable", reason: "unknown_command", message: "Unsupported", retryable: false },
      };
    });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <HostProvider value={{ client, rawTransport: fakeHost, now: () => DEMO_NOW, desktop: false, build: null }}>
          <MemorySettingsMain />
        </HostProvider>,
      );
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    // No memoryRootPath -> Open Folder button is hidden (never guesses ~/.goat/memory)
    expect(container.querySelector("[data-memory-open-folder]")).toBeNull();

    // Fallback Effective Prompt preview shows Local estimate and no fabricated hash, and moves/restores focus
    const promptBtn = container.querySelector<HTMLButtonElement>("[data-memory-effective-prompt-btn]");
    expect(promptBtn).not.toBeNull();
    promptBtn?.focus();
    await act(async () => {
      promptBtn?.click();
      await new Promise((resolve) => setTimeout(resolve, 45));
    });
    expect(container.querySelector("[data-memory-prompt-estimate]")?.textContent).toBe("Local estimate");
    expect(container.querySelector("[data-memory-prompt-hash]")).toBeNull();
    const drawer = container.querySelector("[data-memory-prompt-drawer]");
    expect(drawer?.contains(document.activeElement)).toBe(true);
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(document.activeElement).toBe(promptBtn);

    // Switch to Configure: v2-only controls disabled on legacy host
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-memory-tab="configure"]')?.click();
      await new Promise((resolve) => setTimeout(resolve, 35));
    });
    expect(container.querySelector<HTMLButtonElement>('[data-memory-retention-option="30d"]')?.disabled).toBe(true);
    expect(container.querySelector<HTMLButtonElement>("[data-memory-dream-now]")?.disabled).toBe(true);
  });
});
describe("Settings > Memory file list failure (#5736)", () => {
  it("shows the list error without the empty state or Create USER.md", async () => {
    const world = demoWorld();
    const fakeHost = new FakeHost(world, { runStepMs: 60_000, now: () => DEMO_NOW.toISOString() });
    const client = new HostClient(fakeHost, { outbox: memoryStorage(), cache: null, demo: "legacy" });
    cleanups.push(() => client.close());
    vi.spyOn(client, "watchMemoryStatus").mockImplementation((cb) => {
      cb({ state: "ready", status: makeLegacyStatus(), message: null });
      return () => {};
    });
    vi.spyOn(client, "command").mockImplementation(async (body: CommandBody) => ({
      type: "command_result",
      reqId: "r1",
      ok: false,
      error: body.type === "memory_list_files"
        ? { code: "internal", reason: "memory_io", message: "io error: permission denied", retryable: false }
        : { code: "unavailable", reason: "unknown_command", message: "Unsupported", retryable: false },
    }));
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <HostProvider value={{ client, rawTransport: fakeHost, now: () => DEMO_NOW, desktop: false, build: null }}>
          <MemorySettingsMain />
        </HostProvider>,
      );
    });
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });
    await vi.waitFor(() => expect(container.querySelector('[data-settings-ld-list] [role="alert"]')?.textContent).toContain("io error: permission denied"));
    const list = container.querySelector("[data-settings-ld-list]");
    expect(list?.querySelector("[data-memory-tree-empty]")).toBeNull();
    expect(list?.querySelector("[data-memory-create-user-md]")).toBeNull();
    expect(list?.textContent).not.toContain("No memory files yet");
  });
});
