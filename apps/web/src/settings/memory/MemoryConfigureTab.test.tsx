// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MemoryStatusDetail, MemoryStatusSnapshot } from "../../host/memory.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import {
  MemoryConfigureTab,
  type MemoryConfigureBotItem,
  type MemoryConfigureTabProps,
} from "./MemoryConfigureTab.tsx";
import { containsForbiddenJargon } from "./memoryViewModel.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW_MS = Date.parse("2026-12-02T12:00:00.000Z");
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function render(element: ReactElement): {
  readonly container: HTMLDivElement;
  readonly root: Root;
} {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(element);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

function makeStatus(overrides: Partial<MemoryStatusSnapshot> = {}): MemoryStatusSnapshot {
  return {
    enabled: true,
    syncEnabled: true,
    deviceId: "home-mac",
    fileCount: 8,
    tombstoneCount: 3,
    conflictCount: 1,
    indexState: "ready",
    updatedAt: "2026-12-02T11:55:00.000Z",
    budget: {
      filesBytes: 24_576,
      filesTargetBytes: 1_048_576,
      filesHardBytes: 2_097_152,
      historyBytes: 8_192,
      indexBytes: 32_768,
      syncJournalBytes: 4_096,
      syncJournalTargetBytes: 1_048_576,
      syncJournalHardBytes: 2_097_152,
      inboxOps: 0,
      inboxBytes: 0,
      overTarget: false,
      overHardCap: false,
    },
    sync: {
      enabled: true,
      protocolVersion: 1,
      localSeq: 12,
      journalOps: 4,
      journalBytes: 4_096,
      inboxOps: 0,
      snapshotNeeded: false,
      peers: [
        {
          deviceId: "laptop-mac",
          name: "Work MacBook",
          state: "caught_up",
          pendingOps: 0,
          snapshotNeeded: false,
          lastSyncedAt: "2026-12-02T11:50:00.000Z",
        },
      ],
    },
    ...overrides,
  };
}

function makeDetail(overrides: Partial<MemoryStatusDetail> = {}): MemoryStatusDetail {
  return {
    hasV2Fields: true,
    memoryRootPath: "/Users/demo/.goat/memory",
    semantic: {
      enabled: true,
      state: "ready_warm",
      modelId: "hotchpotch/bekko-embedding-v1-a8m",
      indexedChunks: 42,
      staleFiles: 0,
      ramBytes: 93_323_264,
    },
    episodicRetention: "90d",
    dreamEnabled: true,
    dreamRequireL1Approval: true,
    dreamLeaderDevice: "home-mac",
    dreamPendingSessions: 7,
    dreamLastRunAt: "2026-12-02T08:00:00.000Z",
    dreamStage: null,
    hasGitDir: false,
    dreamModel: { mode: "auto" },
    dreamResolvedModel: "codex/gpt-6-luna",
    dreamResolvedMode: "agentic",
    dreamFallbackReason: null,
    dreamLastRunTier: "agentic",
    dreamLastRunModel: "codex/gpt-6-luna",
    dreamLastRunSummary: "3 turns · 1.8s",
    dreamRecentOutcomes: [],
    ...overrides,
  };
}

function makeBots(): readonly MemoryConfigureBotItem[] {
  return [
    {
      botId: "ops-bot",
      name: "Ops Bot",
      purpose: "Watches production deploys and alerts.",
      excludeSharedMemory: false,
    },
    {
      botId: "finance-bot",
      name: "Finance Bot",
      excludeSharedMemory: true,
    },
  ];
}

function makeProps(overrides: Partial<MemoryConfigureTabProps> = {}): MemoryConfigureTabProps {
  return {
    status: makeStatus(),
    detail: makeDetail(),
    bots: makeBots(),
    nowMs: NOW_MS,
    disconnected: false,
    savingSettings: false,
    dreaming: false,
    dreamNotice: null,
    semanticBusy: false,
    semanticNotice: null,
    togglingBotId: null,
    syncToggleSaving: false,
    syncing: false,
    compacting: false,
    rebuildingIndex: false,
    syncNotice: null,
    compactMessage: null,
    actionError: null,
    onUpdateSettings: vi.fn(),
    onDreamNow: vi.fn(),
    onCancelDream: vi.fn(),
    onSemanticAction: vi.fn(),
    onToggleBotExcludeShared: vi.fn(),
    onPreviewBotPrompt: vi.fn(),
    onToggleSync: vi.fn(),
    onSyncNow: vi.fn(),
    onCompact: vi.fn(),
    onRebuildIndex: vi.fn(),
    onOpenConflicts: vi.fn(),
    ...overrides,
  };
}

describe("MemoryConfigureTab", () => {
  it("shows the last successful build time in the status row, or unknown for old indexes", () => {
    setWebLocaleForTest("en");
    const detail = makeDetail();
    const { container } = render(<MemoryConfigureTab {...makeProps({ detail })} />);
    expect(container.querySelector("[data-memory-last-built]")?.textContent).toContain("Unknown");
    const built = render(<MemoryConfigureTab {...makeProps({ detail: { ...detail, semantic: { ...detail.semantic, lastBuiltAt: new Date().toISOString() } } })} />);
    expect(built.container.querySelector("[data-memory-last-built]")?.textContent).not.toContain("Unknown");
  });
  it("shows the host's vector build status and failure", () => {
    setWebLocaleForTest("en");
    const detail = makeDetail();
    const { container } = render(<MemoryConfigureTab {...makeProps({
      detail: { ...detail, semantic: { ...detail.semantic, vectorBuild: {
        reason: "changed_files", provider: "bekko", outcome: "failed", items: 2, chunks: 7, durationMs: 12, error: "embedding failed",
      } } },
    })} />);
    expect(container.querySelector("[data-memory-vector-build]")?.textContent).toContain("failed · files changed · bekko · 2 files · 7 sections · 12 ms · embedding failed");
  });
  it("localizes the device table headings in Korean", () => {
    setWebLocaleForTest("ko");
    const { container } = render(<MemoryConfigureTab {...makeProps()} />);
    const headings = Array.from(container.querySelectorAll("[data-memory-peers-table] th"), (cell) => cell.textContent);
    expect(headings).toEqual(["기기", "상태", "상세 정보", "마지막 동기화"]);
  });
  it("renders all 6 sections, wires retention/L1/bots/sync/storage controls, and emits zero jargon or em-dashes", () => {
    setWebLocaleForTest("en");
    const props = makeProps({
      compactMessage: "Compacted memory, freed 12 KB",
    });
    const { container } = render(<MemoryConfigureTab {...props} />);

    const text = container.textContent ?? "";
    expect(container.querySelector("[data-memory-config-retention]")).not.toBeNull();
    expect(container.querySelector("[data-memory-config-dream]")).not.toBeNull();
    expect(container.querySelector("[data-memory-config-semantic]")).not.toBeNull();
    expect(container.querySelector("[data-memory-sync-card]")).not.toBeNull();
    expect(container.querySelector("[data-memory-config-bots]")).not.toBeNull();
    expect(container.querySelector("[data-memory-storage-card]")).not.toBeNull();

    // Plain language & anti-slop gate
    expect(containsForbiddenJargon(text)).toBe(false);
    expect(text.includes("\u2014")).toBe(false);

    // 1. Retention segmented control + L1 approval toggle
    const opt90 = container.querySelector<HTMLButtonElement>('[data-memory-retention-option="90d"]');
    const opt30 = container.querySelector<HTMLButtonElement>('[data-memory-retention-option="30d"]');
    expect(opt90?.getAttribute("aria-checked")).toBe("true");
    expect(opt30?.getAttribute("aria-checked")).toBe("false");
    act(() => {
      opt30?.click();
    });
    expect(props.onUpdateSettings).toHaveBeenCalledWith({ memoryEpisodicRetention: "30d" });

    const l1Switch = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Require approval before Dreaming edits MEMORY.md"]',
    );
    expect(l1Switch?.getAttribute("aria-checked")).toBe("true");
    act(() => {
      l1Switch?.click();
    });
    expect(props.onUpdateSettings).toHaveBeenCalledWith({ memoryDreamRequireL1Approval: false });

    // 4. Pen 2 sync: shows Pending removals count, no duplicate Compact/Rebuild buttons inside sync card
    const syncCard = container.querySelector<HTMLElement>("[data-memory-sync-card]");
    expect(syncCard?.textContent).toContain("Pending removals");
    expect(syncCard?.querySelector("[data-memory-pending-tombstones]")?.textContent).toBe("3");
    const syncButtons = Array.from(syncCard?.querySelectorAll("button") ?? []).map((b) =>
      b.textContent?.trim(),
    );
    expect(syncButtons).toContain("Sync now");
    expect(syncButtons).not.toContain("Compact");
    expect(syncButtons).not.toContain("Rebuild index");

    // 5. Per-bot isolation toggle + Effective Prompt preview
    const opsRow = container.querySelector<HTMLElement>('[data-memory-bot-row="ops-bot"]');
    const opsToggle = opsRow?.querySelector<HTMLButtonElement>('button[role="switch"]');
    expect(opsToggle?.getAttribute("aria-checked")).toBe("false");
    act(() => {
      opsToggle?.click();
    });
    expect(props.onToggleBotExcludeShared).toHaveBeenCalledWith("ops-bot", true);

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-memory-bot-preview="finance-bot"]')?.click();
    });
    expect(props.onPreviewBotPrompt).toHaveBeenCalledWith("finance-bot");

    // 6. Storage Health Compact button + compact feedback
    expect(container.querySelector("[data-memory-compact-notice]")?.textContent).toContain(
      "Compacted memory, freed 12 KB",
    );
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-memory-compact-button]")?.click();
    });
    expect(props.onCompact).toHaveBeenCalledTimes(1);
  });

  it("renders dreaming stages, Cancel during active dream, and off-Home leader notice", () => {
    setWebLocaleForTest("en");
    const props = makeProps({
      dreaming: true,
      detail: makeDetail({
        dreamStage: "consolidate",
        dreamLeaderDevice: "studio-home",
      }),
    });
    const { container } = render(<MemoryConfigureTab {...props} />);

    // Off-Home notice because status.deviceId ("home-mac") !== dreamLeaderDevice ("studio-home")
    expect(container.querySelector("[data-memory-dream-off-home]")?.textContent).toContain(
      "Managed by Home device (studio-home). Manual runs queue on Home.",
    );

    // 4-stage strip highlights "consolidate"
    const stages = Array.from(
      container.querySelectorAll<HTMLElement>("[data-memory-dream-stage]"),
    ).map((el) => ({
      stage: el.getAttribute("data-memory-dream-stage"),
      active: el.getAttribute("data-memory-dream-stage-active"),
      current: el.getAttribute("aria-current"),
    }));
    expect(stages).toEqual([
      { stage: "collect", active: "false", current: null },
      { stage: "consolidate", active: "true", current: "step" },
      { stage: "gate", active: "false", current: null },
      { stage: "commit", active: "false", current: null },
    ]);

    const dreamBtn = container.querySelector<HTMLButtonElement>("[data-memory-dream-now]");
    expect(dreamBtn?.disabled).toBe(true);
    const cancelBtn = container.querySelector<HTMLButtonElement>("[data-memory-dream-cancel]");
    expect(cancelBtn).not.toBeNull();
    act(() => {
      cancelBtn?.click();
    });
    expect(props.onCancelDream).toHaveBeenCalledTimes(1);
  });

  it("renders all Local Semantic Search states: ready_warm, downloading progressbar, fallback_fts_only, error+retry, and rebuild index", () => {
    setWebLocaleForTest("en");
    const base = makeProps();
    const { container, root } = render(<MemoryConfigureTab {...base} />);

    // ready_warm
    expect(container.querySelector('[data-memory-semantic-state="ready_warm"]')?.textContent).toContain(
      "Ready · Warm",
    );
    expect(container.querySelector("[data-memory-semantic-download]")).toBeNull();
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-memory-rebuild-index]")?.click();
    });
    expect(base.onRebuildIndex).toHaveBeenCalledTimes(1);

    // downloading with determinate progress bar
    act(() => {
      root.render(
        <MemoryConfigureTab
          {...base}
          detail={makeDetail({
            semantic: {
              enabled: true,
              state: "downloading",
              modelId: "hotchpotch/bekko-embedding-v1-a8m",
              downloadPercent: 42,
              indexedChunks: 0,
              staleFiles: 8,
              ramBytes: 0,
            },
          })}
        />,
      );
    });
    expect(container.querySelector('[data-memory-semantic-state="downloading"]')?.textContent).toContain(
      "Downloading 42%",
    );
    const progress = container.querySelector<HTMLElement>("[data-memory-semantic-progress]");
    expect(progress?.getAttribute("role")).toBe("progressbar");
    expect(progress?.getAttribute("aria-valuenow")).toBe("42");

    // fallback_fts_only with Download model button
    act(() => {
      root.render(
        <MemoryConfigureTab
          {...base}
          detail={makeDetail({
            semantic: {
              enabled: true,
              state: "fallback_fts_only",
              modelId: "hotchpotch/bekko-embedding-v1-a8m",
              indexedChunks: 10,
              staleFiles: 2,
              ramBytes: 0,
            },
          })}
        />,
      );
    });
    const downloadBtn = container.querySelector<HTMLButtonElement>("[data-memory-semantic-download]");
    expect(downloadBtn?.textContent).toBe("Download model");
    act(() => {
      downloadBtn?.click();
    });
    expect(base.onSemanticAction).toHaveBeenCalledWith("download");

    // error with inline error alert + Retry download button
    act(() => {
      root.render(
        <MemoryConfigureTab
          {...base}
          detail={makeDetail({
            semantic: {
              enabled: true,
              state: "error",
              modelId: "hotchpotch/bekko-embedding-v1-a8m",
              indexedChunks: 0,
              staleFiles: 8,
              ramBytes: 0,
              error: "Proxy refused connection to model host.",
            },
          })}
        />,
      );
    });
    expect(container.querySelector("[data-memory-semantic-error]")?.textContent).toContain(
      "Proxy refused connection to model host.",
    );
    const retryBtn = container.querySelector<HTMLButtonElement>("[data-memory-semantic-download]");
    expect(retryBtn?.textContent).toBe("Retry download");
    act(() => {
      retryBtn?.click();
    });
    expect(base.onSemanticAction).toHaveBeenCalledTimes(2);
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
    expect((container.textContent ?? "").includes("\u2014")).toBe(false);
  });

  it("renders calm empty state when no bots are configured", () => {
    setWebLocaleForTest("en");
    const { container } = render(<MemoryConfigureTab {...makeProps({ bots: [] })} />);
    expect(container.querySelector("[data-memory-bots-empty]")?.textContent).toContain(
      "No bots configured yet.",
    );
  });

  it("shows disabled-sync hint when sync is off and exposes 1-click Enable sync only for online disabled remote peers", () => {
    setWebLocaleForTest("en");
    const { container: offContainer } = render(
      <MemoryConfigureTab {...makeProps({ status: makeStatus({ syncEnabled: false }) })} />,
    );
    expect(offContainer.querySelector("[data-memory-sync-disabled-hint]")).not.toBeNull();

    const onEnablePeerSync = vi.fn();
    const status = makeStatus({
      syncEnabled: true,
      sync: {
        enabled: true,
        protocolVersion: 1,
        localSeq: 12,
        journalOps: 0,
        journalBytes: 0,
        inboxOps: 0,
        snapshotNeeded: false,
        peers: [
          {
            deviceId: "mac-studio",
            nodeId: "node-mac-studio",
            name: "Mac Studio",
            state: "disabled",
            pendingOps: 0,
            snapshotNeeded: false,
            lastError: "Remote machine has Memory Sync disabled",
          },
          {
            deviceId: "offline-box",
            nodeId: "node-offline",
            name: "Offline Box",
            state: "disabled",
            pendingOps: 0,
            snapshotNeeded: false,
            lastError: "Remote machine has Memory Sync disabled",
          },
          {
            deviceId: "no-node-box",
            name: "No Node ID",
            state: "disabled",
            pendingOps: 0,
            snapshotNeeded: false,
            lastError: "Remote machine has Memory Sync disabled",
          },
          {
            deviceId: "caught-up-box",
            nodeId: "node-caught-up",
            name: "Caught Up",
            state: "caught_up",
            pendingOps: 0,
            snapshotNeeded: false,
          },
        ],
      },
    });
    const { container } = render(
      <MemoryConfigureTab
        {...makeProps({
          status,
          canEnablePeerSync: (nodeId) => nodeId === "node-mac-studio",
          onEnablePeerSync,
        })}
      />,
    );

    const enableWrappers = container.querySelectorAll<HTMLElement>(
      "[data-memory-peer-enable-sync]",
    );
    expect(enableWrappers.length).toBe(1);
    expect(enableWrappers[0]?.getAttribute("data-memory-peer-enable-sync")).toBe("mac-studio");
    const enableBtn = enableWrappers[0]?.querySelector<HTMLButtonElement>("button");
    expect(enableBtn).not.toBeNull();
    act(() => {
      enableBtn?.click();
    });
    expect(onEnablePeerSync).toHaveBeenCalledTimes(1);
    expect(onEnablePeerSync).toHaveBeenCalledWith("node-mac-studio");
  });
});
