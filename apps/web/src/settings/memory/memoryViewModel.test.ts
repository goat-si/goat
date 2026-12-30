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

const MB = 1024 * 1024;

type StatusOverrides = Omit<Partial<MemoryStatusSnapshot>, "budget" | "sync"> & {
  budget?: Partial<MemoryStatusSnapshot["budget"]>;
  sync?: Partial<MemoryStatusSnapshot["sync"]>;
};

function makeStatus(overrides: StatusOverrides = {}): MemoryStatusSnapshot {
  const { budget, sync, ...rest } = overrides;
  return {
    enabled: true, syncEnabled: true, deviceId: "macbook-pro", fileCount: 10, conflictCount: 0, tombstoneCount: 0,
    indexState: "ready", updatedAt: "2026-12-01T15:00:00Z",
    budget: {
      filesBytes: 18 * MB, filesTargetBytes: MEMORY_FILES_TARGET_BYTES, filesHardBytes: MEMORY_FILES_HARD_BYTES,
      historyBytes: 2 * MB, indexBytes: 2 * MB, syncJournalBytes: 1 * MB,
      syncJournalTargetBytes: MEMORY_SYNC_JOURNAL_TARGET_BYTES, syncJournalHardBytes: MEMORY_SYNC_JOURNAL_HARD_BYTES,
      inboxOps: 0, inboxBytes: 0, overTarget: false, overHardCap: false,
      ...budget,
    },
    sync: { enabled: true, protocolVersion: 1, localSeq: 42, journalOps: 42, journalBytes: 1 * MB, inboxOps: 0, snapshotNeeded: false, peers: [], ...sync },
    ...rest,
  };
}

const makeEntry = (path: string, kind: MemoryFileEntry["kind"] = "concept"): MemoryFileEntry => ({
  path, kind, bytes: 140, revision: "rev-1", updatedAt: "2026-12-02T04:00:00Z",
  synced: kind !== "thread", virtualMerged: false, hasConflict: false,
});

const makeRun = (runId: string, at: string, overrides: Partial<MemoryHistoryRun> = {}): MemoryHistoryRun => ({
  runId, kind: "edit", at, actor: "ui", deviceId: "mbp", summary: "Edited USER.md", revertible: true, files: [], ...overrides,
});

describe("memoryViewModel sizing and shrink helpers", () => {
  it("measures multi-byte UTF-8 accurately and enforces L1 (8 KB), page (64 KB), and episodic (256 KB) caps", () => {
    for (const [s, len] of [["abc", 3], ["こんにちは", 15], ["🚀", 4]] as const) expect(utf8ByteLength(s)).toBe(len);
    for (const [p, l1] of [["USER.md", true], ["MEMORY.md", true], ["TAXONOMY.md", true], ["projects/goat2.md", false]] as const) {
      expect(isL1MemoryFile(p)).toBe(l1);
    }
    expect(fileByteCap("USER.md")).toBe(MEMORY_L1_FILE_MAX_BYTES);
    expect(fileByteCap("projects/goat2.md")).toBe(MEMORY_PAGE_MAX_BYTES);
    expect(fileByteCap("episodic/2026-12-01.md")).toBe(MEMORY_EPISODIC_SHARD_MAX_BYTES);

    expect(evaluateFileSize("USER.md", "🚀".repeat(2050))).toMatchObject({
      bytes: 8200, overCap: true, overByBytes: 8, errorText: "Too long by 8 B",
    });
    expect(evaluateFileSize("projects/goat2.md", "a".repeat(1024))).toMatchObject({
      overCap: false, errorText: null, label: "1 KB / 64 KB",
    });
  });

  it("matches goat2-memory >4 KiB and >50% drop shrink gate exactly", () => {
    const aboveGate = "a".repeat(MEMORY_SHRINK_GATE_MIN_BYTES + 100);
    expect(needsShrinkConfirmation(aboveGate, "a".repeat(1000))).toBe(true);
    expect(needsShrinkConfirmation(aboveGate, "a".repeat(2100))).toBe(false);
    expect(needsShrinkConfirmation("a".repeat(MEMORY_SHRINK_GATE_MIN_BYTES), "")).toBe(false);
  });

  it("formats bytes and relative timestamps cleanly", () => {
    for (const [bytes, text] of [[0, "0 B"], [512, "512 B"], [1536, "1.5 KB"], [32 * MB, "32 MB"], [64 * MB, "64 MB"]] as const) {
      expect(formatMemoryBytes(bytes)).toBe(text);
    }
    const nowMs = Date.parse("2026-12-01T15:00:00Z");
    for (const [ts, label] of [
      [null, "Never"], ["2026-12-01T14:59:40Z", "Just now"], ["2026-12-01T14:45:00Z", "15m ago"],
      ["2026-12-01T12:00:00Z", "3h ago"], ["2026-11-28T15:00:00Z", "3d ago"], ["2026-09-01T15:00:00Z", "2026-09-01"],
    ] as const) {
      expect(formatRelativeMemoryTime(ts, nowMs)).toBe(label);
    }
  });
});

describe("groupHistoryRunsByDay local calendar", () => {
  afterEach(() => vi.unstubAllEnvs());

  it("splits runs at local midnight", () => {
    vi.stubEnv("TZ", "Asia/Seoul");
    const groups = groupHistoryRunsByDay(
      [makeRun("before", "2026-12-01T14:30:00Z"), makeRun("after", "2026-12-01T15:30:00Z")],
      Date.parse("2026-12-01T16:00:00Z"),
    );
    expect(groups.map((g) => [g.dayKey, g.label, g.runs.map((r) => r.runId)])).toEqual([
      ["2026-12-02", "Today · Dec 2, 2026", ["after"]],
      ["2026-12-01", "Yesterday · Dec 1, 2026", ["before"]],
    ]);
  });

  it("names the previous calendar day Yesterday after a 25-hour day", () => {
    vi.stubEnv("TZ", "America/New_York");
    const groups = groupHistoryRunsByDay([makeRun("oct", "2026-10-31T16:00:00Z")], Date.parse("2026-11-02T04:30:00Z"));
    expect(groups.map((g) => g.label)).toEqual(["Yesterday · Oct 31, 2026"]);
  });

  it("keeps a run with an unreadable time under its raw date", () => {
    expect(groupHistoryRunsByDay([makeRun("raw", "not-a-date")], 0).map((g) => g.dayKey)).toEqual(["not-a-date"]);
  });
});

describe("groupMemoryFiles, extractMarkdownHistoryLines, and summarizeHistoryEntry", () => {
  it("groups files in canonical order with Core first, Conflicts highlighted, and sorted children", () => {
    const groups = groupMemoryFiles([
      makeEntry("threads/b.md", "thread"),
      makeEntry("TAXONOMY.md", "l1"),
      makeEntry("conflicts/user-md/1764598080000-0-mac.md", "conflict"),
      makeEntry("projects/z.md", "project"),
      makeEntry("USER.md", "l1"),
      makeEntry("projects/a.md", "project"),
      makeEntry("MEMORY.md", "l1"),
      makeEntry("misc-note.md", "concept"),
    ]);
    expect(groups.map((g) => g.id)).toEqual(["core", "projects", "external", "threads", "conflicts", "other"]);
    expect(groups[0]?.files.map((f) => f.path)).toEqual(["USER.md", "MEMORY.md", "TAXONOMY.md"]);
    expect(groups[4]?.isConflictGroup).toBe(true);
    expect(groups[1]?.files.map((f) => f.path)).toEqual(["projects/a.md", "projects/z.md"]);
  });

  it("extracts bullet and numbered entries under ## History and summarizes MemoryHistoryEntry cleanly", () => {
    const markdown = [
      "# User Preferences", "- Not a history item", "", "## History",
      "- 2026-11-28: First entry", "* 2026-11-29: Second entry", "1. 2026-11-30: Third entry",
      "", "## Notes", "- Should not be included",
    ].join("\n");
    expect(extractMarkdownHistoryLines(markdown)).toEqual([
      { id: "history-line-5", text: "2026-11-28: First entry" },
      { id: "history-line-6", text: "2026-11-29: Second entry" },
      { id: "history-line-7", text: "2026-11-30: Third entry" },
    ]);
    expect(summarizeHistoryEntry({ revision: "rev-2", at: "2026-12-01T12:00:00Z", actor: "ui", content: "# Heading\n- Prefers concise summaries.\n" }))
      .toBe("Prefers concise summaries.");
  });
});

describe("deriveStorageMeters, peers, index state, and jargon guard", () => {
  it("uses the global 16 MiB history cap regardless of file count", () => {
    for (const fileCount of [0, 1, 100]) {
      expect(deriveStorageMeters(makeStatus({ fileCount })).bars.find((b) => b.id === "history"))
        .toMatchObject({ capBytes: 16 * MB, percent: 13 });
    }
  });

  it("labels all four storage meters cleanly, shows amber warn over 32 MB target, and full banner at 64 MB budget", () => {
    const normal = deriveStorageMeters(makeStatus());
    expect(normal.bars.map((b) => b.label)).toEqual(["Memory files", "Change history", "Search index", "Sync queue"]);
    expect(normal).toMatchObject({ isBudgetFull: false, fullBannerText: null });
    expect(normal.bars[0]?.tone).toBe("normal");

    const overTarget = deriveStorageMeters(makeStatus({ fileCount: 42, budget: { filesBytes: 40 * MB, overTarget: true, overHardCap: false } }));
    expect(overTarget.bars[0]?.tone).toBe("warn");
    expect(overTarget.isBudgetFull).toBe(false);

    const full = deriveStorageMeters(makeStatus({ fileCount: 80, budget: { filesBytes: MEMORY_FILES_HARD_BYTES, overTarget: true, overHardCap: true } }));
    expect(full.bars[0]?.tone).toBe("full");
    expect(full).toMatchObject({ isBudgetFull: true, fullBannerText: MEMORY_FULL_BANNER });
  });

  it("describes all 7 peer states and all 4 index states in plain language without forbidden jargon", () => {
    const allStates: readonly MemorySyncPeerState[] = ["caught_up", "idle", "connecting", "syncing", "snapshot_required", "error", "disabled"];
    const peers: MemorySyncPeerStatus[] = allStates.map((state, idx) => ({
      deviceId: `dev-${idx}`, nodeId: `node-${idx}`, name: `Device ${idx}`, state,
      lastSeenAt: "2026-12-01T14:30:00Z", lastSyncedAt: "2026-12-01T14:30:00Z",
      pendingOps: state === "syncing" ? 5 : 0, snapshotNeeded: state === "snapshot_required",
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

    const remoteDisabled = derivePeerRows([{
      deviceId: "dev-off", nodeId: "node-off", name: "Work Mac", state: "disabled",
      lastSeenAt: "2026-12-01T14:30:00Z", pendingOps: 3, snapshotNeeded: true,
      lastError: "Remote machine has Memory Sync disabled",
    }]);
    expect(remoteDisabled[0]).toMatchObject({ tone: "muted", syncSummary: "Remote machine has Memory Sync disabled", errorText: null });

    expect(describeIndexState("ready")).toEqual({ label: "Ready", isBuilding: false, isError: false, errorText: null });
    expect(describeIndexState("building").isBuilding).toBe(true);
    expect(describeIndexState("stale").label).toBe("Needs refresh");
    expect(describeIndexState("error", "Corrupt index")).toEqual({ label: "Needs rebuild", isBuilding: false, isError: true, errorText: "Corrupt index" });

    const degradedMeters = deriveStorageMeters(makeStatus({
      fileCount: 50, indexState: "building",
      budget: { filesBytes: MEMORY_FILES_HARD_BYTES, overTarget: true, overHardCap: true, syncJournalBytes: 24 * MB },
      sync: { snapshotNeeded: true, peers },
    }));
    const allStrings = [
      ...degradedMeters.bars.flatMap((b) => [b.label, b.detail]),
      ...(degradedMeters.fullBannerText ? [degradedMeters.fullBannerText] : []),
      ...rows.flatMap((r) => [r.stateLabel, r.syncSummary, r.lastSyncLabel, ...(r.errorText ? [r.errorText] : [])]),
    ];
    for (const text of allStrings) expect(containsForbiddenJargon(text), `Unexpected jargon in "${text}"`).toBe(false);
    for (const jargon of ["Sync journal size", "Vector index", "HLC clock skew", "LWW merge"]) {
      expect(containsForbiddenJargon(jargon)).toBe(true);
    }
  });
});

describe("Memory v2 viewModel helpers (scope, episodic months, diff, history runs, semantic, prompt preview, purge scope)", () => {
  it("filters by overview scope, groups v2 folders (Machines, Companies, Bots), and hides empty folders", () => {
    const files = [
      makeEntry("USER.md", "l1"), makeEntry("machines/mac-studio.md"), makeEntry("companies/lidge.md"),
      makeEntry("bots/main/MEMORY.md", "agent"), makeEntry("bots/ops/MEMORY.md", "agent"),
    ];
    expect(groupMemoryFiles(files).map((g) => [g.id, g.label])).toEqual([
      ["core", "Me"], ["people", "People & Orgs"], ["external", "External Sources"], ["machines", "Machines"], ["bots", "Bots"],
    ]);
    expect(filterFilesByOverviewScope(files, "shared").map((f) => f.path)).toEqual(["USER.md", "machines/mac-studio.md", "companies/lidge.md"]);
    const mainBot = groupMemoryFiles(files, "bot:main");
    expect(mainBot.map((g) => g.id)).toEqual(["bots"]);
    expect(mainBot[0]?.files.map((f) => f.path)).toEqual(["bots/main/MEMORY.md"]);
  });

  it("groups episodic notes by descending month and builds canonical new page templates", () => {
    const groups = groupEpisodicByMonth([
      makeEntry("USER.md", "l1"), makeEntry("episodic/2026-11-30-release.md", "episodic"),
      makeEntry("episodic/2026-12-01/macbook-pro-main.md", "episodic"), makeEntry("episodic/2026-12-02/mac-studio.md", "episodic"),
    ]);
    expect(groups.map((g) => [g.monthKey, g.label])).toEqual([["2026-12", "Dec 2026"], ["2026-11", "Nov 2026"]]);
    expect(groups[0]?.files.map((f) => f.path)).toEqual(["episodic/2026-12-02/mac-studio.md", "episodic/2026-12-01/macbook-pro-main.md"]);
    expect(NEW_PAGE_FOLDER_OPTIONS.map((o) => o.prefix)).toEqual([
      "projects/", "machines/", "companies/", "people/", "concepts/", "sites/",
      "agent/", "bots/", "entities/", "work/", "playbooks/", "tasks/",
    ]);
    const tpl = buildNewPageTemplate("machines/mini.md", "Mac Mini", "2026-12-02T09:00:00Z");
    for (const part of ["kind: machine", "## Current", "## History", "[2026-12-02] Page created."]) expect(tpl).toContain(part);
    expect(tpl).not.toContain("—");
    expect(extractMarkdownCurrentLines(tpl)).toEqual([]);
  });

  it("extracts ## Current bullets, strips noisy updated: frontmatter diff churn, and parses word-level unified diffs", () => {
    const md = [
      "# Machine", "## Current", "<!-- fact:a observed:2026-12-02 -->",
      "- Primary build host on Tailscale.", "* Runs Bekko a8m locally.", "## History", "- [2026-11-20] Old note.",
    ].join("\n");
    expect(extractMarkdownCurrentLines(md)).toEqual([
      { id: "current-line-4", text: "Primary build host on Tailscale." },
      { id: "current-line-5", text: "Runs Bekko a8m locally." },
    ]);

    const diff = [
      "--- a/machines/mac-studio.md", "+++ b/machines/mac-studio.md", "@@ -2,4 +2,4 @@",
      " title: Mac Studio", "-updated: 2026-12-01T12:00:00Z", "+updated: 2026-12-02T04:00:00Z", " provenance: user",
      "@@ -10,2 +10,2 @@", "-Primary build machine on local network.", "+Primary heavy build machine on Tailscale.",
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
    const localIso = (day: number, hour: number) => new Date(2026, 11, day, hour).toISOString();
    const runs: MemoryHistoryRun[] = [
      makeRun("r-today", localIso(2, 4), {
        kind: "dreaming", actor: "dream", deviceId: "mac-studio", summary: "Fallback summary",
        files: [{ pageId: "p1", path: "machines/mac-studio.md", beforeRevision: "rev-1", afterRevision: "rev-2", unifiedDiff: "", factsAdded: 3, factsMovedToHistory: 1, factsRemoved: 0 }],
      }),
      makeRun("r-yest", localIso(1, 18), { kind: "extraction", actor: "agent", summary: "Appended 4 notes" }),
      makeRun("r-old", localIso(0, 10)),
    ];

    const dayGroups = groupHistoryRunsByDay(runs, Date.parse(localIso(2, 9)));
    expect(dayGroups.map((g) => g.label)).toEqual(["Today · Dec 2, 2026", "Yesterday · Dec 1, 2026", "Nov 30, 2026"]);
    for (const g of dayGroups) {
      expect(g.label).not.toContain("—");
      expect(FORBIDDEN_JARGON_PATTERN.test(g.label)).toBe(false);
    }
    expect(formatRunFactsSummary(runs[0]!)).toBe("+3 facts added, 1 moved to History, 0 removed");
    expect(formatRunFactsSummary(runs[1]!)).toBe("Appended 4 notes");
    expect(DREAM_STAGE_ORDER).toEqual(["collect", "consolidate", "gate", "commit"]);

    const states: readonly MemorySemanticState[] = ["ready_warm", "ready_unloaded", "downloading", "not_downloaded", "fallback_fts_only", "disabled", "error"];
    const labels = states.map((state) => {
      const sem: MemorySemanticStatus = {
        enabled: state !== "disabled", state, modelId: "hotchpotch/bekko-embedding-v1-a8m",
        indexedChunks: 10, staleFiles: 0, ramBytes: 89 * MB,
        ...(state === "downloading" ? { downloadPercent: 42 } : {}),
        ...(state === "error" ? { error: "Network proxy blocked download" } : {}),
      };
      const desc = describeSemanticStatus(sem);
      for (const s of [desc.label, desc.detail]) {
        expect(FORBIDDEN_JARGON_PATTERN.test(s)).toBe(false);
        expect(s).not.toContain("—");
      }
      return desc.label;
    });
    expect(labels).toEqual(["Ready · Warm", "Ready · Idle", "Downloading 42%", "Not downloaded", "Keyword search only", "Disabled", "Error"]);
    expect(FORBIDDEN_JARGON_PATTERN.test(MEMORY_FORGET_PURGE_PREVIEW)).toBe(false);
    expect(MEMORY_FORGET_PURGE_PREVIEW).not.toContain("—");
  });

  it("builds fallback Effective Prompt preview and estimates Permanent Forget purge scope", () => {
    const files = [
      makeEntry("USER.md", "l1"), makeEntry("MEMORY.md", "l1"),
      makeEntry("bots/main/MEMORY.md", "agent"), makeEntry("conflicts/user-md/1-mac.md", "conflict"),
    ];
    const preview = buildFallbackEffectivePromptPreview(
      files,
      { "USER.md": "- Prefers concise answers.", "MEMORY.md": "- Always run tests.", "bots/main/MEMORY.md": "- Bot-only checklist." },
      { botId: "main", excludeSharedMemory: true },
    );
    expect(preview).toMatchObject({ excludeSharedMemory: true, l1Hash: "" });
    expect(preview.slots.find((s) => s.slot === "user")?.included).toBe(false);
    expect(preview.slots.find((s) => s.slot === "bot")?.included).toBe(true);
    expect(preview.slots.find((s) => s.slot === "taxonomy")?.included).toBe(false);
    expect(preview.rendered).toContain("Bot-only checklist.");
    expect(preview.rendered).not.toContain("Prefers concise answers.");

    const v2Status = makeStatus({
      hasGitDir: true,
      sync: {
        peers: [
          { deviceId: "d1", name: "Mac Studio", state: "caught_up", pendingOps: 0, snapshotNeeded: false },
          { deviceId: "d2", name: "Laptop", state: "error", pendingOps: 2, snapshotNeeded: false },
        ],
      },
    });
    expect(estimateForgetPurgeScope({ path: "USER.md", historyVersionCount: 4 }, files, v2Status)).toEqual({
      fileCount: 2, historyVersionCount: 4, syncedDeviceCount: 2, totalDeviceCount: 3, hasGitDir: true,
    });
  });
});
