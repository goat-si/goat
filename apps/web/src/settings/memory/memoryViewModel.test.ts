import { describe, expect, it } from "vitest";
import {
  MEMORY_EPISODIC_SHARD_MAX_BYTES,
  MEMORY_FILES_HARD_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_PAGE_MAX_BYTES,
  MEMORY_SHRINK_GATE_MIN_BYTES,
  MEMORY_SYNC_JOURNAL_HARD_BYTES,
  MEMORY_SYNC_JOURNAL_TARGET_BYTES,
  type MemoryFileEntry,
  type MemoryStatusSnapshot,
  type MemorySyncPeerState,
  type MemorySyncPeerStatus,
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
  summarizeHistoryEntry,
  utf8ByteLength,
} from "./memoryViewModel.ts";

function makeStatus(overrides?: Partial<MemoryStatusSnapshot>): MemoryStatusSnapshot {
  return {
    enabled: true,
    syncEnabled: true,
    deviceId: "macbook-pro",
    fileCount: 10,
    conflictCount: 0,
    tombstoneCount: 0,
    indexState: "ready",
    budget: {
      filesBytes: 18 * 1024 * 1024,
      filesTargetBytes: MEMORY_FILES_TARGET_BYTES,
      filesHardBytes: MEMORY_FILES_HARD_BYTES,
      historyBytes: 2 * 1024 * 1024,
      indexBytes: 2 * 1024 * 1024,
      syncJournalBytes: 1 * 1024 * 1024,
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
      localSeq: 42,
      journalOps: 42,
      journalBytes: 1 * 1024 * 1024,
      inboxOps: 0,
      snapshotNeeded: false,
      peers: [],
    },
    updatedAt: "2026-12-01T15:00:00Z",
    ...overrides,
  };
}

describe("memoryViewModel sizing and shrink helpers", () => {
  it("measures multi-byte UTF-8 accurately and enforces L1 (8 KB), page (64 KB), and episodic (256 KB) caps", () => {
    expect(utf8ByteLength("abc")).toBe(3);
    expect(utf8ByteLength("こんにちは")).toBe(15);
    expect(utf8ByteLength("🚀")).toBe(4);

    expect(isL1MemoryFile("USER.md")).toBe(true);
    expect(isL1MemoryFile("MEMORY.md")).toBe(true);
    expect(isL1MemoryFile("TAXONOMY.md")).toBe(true);
    expect(isL1MemoryFile("projects/goat2.md")).toBe(false);

    expect(fileByteCap("USER.md")).toBe(MEMORY_L1_FILE_MAX_BYTES);
    expect(fileByteCap("projects/goat2.md")).toBe(MEMORY_PAGE_MAX_BYTES);
    expect(fileByteCap("episodic/2026-12-01.md")).toBe(MEMORY_EPISODIC_SHARD_MAX_BYTES);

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

  it("matches goat2-memory >4 KiB and >50% drop shrink gate exactly", () => {
    const aboveGate = "a".repeat(MEMORY_SHRINK_GATE_MIN_BYTES + 100);
    expect(needsShrinkConfirmation(aboveGate, "a".repeat(1000))).toBe(true);
    expect(needsShrinkConfirmation(aboveGate, "a".repeat(2100))).toBe(false);
    expect(needsShrinkConfirmation("a".repeat(MEMORY_SHRINK_GATE_MIN_BYTES), "")).toBe(false);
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

describe("groupMemoryFiles, extractMarkdownHistoryLines, and summarizeHistoryEntry", () => {
  it("groups files in canonical order with Core first, Conflicts highlighted, and sorted children", () => {
    const entry = (path: string, kind: MemoryFileEntry["kind"]): MemoryFileEntry => ({
      path,
      kind,
      bytes: 120,
      revision: "rev-1",
      updatedAt: "2026-12-01T14:00:00Z",
      synced: kind !== "thread",
      virtualMerged: false,
      hasConflict: false,
    });
    const groups = groupMemoryFiles([
      entry("threads/b.md", "thread"),
      entry("TAXONOMY.md", "l1"),
      entry("conflicts/user-md/1764598080000-0-mac.md", "conflict"),
      entry("projects/z.md", "project"),
      entry("USER.md", "l1"),
      entry("projects/a.md", "project"),
      entry("MEMORY.md", "l1"),
      entry("misc-note.md", "concept"),
    ]);

    expect(groups.map((g) => g.id)).toEqual(["core", "conflicts", "projects", "threads", "other"]);
    expect(groups[0]?.files.map((f) => f.path)).toEqual(["USER.md", "MEMORY.md", "TAXONOMY.md"]);
    expect(groups[1]?.isConflictGroup).toBe(true);
    expect(groups[2]?.files.map((f) => f.path)).toEqual(["projects/a.md", "projects/z.md"]);
  });

  it("extracts bullet and numbered entries under ## History and summarizes MemoryHistoryEntry cleanly", () => {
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

    expect(extractMarkdownHistoryLines(markdown)).toEqual([
      { id: "history-line-5", text: "2026-11-28: First entry" },
      { id: "history-line-6", text: "2026-11-29: Second entry" },
      { id: "history-line-7", text: "2026-11-30: Third entry" },
    ]);

    expect(
      summarizeHistoryEntry({
        revision: "rev-2",
        at: "2026-12-01T12:00:00Z",
        actor: "ui",
        content: "# Heading\n- Prefers concise summaries.\n",
      }),
    ).toBe("Prefers concise summaries.");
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

    const base = makeStatus();
    const overTarget = deriveStorageMeters({
      ...base,
      fileCount: 42,
      budget: {
        ...base.budget,
        filesBytes: 40 * 1024 * 1024,
        overTarget: true,
        overHardCap: false,
      },
    });
    expect(overTarget.bars[0]?.tone).toBe("warn");
    expect(overTarget.isBudgetFull).toBe(false);

    const full = deriveStorageMeters({
      ...base,
      fileCount: 80,
      budget: {
        ...base.budget,
        filesBytes: MEMORY_FILES_HARD_BYTES,
        overTarget: true,
        overHardCap: true,
      },
    });
    expect(full.bars[0]?.tone).toBe("full");
    expect(full.isBudgetFull).toBe(true);
    expect(full.fullBannerText).toBe(MEMORY_FULL_BANNER);
  });

  it("describes all 7 peer states and all 4 index states in plain language without forbidden jargon", () => {
    const allStates: readonly MemorySyncPeerState[] = [
      "caught_up",
      "idle",
      "connecting",
      "syncing",
      "snapshot_required",
      "error",
      "disabled",
    ];
    const peers: MemorySyncPeerStatus[] = allStates.map((state, idx) => ({
      deviceId: `dev-${idx}`,
      nodeId: `node-${idx}`,
      name: `Device ${idx}`,
      state,
      lastSeenAt: "2026-12-01T14:30:00Z",
      lastSyncedAt: "2026-12-01T14:30:00Z",
      pendingOps: state === "syncing" ? 5 : 0,
      snapshotNeeded: state === "snapshot_required",
      ...(state === "error" ? { lastError: "Sync was declined by this device." } : {}),
    }));

    const rows = derivePeerRows(peers, Date.parse("2026-12-01T15:00:00Z"));
    expect(rows).toHaveLength(7);
    for (const state of allStates) {
      const desc = describePeerState(state);
      expect(desc.label.length).toBeGreaterThan(0);
      expect(containsForbiddenJargon(desc.label)).toBe(false);
    }
    expect(rows[3]?.syncSummary).toBe("5 changes pending");
    expect(rows[5]?.errorText).toBe("Sync was declined by this device.");

    expect(describeIndexState("ready")).toEqual({
      label: "Ready",
      isBuilding: false,
      isError: false,
      errorText: null,
    });
    expect(describeIndexState("building").isBuilding).toBe(true);
    expect(describeIndexState("stale").label).toBe("Needs refresh");
    expect(describeIndexState("error", "Corrupt index")).toEqual({
      label: "Needs rebuild",
      isBuilding: false,
      isError: true,
      errorText: "Corrupt index",
    });

    const base = makeStatus();
    const degradedMeters = deriveStorageMeters({
      ...base,
      fileCount: 50,
      indexState: "building",
      budget: {
        ...base.budget,
        filesBytes: MEMORY_FILES_HARD_BYTES,
        overTarget: true,
        overHardCap: true,
        syncJournalBytes: 24 * 1024 * 1024,
      },
      sync: {
        ...base.sync,
        snapshotNeeded: true,
        peers,
      },
    });

    const allStrings: string[] = [
      ...degradedMeters.bars.flatMap((bar) => [bar.label, bar.detail]),
      ...(degradedMeters.fullBannerText ? [degradedMeters.fullBannerText] : []),
      ...rows.flatMap((row) => [
        row.stateLabel,
        row.syncSummary,
        row.lastSyncLabel,
        ...(row.errorText ? [row.errorText] : []),
      ]),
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
