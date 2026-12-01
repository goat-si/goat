import { describe, expect, it } from "vitest";
import {
  MEMORY_FILES_BUDGET_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_L1_CAP_BYTES,
  MEMORY_PAGE_CAP_BYTES,
  MEMORY_SYNC_QUEUE_CAP_BYTES,
  type MemoryFileEntry,
  type MemoryPeerState,
  type MemoryPeerStatus,
  type MemoryStatus,
} from "../../host/memory.ts";
import {
  MEMORY_FULL_BANNER,
  containsForbiddenJargon,
  derivePeerRows,
  deriveStorageMeters,
  describeIndexState,
  describePeerState,
  evaluateFileSize,
  extractMarkdownHistoryLines,
  fileByteCap,
  formatMemoryBytes,
  formatRelativeMemoryTime,
  groupMemoryFiles,
  isL1MemoryFile,
  needsShrinkConfirmation,
  utf8ByteLength,
} from "./memoryViewModel.ts";

function makeStatus(overrides?: Partial<MemoryStatus>): MemoryStatus {
  return {
    enabled: true,
    syncEnabled: true,
    deviceId: "macbook-pro",
    files: {
      count: 10,
      bytes: 18 * 1024 * 1024,
      targetBytes: MEMORY_FILES_TARGET_BYTES,
      budgetBytes: MEMORY_FILES_BUDGET_BYTES,
    },
    history: {
      bytes: 4 * 1024 * 1024,
      capBytes: 16 * 1024 * 1024,
    },
    index: {
      state: "ready",
      bytes: 2 * 1024 * 1024,
      rows: 120,
      progress: null,
    },
    journal: {
      bytes: 1 * 1024 * 1024,
      targetBytes: 16 * 1024 * 1024,
      capBytes: MEMORY_SYNC_QUEUE_CAP_BYTES,
      pendingOps: 0,
      oldestUnackedAt: null,
      snapshotNeeded: false,
      inboxOps: 0,
      inboxBytes: 0,
    },
    peers: [],
    conflicts: 0,
    lastGcAt: null,
    lastIndexBuildAt: null,
    ...overrides,
  };
}

describe("memoryViewModel sizing and shrink helpers", () => {
  it("measures multi-byte UTF-8 accurately and enforces L1 (8 KB) vs page (64 KB) caps", () => {
    expect(utf8ByteLength("abc")).toBe(3);
    expect(utf8ByteLength("こんにちは")).toBe(15);
    expect(utf8ByteLength("🚀")).toBe(4);

    expect(isL1MemoryFile("USER.md")).toBe(true);
    expect(isL1MemoryFile("MEMORY.md")).toBe(true);
    expect(isL1MemoryFile("TAXONOMY.md")).toBe(true);
    expect(isL1MemoryFile("projects/goat2.md")).toBe(false);

    expect(fileByteCap("USER.md")).toBe(MEMORY_L1_CAP_BYTES);
    expect(fileByteCap("projects/goat2.md")).toBe(MEMORY_PAGE_CAP_BYTES);

    // 2050 4-byte emoji = 8200 bytes > 8192 bytes (over by 8 B) even though UTF-16 length is 4100.
    const overL1 = evaluateFileSize("USER.md", "🚀".repeat(2050));
    expect(overL1.bytes).toBe(8200);
    expect(overL1.overCap).toBe(true);
    expect(overL1.overByBytes).toBe(8);
    expect(overL1.errorText).toBe("Too long by 8 B");

    const okPage = evaluateFileSize("projects/goat2.md", "a".repeat(1024));
    expect(okPage.overCap).toBe(false);
    expect(okPage.errorText).toBeNull();
    expect(okPage.label).toBe("1 KB / 64 KB");
  });

  it("detects large shrink edits requiring confirmation", () => {
    const longText = "a".repeat(400);
    expect(needsShrinkConfirmation(longText, "a".repeat(199))).toBe(true);
    expect(needsShrinkConfirmation(longText, "a".repeat(200))).toBe(false);
    expect(needsShrinkConfirmation("a".repeat(180), "")).toBe(false);
  });

  it("formats bytes and relative timestamps cleanly", () => {
    expect(formatMemoryBytes(0)).toBe("0 B");
    expect(formatMemoryBytes(512)).toBe("512 B");
    expect(formatMemoryBytes(1536)).toBe("1.5 KB");
    expect(formatMemoryBytes(32 * 1024 * 1024)).toBe("32 MB");
    expect(formatMemoryBytes(64 * 1024 * 1024)).toBe("64 MB");

    const nowMs = Date.parse("2026-12-01T15:00:00Z");
    expect(formatRelativeMemoryTime(null, nowMs)).toBe("Never");
    expect(formatRelativeMemoryTime("2026-12-01T14:59:40Z", nowMs)).toBe("Just now");
    expect(formatRelativeMemoryTime("2026-12-01T14:45:00Z", nowMs)).toBe("15m ago");
    expect(formatRelativeMemoryTime("2026-12-01T12:00:00Z", nowMs)).toBe("3h ago");
    expect(formatRelativeMemoryTime("2026-11-28T15:00:00Z", nowMs)).toBe("3d ago");
    expect(formatRelativeMemoryTime("2026-09-01T15:00:00Z", nowMs)).toBe("2026-09-01");
  });
});

describe("groupMemoryFiles and extractMarkdownHistoryLines", () => {
  it("groups files in canonical order with Core first, Conflicts highlighted, and sorted children", () => {
    const entry = (path: string): MemoryFileEntry => ({
      path,
      bytes: 120,
      revision: "rev-1",
      updatedAt: "2026-12-01T14:00:00Z",
      updatedBy: "MacBook Pro",
    });
    const groups = groupMemoryFiles([
      entry("threads/b.md"),
      entry("TAXONOMY.md"),
      entry("conflicts/USER.md.conflict-mac.md"),
      entry("projects/z.md"),
      entry("USER.md"),
      entry("projects/a.md"),
      entry("MEMORY.md"),
      entry("misc-note.md"),
    ]);

    expect(groups.map((g) => g.id)).toEqual(["core", "conflicts", "projects", "threads", "other"]);
    expect(groups[0]?.files.map((f) => f.path)).toEqual(["USER.md", "MEMORY.md", "TAXONOMY.md"]);
    expect(groups[1]?.isConflictGroup).toBe(true);
    expect(groups[2]?.files.map((f) => f.path)).toEqual(["projects/a.md", "projects/z.md"]);
  });

  it("extracts bullet and numbered entries under ## History and stops at the next section", () => {
    const markdown = [
      "# User Preferences",
      "- Not a history item",
      "",
      "## History",
      "- 2026-11-28: First entry",
      "* 2026-11-29: Second entry",
      "1. 2026-11-30: Third entry",
      "",
      "## Notes",
      "- Should not be included",
    ].join("\n");

    const lines = extractMarkdownHistoryLines(markdown);
    expect(lines).toEqual([
      { id: "history-line-5", text: "2026-11-28: First entry" },
      { id: "history-line-6", text: "2026-11-29: Second entry" },
      { id: "history-line-7", text: "2026-11-30: Third entry" },
    ]);
  });
});

describe("deriveStorageMeters, peers, index state, and jargon guard", () => {
  it("labels all four storage meters cleanly, shows amber warn over 32 MB target, and full banner at 64 MB budget", () => {
    const normal = deriveStorageMeters(makeStatus());
    expect(normal.bars.map((b) => b.label)).toEqual([
      "Memory files",
      "Change history",
      "Search index",
      "Sync queue",
    ]);
    expect(normal.bars[0]?.tone).toBe("normal");
    expect(normal.isBudgetFull).toBe(false);
    expect(normal.fullBannerText).toBeNull();

    const overTarget = deriveStorageMeters(
      makeStatus({
        files: {
          count: 42,
          bytes: 40 * 1024 * 1024,
          targetBytes: MEMORY_FILES_TARGET_BYTES,
          budgetBytes: MEMORY_FILES_BUDGET_BYTES,
        },
      }),
    );
    expect(overTarget.bars[0]?.tone).toBe("warn");
    expect(overTarget.isBudgetFull).toBe(false);

    const full = deriveStorageMeters(
      makeStatus({
        files: {
          count: 80,
          bytes: MEMORY_FILES_BUDGET_BYTES,
          targetBytes: MEMORY_FILES_TARGET_BYTES,
          budgetBytes: MEMORY_FILES_BUDGET_BYTES,
        },
      }),
    );
    expect(full.bars[0]?.tone).toBe("full");
    expect(full.isBudgetFull).toBe(true);
    expect(full.fullBannerText).toBe(MEMORY_FULL_BANNER);
  });

  it("describes all 6 peer states and index states in plain language without forbidden jargon", () => {
    const allStates: readonly MemoryPeerState[] = [
      "in_sync",
      "catching_up",
      "offline",
      "needs_snapshot",
      "refused",
      "departed",
    ];
    const peers: MemoryPeerStatus[] = allStates.map((state, idx) => ({
      nodeId: `node-${idx}`,
      deviceId: `dev-${idx}`,
      name: `Device ${idx}`,
      state,
      lastSyncAt: "2026-12-01T14:30:00Z",
      behindOps: idx === 1 ? 5 : 0,
      aheadOps: idx === 1 ? 2 : 0,
      lastError: state === "refused" ? "Sync was declined by this device." : null,
    }));

    const rows = derivePeerRows(peers, Date.parse("2026-12-01T15:00:00Z"));
    expect(rows).toHaveLength(6);
    for (const state of allStates) {
      const desc = describePeerState(state);
      expect(desc.label.length).toBeGreaterThan(0);
      expect(containsForbiddenJargon(desc.label)).toBe(false);
    }
    expect(rows[1]?.syncSummary).toBe("5 changes to send · 2 changes to receive");
    expect(rows[4]?.errorText).toBe("Sync was declined by this device.");

    const building = describeIndexState({
      state: "building",
      bytes: 1024,
      rows: 20,
      progress: { done: 42, total: 120 },
    });
    expect(building).toEqual({
      label: "Indexing (35%)",
      isBuilding: true,
      progressPercent: 35,
    });
    expect(describeIndexState({ state: "ready", bytes: 1024, rows: 20 }).label).toBe("Ready");
    expect(describeIndexState({ state: "missing", bytes: 0, rows: 0 }).label).toBe("Needs rebuild");

    // Verify zero internal jargon across all derived labels and details.
    const degradedMeters = deriveStorageMeters(
      makeStatus({
        files: {
          count: 50,
          bytes: MEMORY_FILES_BUDGET_BYTES,
          targetBytes: MEMORY_FILES_TARGET_BYTES,
          budgetBytes: MEMORY_FILES_BUDGET_BYTES,
        },
        index: { state: "building", bytes: 2_000_000, rows: 50, progress: { done: 10, total: 50 } },
        journal: {
          bytes: 24 * 1024 * 1024,
          targetBytes: 16 * 1024 * 1024,
          capBytes: MEMORY_SYNC_QUEUE_CAP_BYTES,
          pendingOps: 19,
          oldestUnackedAt: "2026-12-01T13:00:00Z",
          snapshotNeeded: true,
          inboxOps: 2,
          inboxBytes: 4096,
        },
      }),
    );

    const allStrings: string[] = [
      ...degradedMeters.bars.flatMap((bar) => [bar.label, bar.detail]),
      ...(degradedMeters.fullBannerText ? [degradedMeters.fullBannerText] : []),
      ...rows.flatMap((row) => [
        row.stateLabel,
        row.syncSummary,
        row.lastSyncLabel,
        ...(row.errorText ? [row.errorText] : []),
      ]),
      building.label,
    ];

    for (const text of allStrings) {
      expect(containsForbiddenJargon(text), `Unexpected jargon in "${text}"`).toBe(false);
    }

    expect(containsForbiddenJargon("Sync journal size")).toBe(true);
    expect(containsForbiddenJargon("Vector index")).toBe(true);
    expect(containsForbiddenJargon("HLC clock skew")).toBe(true);
    expect(containsForbiddenJargon("LWW merge")).toBe(true);
  });
});
