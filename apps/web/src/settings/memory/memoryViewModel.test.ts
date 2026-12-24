import { afterEach, describe, expect, it, vi } from "vitest";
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
  type MemoryHistoryRun,
  type MemorySemanticState,
  type MemorySemanticStatus,
  type MemoryStatusSnapshot,
  type MemorySyncPeerState,
  type MemorySyncPeerStatus,
} from "../../host/memory.ts";
import {
  DREAM_STAGE_ORDER,
  FORBIDDEN_JARGON_PATTERN,
  MEMORY_FORGET_PURGE_PREVIEW,
  MEMORY_FULL_BANNER,
  NEW_PAGE_FOLDER_OPTIONS,
  buildFallbackEffectivePromptPreview,
  buildNewPageTemplate,
  containsForbiddenJargon,
  derivePeerRows,
  deriveStorageMeters,
  describeIndexState,
  describePeerState,
  describeSemanticStatus,
  estimateForgetPurgeScope,
  evaluateFileSize,
  extractMarkdownCurrentLines,
  extractMarkdownHistoryLines,
  fileByteCap,
  filterFilesByOverviewScope,
  formatMemoryBytes,
  formatRelativeMemoryTime,
  formatRunFactsSummary,
  groupEpisodicByMonth,
  groupHistoryRunsByDay,
  groupMemoryFiles,
  isL1MemoryFile,
  needsShrinkConfirmation,
  parseUnifiedDiff,
  stripNoisyFrontmatterDiffLines,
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

describe("groupHistoryRunsByDay local calendar", () => {
  afterEach(() => vi.unstubAllEnvs());

  const run = (runId: string, at: string): MemoryHistoryRun => ({
    runId, kind: "edit", at, actor: "ui", deviceId: "mbp", summary: "Edited USER.md", revertible: true, files: [],
  });

  it("splits runs at local midnight", () => {
    vi.stubEnv("TZ", "Asia/Seoul");
    const groups = groupHistoryRunsByDay(
      [run("before", "2026-12-01T14:30:00Z"), run("after", "2026-12-01T15:30:00Z")],
      Date.parse("2026-12-01T16:00:00Z"),
    );
    expect(groups.map((g) => [g.dayKey, g.label, g.runs.map((r) => r.runId)])).toEqual([
      ["2026-12-02", "Today · Dec 2, 2026", ["after"]],
      ["2026-12-01", "Yesterday · Dec 1, 2026", ["before"]],
    ]);
  });

  it("names the previous calendar day Yesterday after a 25-hour day", () => {
    vi.stubEnv("TZ", "America/New_York");
    // 23:30 on 2026-11-01, the day the clocks go back: 24 hours earlier is still November 1.
    const groups = groupHistoryRunsByDay([run("oct", "2026-10-31T16:00:00Z")], Date.parse("2026-11-02T04:30:00Z"));
    expect(groups.map((g) => g.label)).toEqual(["Yesterday · Oct 31, 2026"]);
  });

  it("keeps a run with an unreadable time under its raw date", () => {
    expect(groupHistoryRunsByDay([run("raw", "not-a-date")], 0).map((g) => g.dayKey)).toEqual(["not-a-date"]);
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

    expect(groups.map((g) => g.id)).toEqual(["core", "projects", "external", "threads", "conflicts", "other"]);
    expect(groups[0]?.files.map((f) => f.path)).toEqual(["USER.md", "MEMORY.md", "TAXONOMY.md"]);
    expect(groups[4]?.isConflictGroup).toBe(true);
    expect(groups[1]?.files.map((f) => f.path)).toEqual(["projects/a.md", "projects/z.md"]);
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
  it("uses the global 16 MiB history cap regardless of file count", () => {
    for (const fileCount of [0, 1, 100]) {
      const history = deriveStorageMeters(makeStatus({ fileCount })).bars.find((bar) => bar.id === "history");
      expect(history?.capBytes).toBe(16 * 1024 * 1024);
      expect(history?.percent).toBe(13);
    }
  });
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

    const remoteDisabledRows = derivePeerRows([
      {
        deviceId: "dev-off",
        nodeId: "node-off",
        name: "Work Mac",
        state: "disabled",
        lastSeenAt: "2026-12-01T14:30:00Z",
        pendingOps: 3,
        snapshotNeeded: true,
        lastError: "Remote machine has Memory Sync disabled",
      },
    ]);
    expect(remoteDisabledRows[0]?.tone).toBe("muted");
    expect(remoteDisabledRows[0]?.syncSummary).toBe("Remote machine has Memory Sync disabled");
    expect(remoteDisabledRows[0]?.errorText).toBeNull();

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

describe("Memory v2 viewModel helpers (scope, episodic months, diff, history runs, semantic, prompt preview, purge scope)", () => {
  const entry = (path: string, kind: MemoryFileEntry["kind"] = "concept"): MemoryFileEntry => ({
    path,
    kind,
    bytes: 140,
    revision: "rev-1",
    updatedAt: "2026-12-02T04:00:00Z",
    synced: true,
    virtualMerged: false,
    hasConflict: false,
  });

  it("filters by overview scope, groups v2 folders (Machines, Companies, Bots), and hides empty folders", () => {
    const files = [
      entry("USER.md", "l1"),
      entry("machines/mac-studio.md", "concept"),
      entry("companies/lidge.md", "concept"),
      entry("bots/main/MEMORY.md", "agent"),
      entry("bots/ops/MEMORY.md", "agent"),
    ];

    const allGroups = groupMemoryFiles(files);
    expect(allGroups.map((g) => [g.id, g.label])).toEqual([
      ["core", "Me"],
      ["people", "People & Orgs"],
      ["external", "External Sources"],
      ["machines", "Machines"],
      ["bots", "Bots"],
    ]);

    const shared = filterFilesByOverviewScope(files, "shared");
    expect(shared.map((f) => f.path)).toEqual(["USER.md", "machines/mac-studio.md", "companies/lidge.md"]);

    const mainBot = groupMemoryFiles(files, "bot:main");
    expect(mainBot.map((g) => g.id)).toEqual(["bots"]);
    expect(mainBot[0]?.files.map((f) => f.path)).toEqual(["bots/main/MEMORY.md"]);
  });

  it("groups episodic notes by descending month and builds canonical new page templates", () => {
    const groups = groupEpisodicByMonth([
      entry("USER.md", "l1"),
      entry("episodic/2026-11-30-release.md", "episodic"),
      entry("episodic/2026-12-01/macbook-pro-main.md", "episodic"),
      entry("episodic/2026-12-02/mac-studio.md", "episodic"),
    ]);
    expect(groups.map((g) => [g.monthKey, g.label])).toEqual([
      ["2026-12", "Dec 2026"],
      ["2026-11", "Nov 2026"],
    ]);
    expect(groups[0]?.files.map((f) => f.path)).toEqual([
      "episodic/2026-12-02/mac-studio.md",
      "episodic/2026-12-01/macbook-pro-main.md",
    ]);

    expect(NEW_PAGE_FOLDER_OPTIONS.map((o) => o.prefix)).toEqual([
      "projects/",
      "machines/",
      "companies/",
      "people/",
      "concepts/",
      "sites/",
      "agent/",
      "bots/",
      "entities/",
      "work/",
      "playbooks/",
      "tasks/",
    ]);
    const tpl = buildNewPageTemplate("machines/mini.md", "Mac Mini", "2026-12-02T09:00:00Z");
    expect(tpl).toContain("kind: machine");
    expect(tpl).toContain("## Current");
    expect(tpl).toContain("## History");
    expect(tpl).toContain("[2026-12-02] Page created.");
    expect(tpl).not.toContain("—");
    expect(extractMarkdownCurrentLines(tpl)).toEqual([]);
  });

  it("extracts ## Current bullets, strips noisy updated: frontmatter diff churn, and parses word-level unified diffs", () => {
    const md = [
      "# Machine",
      "## Current",
      "<!-- fact:a observed:2026-12-02 -->",
      "- Primary build host on Tailscale.",
      "* Runs Bekko a8m locally.",
      "## History",
      "- [2026-11-20] Old note.",
    ].join("\n");
    expect(extractMarkdownCurrentLines(md)).toEqual([
      { id: "current-line-4", text: "Primary build host on Tailscale." },
      { id: "current-line-5", text: "Runs Bekko a8m locally." },
    ]);

    const diff = [
      "--- a/machines/mac-studio.md",
      "+++ b/machines/mac-studio.md",
      "@@ -2,4 +2,4 @@",
      " title: Mac Studio",
      "-updated: 2026-12-01T12:00:00Z",
      "+updated: 2026-12-02T04:00:00Z",
      " provenance: user",
      "@@ -10,2 +10,2 @@",
      "-Primary build machine on local network.",
      "+Primary heavy build machine on Tailscale.",
    ].join("\n");

    const stripped = stripNoisyFrontmatterDiffLines(diff);
    expect(stripped.hiddenLineCount).toBe(2);
    expect(stripped.filteredDiff).not.toContain("updated:");
    expect(stripped.filteredDiff).toContain("Tailscale");

    const rows = parseUnifiedDiff(stripped.filteredDiff);
    const removeRow = rows.find((r) => r.kind === "remove");
    const addRow = rows.find((r) => r.kind === "add");
    expect(removeRow?.gutter).toBe("-");
    expect(addRow?.gutter).toBe("+");
    expect(removeRow?.spans.some((s) => !s.changed && s.text.includes("Primary"))).toBe(true);
    expect(removeRow?.spans.some((s) => s.changed && s.text.includes("local"))).toBe(true);
    expect(addRow?.spans.some((s) => s.changed && s.text.includes("Tailscale"))).toBe(true);
    expect(rows.some((r) => r.kind === "hunk" && r.gutter === "@@")).toBe(true);
  });

  it("groups history runs by day with Today/Yesterday labels, formats fact counts, and checks all semantic labels against FORBIDDEN_JARGON_PATTERN", () => {
    // Fixtures are wall-clock times on this machine, so the labels hold in every time zone.
    const localIso = (day: number, hour: number) => new Date(2026, 11, day, hour).toISOString();
    const runs: MemoryHistoryRun[] = [
      {
        runId: "r-today",
        kind: "dreaming",
        at: localIso(2, 4),
        actor: "dream",
        deviceId: "mac-studio",
        summary: "Fallback summary",
        revertible: true,
        files: [
          {
            pageId: "p1",
            path: "machines/mac-studio.md",
            beforeRevision: "rev-1",
            afterRevision: "rev-2",
            unifiedDiff: "",
            factsAdded: 3,
            factsMovedToHistory: 1,
            factsRemoved: 0,
          },
        ],
      },
      {
        runId: "r-yest",
        kind: "extraction",
        at: localIso(1, 18),
        actor: "agent",
        deviceId: "mbp",
        summary: "Appended 4 notes",
        revertible: true,
        files: [],
      },
      {
        runId: "r-old",
        kind: "edit",
        at: localIso(0, 10),
        actor: "ui",
        deviceId: "mbp",
        summary: "Edited USER.md",
        revertible: true,
        files: [],
      },
    ];

    const nowMs = Date.parse(localIso(2, 9));
    const dayGroups = groupHistoryRunsByDay(runs, nowMs);
    expect(dayGroups.map((g) => g.label)).toEqual([
      "Today · Dec 2, 2026",
      "Yesterday · Dec 1, 2026",
      "Nov 30, 2026",
    ]);
    for (const g of dayGroups) {
      expect(g.label).not.toContain("—");
      expect(FORBIDDEN_JARGON_PATTERN.test(g.label)).toBe(false);
    }

    expect(formatRunFactsSummary(runs[0]!)).toBe("+3 facts added, 1 moved to History, 0 removed");
    expect(formatRunFactsSummary(runs[1]!)).toBe("Appended 4 notes");
    expect(DREAM_STAGE_ORDER).toEqual(["collect", "consolidate", "gate", "commit"]);

    const states: readonly MemorySemanticState[] = [
      "ready_warm",
      "ready_unloaded",
      "downloading",
      "not_downloaded",
      "fallback_fts_only",
      "disabled",
      "error",
    ];
    const labels: string[] = [];
    for (const state of states) {
      const sem: MemorySemanticStatus = {
        enabled: state !== "disabled",
        state,
        modelId: "hotchpotch/bekko-embedding-v1-a8m",
        ...(state === "downloading" ? { downloadPercent: 42 } : {}),
        indexedChunks: 10,
        staleFiles: 0,
        ramBytes: 89 * 1024 * 1024,
        ...(state === "error" ? { error: "Network proxy blocked download" } : {}),
      };
      const desc = describeSemanticStatus(sem);
      labels.push(desc.label);
      expect(FORBIDDEN_JARGON_PATTERN.test(desc.label)).toBe(false);
      expect(FORBIDDEN_JARGON_PATTERN.test(desc.detail)).toBe(false);
      expect(desc.label).not.toContain("—");
      expect(desc.detail).not.toContain("—");
    }
    expect(labels).toEqual([
      "Ready · Warm",
      "Ready · Idle",
      "Downloading 42%",
      "Not downloaded",
      "Keyword search only",
      "Disabled",
      "Error",
    ]);
    expect(FORBIDDEN_JARGON_PATTERN.test(MEMORY_FORGET_PURGE_PREVIEW)).toBe(false);
    expect(MEMORY_FORGET_PURGE_PREVIEW).not.toContain("—");
  });

  it("builds fallback Effective Prompt preview and estimates Permanent Forget purge scope", () => {
    const files = [
      entry("USER.md", "l1"),
      entry("MEMORY.md", "l1"),
      entry("bots/main/MEMORY.md", "agent"),
      entry("conflicts/user-md/1-mac.md", "conflict"),
    ];
    const docs = {
      "USER.md": "- Prefers concise answers.",
      "MEMORY.md": "- Always run tests.",
      "bots/main/MEMORY.md": "- Bot-only checklist.",
    };

    const preview = buildFallbackEffectivePromptPreview(files, docs, {
      botId: "main",
      excludeSharedMemory: true,
    });
    expect(preview.excludeSharedMemory).toBe(true);
    expect(preview.l1Hash).toBe("");
    expect(preview.slots.find((s) => s.slot === "user")?.included).toBe(false);
    expect(preview.slots.find((s) => s.slot === "bot")?.included).toBe(true);
    expect(preview.slots.find((s) => s.slot === "taxonomy")?.included).toBe(false);
    expect(preview.rendered).toContain("Bot-only checklist.");
    expect(preview.rendered).not.toContain("Prefers concise answers.");

    const v2Status: MemoryStatusSnapshot = {
      ...makeStatus({
        sync: {
          ...makeStatus().sync,
          peers: [
            { deviceId: "d1", name: "Mac Studio", state: "caught_up", pendingOps: 0, snapshotNeeded: false },
            { deviceId: "d2", name: "Laptop", state: "error", pendingOps: 2, snapshotNeeded: false },
          ],
        },
      }),
      hasGitDir: true,
    };
    const scope = estimateForgetPurgeScope(
      { path: "USER.md", historyVersionCount: 4 },
      files,
      v2Status,
    );
    expect(scope).toEqual({
      fileCount: 2,
      historyVersionCount: 4,
      syncedDeviceCount: 2,
      totalDeviceCount: 3,
      hasGitDir: true,
    });
  });
});
