// Seed fixtures and helpers for FakeMemory scenes (Settings > Memory + Pen 2 sync).
import {
  MEMORY_BOT_L1_MAX_CHARS,
  MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
  MEMORY_EPISODIC_SHARD_MAX_BYTES,
  MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_L1_FILES,
  MEMORY_PAGE_MAX_BYTES,
  MEMORY_RULES_L1_MAX_CHARS,
  MEMORY_SEARCH_DEFAULT_LIMIT,
  MEMORY_SEARCH_MAX_LIMIT,
  MEMORY_USER_L1_MAX_CHARS,
  type MemoryEffectivePromptPreview,
  type MemoryEffectivePromptSlot,
  type MemoryFileEntry,
  type MemoryFileKind,
  type MemoryHistoryEntry,
  type MemoryHistoryRun,
  type MemoryIncompleteReason,
  type MemoryIndexState,
  type MemoryScope,
  type MemorySearchHit,
  type MemorySearchResult,
  type MemorySemanticStatus,
  type MemorySyncPeerState,
  type MemorySyncPeerStatus,
} from "./memory.ts";

export interface FakeMemoryFile {
  path: string;
  kind: MemoryFileKind;
  content: string;
  revision: string;
  revisionNumber: number;
  updatedAt: string;
  synced: boolean;
  virtualMerged: boolean;
  provenance?: string;
  history: MemoryHistoryEntry[];
}

const UTF8_ENCODER = new TextEncoder();
const L1_SET: ReadonlySet<string> = new Set<string>(MEMORY_L1_FILES);

export function utf8Bytes(text: string): number {
  return UTF8_ENCODER.encode(text).byteLength;
}

export function slugifyPath(path: string): string {
  return path.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

const LABEL_SUMMARY_MAX_CHARS = 120;

/** The `memory_list_files` entry the fake host serves for `file`. */
export function fakeMemoryFileEntry(file: FakeMemoryFile, hasConflict: boolean): MemoryFileEntry {
  const entityKind = file.kind === "entity" ? /^---\nkind:\s*(\w+)/.exec(file.content)?.[1] : undefined;
  return {
    path: file.path,
    kind: file.kind,
    bytes: utf8Bytes(file.content),
    revision: file.revision,
    updatedAt: file.updatedAt,
    synced: file.synced,
    virtualMerged: file.virtualMerged,
    hasConflict,
    ...(file.provenance !== undefined ? { provenance: file.provenance } : {}),
    ...(entityKind ? { entityKind } : {}),
    ...deriveFakeMemoryLabels(file.content),
  };
}

/**
 * Human labels the real host derives for a memory page (goat2_memory::labels): frontmatter
 * `title:`/`name:` or the first `# ` heading, and the first bullet as a short summary.
 */
export function deriveFakeMemoryLabels(content: string): {
  readonly title?: string;
  readonly summary?: string;
} {
  const lines = content.replace(/\r\n?/g, "\n").split("\n");
  let index = 0;
  let title = "";
  if ((lines[0] ?? "").trim() === "---") {
    const close = lines.findIndex((line, idx) => idx > 0 && line.trim() === "---");
    if (close > 0) {
      for (const line of lines.slice(1, close)) {
        const match = /^(title|name):\s*(.+)$/.exec(line);
        if (match && title.length === 0) title = (match[2] ?? "").trim();
      }
      index = close + 1;
    }
  }
  let summary = "";
  for (const line of lines.slice(index)) {
    const heading = /^#\s+(.+)$/.exec(line);
    if (heading && title.length === 0) title = (heading[1] ?? "").trim();
    const bullet = /^\s*[-*+]\s+(.+)$/.exec(line);
    if (bullet && summary.length === 0) {
      summary = (bullet[1] ?? "").replace(/<!--[\s\S]*?-->/g, "").trim();
    }
  }
  if (summary.length > LABEL_SUMMARY_MAX_CHARS) {
    summary = `${summary.slice(0, LABEL_SUMMARY_MAX_CHARS - 1).trimEnd()}…`;
  }
  return {
    ...(title.length > 0 ? { title } : {}),
    ...(summary.length > 0 ? { summary } : {}),
  };
}

export function classifyMemoryFileKind(path: string): MemoryFileKind {
  if (L1_SET.has(path)) return "l1";
  const taxonomyPath = path.replace(/^bots\/[^/]+\//, "");
  if (taxonomyPath.startsWith("entities/")) return "entity";
  if (taxonomyPath.startsWith("work/")) return "work";
  if (taxonomyPath.startsWith("playbooks/")) return "playbook";
  if (taxonomyPath.startsWith("tasks/")) return "task";
  if (path.startsWith("machines/")) return "machine";
  if (path.startsWith("companies/")) return "company";
  if (path.startsWith("bots/") && path.includes("/routines/")) return "routine";
  if (path.startsWith("bots/")) return "bot";
  if (path.startsWith("projects/")) return "project";
  if (path.startsWith("concepts/")) return "concept";
  if (path.startsWith("agent/")) return "agent";
  if (path.startsWith("people/")) return "people";
  if (path.startsWith("sites/")) return "site";
  if (path.startsWith("threads/")) return "thread";
  if (path.startsWith("episodic/")) return "episodic";
  if (path.startsWith("conflicts/")) return "conflict";
  return "concept";
}

export function capBytesForKind(kind: MemoryFileKind): number {
  if (kind === "l1") return MEMORY_L1_FILE_MAX_BYTES;
  if (kind === "episodic") return MEMORY_EPISODIC_SHARD_MAX_BYTES;
  return MEMORY_PAGE_MAX_BYTES;
}

export function makeFakeMemoryFile(
  path: string,
  revisionNumber: number,
  updatedAt: string,
  content: string,
  history: MemoryHistoryEntry[],
  opts?: { readonly provenance?: string; readonly synced?: boolean; readonly virtualMerged?: boolean },
): FakeMemoryFile {
  const kind = classifyMemoryFileKind(path);
  return {
    path,
    kind,
    content,
    revision: `rev-${slugifyPath(path)}-${revisionNumber}`,
    revisionNumber,
    updatedAt,
    synced: opts?.synced ?? kind !== "thread",
    virtualMerged: opts?.virtualMerged ?? false,
    ...(opts?.provenance !== undefined ? { provenance: opts.provenance } : {}),
    history,
  };
}

export function seedFakeMemoryFile(
  path: string,
  updatedAt: string,
  actor: string,
  lines: readonly string[],
  historyItems: readonly { readonly at: string; readonly content: string; readonly source?: string }[],
  provenance?: string,
): FakeMemoryFile {
  const slug = slugifyPath(path);
  const fullContent = lines.join("\n");
  const history: MemoryHistoryEntry[] = historyItems.map((item, idx) => {
    const revNum = historyItems.length - idx;
    const prevNum = revNum - 1;
    return {
      revision: `rev-${slug}-${revNum}`,
      ...(prevNum > 0 ? { previousRevision: `rev-${slug}-${prevNum}` } : {}),
      at: item.at,
      actor,
      ...(item.source !== undefined ? { source: item.source } : {}),
      content: item.content,
    };
  });
  return makeFakeMemoryFile(
    path,
    Math.max(1, historyItems.length),
    updatedAt,
    fullContent,
    history,
    provenance !== undefined ? { provenance } : undefined,
  );
}

export function makeFakePeer(
  deviceId: string,
  nodeId: string,
  name: string,
  state: MemorySyncPeerState,
  lastSyncedAt: string | undefined,
  pendingOps: number,
  snapshotNeeded: boolean,
  lastError?: string,
): MemorySyncPeerStatus {
  return {
    deviceId,
    nodeId,
    name,
    state,
    ...(lastSyncedAt !== undefined ? { lastSeenAt: lastSyncedAt, lastSyncedAt } : {}),
    pendingOps,
    snapshotNeeded,
    ...(lastError !== undefined ? { lastError } : {}),
  };
}

export function buildBaseMemoryFiles(): FakeMemoryFile[] {
  return [
    makeFakeMemoryFile("entities/dana.md", 1, "2026-12-01T00:00:00Z", "---\nkind: person\nname: Dana Kim\n---\n# Dana Kim\n\n## Current\n- Advisor.\n", []),
    makeFakeMemoryFile("entities/atlas.md", 1, "2026-12-01T00:00:00Z", "---\nkind: org\nname: Atlas Lab\n---\n# Atlas Lab\n\n## Current\n- Research group.\n", []),
    makeFakeMemoryFile("work/research.md", 1, "2026-12-01T00:00:00Z", "# Research\n\n## Current\n- Prepare the report.\n", []),
    makeFakeMemoryFile("playbooks/review.md", 1, "2026-12-01T00:00:00Z", "# Review\n\n## Current\n- Check the evidence.\n", []),
    makeFakeMemoryFile("tasks/open.md", 1, "2026-12-01T00:00:00Z", "# Tasks\n\n## Current\n- [ ] Submit report (due 2026-12-20)\n\n## History\n- [x] Prepare outline\n", []),
    makeFakeMemoryFile("bots/main/tasks/open.md", 1, "2026-12-01T00:00:00Z", "# Tasks\n\n## Current\n- [ ] Review notes\n", []),
    seedFakeMemoryFile(
      "USER.md",
      "2026-12-01T14:00:00Z",
      "ui",
      [
        "# User Preferences",
        "",
        "- Prefers concise, direct summaries with exact file paths.",
        "- Uses TypeScript strict mode and Vitest for unit checks.",
        "- Keeps daily work on MacBook Pro and heavy builds on Mac Studio.",
        "",
        "## History",
        "- 2026-11-28: Added preference for concise status updates.",
        "- 2026-11-30: Noted Mac Studio as the primary build machine.",
      ],
      [
        {
          at: "2026-11-30T18:15:00Z",
          source: "thread:thread-memory-ui#msg-2",
          content: "2026-11-30: Noted Mac Studio as the primary build machine.",
        },
        {
          at: "2026-11-28T11:30:00Z",
          source: "thread:thread-memory-ui#msg-1",
          content: "2026-11-28: Added preference for concise status updates.",
        },
      ],
    ),
    seedFakeMemoryFile(
      "MEMORY.md",
      "2026-12-01T13:50:00Z",
      "ui",
      [
        "# Core Memory",
        "",
        "- Active repository is GOAT 2 desktop and web client.",
        "- Memory pages are plain Markdown synced across signed-in devices.",
        "- Keep core pages under 8 KB so startup stays fast.",
        "",
        "## History",
        "- 2026-11-27: Recorded GOAT 2 monorepo layout.",
        "- 2026-12-01: Added device sync overview notes.",
      ],
      [{ at: "2026-12-01T13:50:00Z", content: "2026-12-01: Added device sync overview notes." }],
    ),
    seedFakeMemoryFile(
      "TAXONOMY.md",
      "2026-11-29T10:00:00Z",
      "ui",
      [
        "# Memory Folder Guide",
        "",
        "- `projects/`: Repository and product notes.",
        "- `concepts/`: Reusable design principles.",
        "- `agent/`: Assistant working agreements.",
        "- `people/`: Collaborators and contact context.",
        "- `sites/`: Workflows for external tools and services.",
        "- `episodic/`: Time-stamped release and meeting notes.",
        "- `threads/`: Summaries linked to past conversations.",
        "",
        "## History",
        "- 2026-11-29: Established default folder taxonomy.",
      ],
      [{ at: "2026-11-29T10:00:00Z", content: "2026-11-29: Established default folder taxonomy." }],
    ),
    seedFakeMemoryFile(
      "projects/goat2.md",
      "2026-12-01T12:30:00Z",
      "agent:codex",
      [
        "# GOAT 2",
        "",
        "- Web client lives in `apps/web` with Vitest and Playwright coverage.",
        "- Quality ratchets block non-null assertions and `any` casts.",
        "",
        "## History",
        "- 2026-12-01: Documented ratchet check command `pnpm check:ratchets`.",
      ],
      [{ at: "2026-12-01T12:30:00Z", content: "2026-12-01: Documented ratchet check command `pnpm check:ratchets`." }],
      "thread:thread-release-checklist",
    ),
    seedFakeMemoryFile(
      "concepts/sync-safety.md",
      "2026-11-30T15:00:00Z",
      "ui",
      [
        "# Safe Multi-Device Sync",
        "",
        "- Concurrent edits preserve both versions by creating a conflict page.",
        "- Forgetting an item always works even when storage is full.",
        "",
        "## History",
        "- 2026-11-30: Captured conflict handling rules.",
      ],
      [{ at: "2026-11-30T15:00:00Z", content: "2026-11-30: Captured conflict handling rules." }],
    ),
    seedFakeMemoryFile(
      "agent/preferences.md",
      "2026-11-28T09:15:00Z",
      "ui",
      [
        "# Agent Collaboration",
        "",
        "- Run targeted tests before handing off changes.",
        "- Keep UI copy in plain everyday language.",
        "",
        "## History",
        "- 2026-11-28: Added plain-language UI reminder.",
      ],
      [{ at: "2026-11-28T09:15:00Z", content: "2026-11-28: Added plain-language UI reminder." }],
    ),
    seedFakeMemoryFile(
      "people/alex.md",
      "2026-11-29T16:40:00Z",
      "ui",
      [
        "# Alex",
        "",
        "- Leads release verification on macOS and Linux.",
        "- Prefers async review notes in pull requests.",
        "",
        "## History",
        "- 2026-11-29: Added Alex's release review focus.",
      ],
      [{ at: "2026-11-29T16:40:00Z", content: "2026-11-29: Added Alex's release review focus." }],
    ),
    seedFakeMemoryFile(
      "sites/github.md",
      "2026-11-26T17:10:00Z",
      "ui",
      [
        "# GitHub Workflow",
        "",
        "- Branch names use `goat2_<lane>` for parallel work.",
        "- Squash-merge is avoided when preserving lane review commits.",
        "",
        "## History",
        "- 2026-11-26: Added branch naming convention.",
      ],
      [{ at: "2026-11-26T17:10:00Z", content: "2026-11-26: Added branch naming convention." }],
    ),
    seedFakeMemoryFile(
      "episodic/2026-11-30-release.md",
      "2026-11-30T20:00:00Z",
      "agent:codex",
      [
        "# 2026-11-30 Release Summary",
        "",
        "- Disk budgets enforced across all build machines.",
        "- All unit and browser tests passed before tagging.",
        "",
        "## History",
        "- 2026-11-30: Logged release summary after verification.",
      ],
      [{ at: "2026-11-30T20:00:00Z", content: "2026-11-30: Logged release summary after verification." }],
    ),
    seedFakeMemoryFile(
      "threads/memory-settings-review.md",
      "2026-12-01T14:05:00Z",
      "ui",
      [
        "# Memory Settings Review",
        "",
        "- Confirmed storage meters use friendly names and clear alerts.",
        "- Checked that search shows a notice while indexing is running.",
        "",
        "## History",
        "- 2026-12-01: Summarized settings UI decisions.",
      ],
      [{ at: "2026-12-01T14:05:00Z", content: "2026-12-01: Summarized settings UI decisions." }],
      "thread:thread-memory-ui",
    ),
    seedFakeMemoryFile(
      "machines/mac-studio.md",
      "2026-12-02T04:00:00Z",
      "dream",
      [
        "---",
        "id: 01JE9X2K8M4P7Q9R1S3T5V7W01",
        "kind: machine",
        "title: Mac Studio",
        "updated: 2026-12-02T04:00:00Z",
        "provenance: user",
        "---",
        "",
        "# Mac Studio",
        "",
        "## Current",
        "- Primary heavy build and verification machine on Tailscale.",
        "- Runs local semantic search with Bekko a8m kept warm during sessions.",
        "",
        "## History",
        "- [2026-11-28] Used as secondary build host before migrating CI checks.",
      ],
      [{ at: "2026-12-02T04:00:00Z", content: "2026-12-02: Updated primary build machine profile." }],
    ),
    seedFakeMemoryFile(
      "companies/lidge.md",
      "2026-12-01T16:20:00Z",
      "ui",
      [
        "---",
        "id: 01JE9X2K8M4P7Q9R1S3T5V7W02",
        "kind: company",
        "title: Lidge",
        "updated: 2026-12-01T16:20:00Z",
        "provenance: user",
        "---",
        "",
        "# Lidge",
        "",
        "## Current",
        "- Engineering team building GOAT 2 desktop, web, and mobile clients.",
        "- Prefers plain-language settings with strict quality ratchets.",
        "",
        "## History",
        "- [2026-11-25] Kicked off Memory v2 folder-first Markdown specification.",
      ],
      [{ at: "2026-12-01T16:20:00Z", content: "2026-12-01: Recorded Lidge product conventions." }],
    ),
    seedFakeMemoryFile(
      "bots/main/MEMORY.md",
      "2026-12-02T03:30:00Z",
      "ui",
      [
        "---",
        "id: 01JE9X2K8M4P7Q9R1S3T5V7W03",
        "kind: bot",
        "title: Main Bot Memory",
        "updated: 2026-12-02T03:30:00Z",
        "provenance: user",
        "---",
        "",
        "# Main Bot Memory",
        "",
        "## Current",
        "- Run unit checks and typecheck before reporting completion.",
        "- Keep status summaries brief and cite exact file paths.",
        "",
        "## History",
        "- [2026-11-29] Added reminder to verify ratchet checks before handoff.",
      ],
      [{ at: "2026-12-02T03:30:00Z", content: "2026-12-02: Updated Main bot operating notes." }],
    ),
    seedFakeMemoryFile(
      "episodic/2026-12-01/macbook-pro-main.md",
      "2026-12-01T21:15:00Z",
      "agent:extraction",
      [
        "# Episodic Log - 2026-12-01 (device: macbook-pro-main)",
        "",
        "## 21:15 UTC · thread:thread-memory-ui · project:goat2",
        "<!-- e:01JE9Z1A2B3C4D5E6F7G8H9J0K src:user observed:2026-12-01 scope:shared -->",
        "- Chose Bekko a8m as the default local semantic search model.",
        "- Confirmed 3-tab Settings layout: Overview, History, and Configure.",
      ],
      [{ at: "2026-12-01T21:15:00Z", content: "2026-12-01: Logged Memory v2 UI decisions." }],
    ),
    seedFakeMemoryFile(
      "projects/38ad751d-d84f-4c55-9d1c-6f1b2a7e9c10.md",
      "2026-12-06T09:10:00Z",
      "dream",
      [
        "---",
        "id: 01JE9X2K8M4P7Q9R1S3T5V7W04",
        "kind: project",
        "title: 메모리 리더 개선",
        "updated: 2026-12-06T09:10:00Z",
        "provenance: user",
        "---",
        "",
        "# 메모리 리더 개선",
        "",
        "## Current",
        "<!-- fact:memory.reader observed:2026-12-06 src:user -->",
        "- 읽기 화면은 사람 제목을 먼저 보여주고 파일 경로는 작게 둔다.",
        "<!-- fact:memory.editor observed:2026-12-05 src:thread -->",
        "- Edit mode keeps fact comments and frontmatter byte for byte.",
        "",
        "## History",
        "<!-- fact:memory.reader observed:2026-11-20 superseded:2026-12-06 src:user -->",
        "- [2026-11-20] Reader showed the raw file path as its title.",
      ],
      [{ at: "2026-12-06T09:10:00Z", content: "2026-12-06: Recorded memory reader decisions." }],
    ),
    seedFakeMemoryFile(
      "threads/thr_bade9072c41e4f0a9d3b.md",
      "2026-12-06T11:40:00Z",
      "agent:extraction",
      [
        "# Release checklist review",
        "",
        "## Current",
        "<!-- fact:release.ci observed:2026-12-06 src:user -->",
        "- Run fast CI on the exact PR head before merging.",
      ],
      [{ at: "2026-12-06T11:40:00Z", content: "2026-12-06: Summarized release checklist thread." }],
      "thread:thr_bade9072c41e4f0a9d3b",
    ),
  ];
}

export function buildBaseHistoryRuns(): MemoryHistoryRun[] {
  return [
    {
      runId: "run-dream-20261202-01",
      kind: "dreaming",
      at: "2026-12-02T04:00:00Z",
      actor: "dream",
      deviceId: "mac-studio-desk",
      summary: "Consolidated 6 recent sessions into machine and project pages.",
      revertible: true,
      files: [
        {
          pageId: "01JE9X2K8M4P7Q9R1S3T5V7W01",
          path: "machines/mac-studio.md",
          beforeRevision: "rev-machines-mac-studio-md-1",
          afterRevision: "rev-machines-mac-studio-md-2",
          unifiedDiff: [
            "--- a/machines/mac-studio.md",
            "+++ b/machines/mac-studio.md",
            "@@ -2,5 +2,5 @@",
            " kind: machine",
            " title: Mac Studio",
            "-updated: 2026-12-01T12:00:00Z",
            "+updated: 2026-12-02T04:00:00Z",
            " provenance: user",
            "@@ -10,6 +10,7 @@",
            " ## Current",
            "-Primary build machine on local network.",
            "+- Primary heavy build and verification machine on Tailscale.",
            "+- Runs local semantic search with Bekko a8m kept warm during sessions.",
            " ",
            " ## History",
            "+- [2026-11-28] Used as secondary build host before migrating CI checks.",
          ].join("\n"),
          factsAdded: 2,
          factsMovedToHistory: 1,
          factsRemoved: 0,
        },
      ],
    },
    {
      runId: "run-extract-20261201-01",
      kind: "extraction",
      at: "2026-12-01T21:15:00Z",
      actor: "agent:extraction",
      deviceId: "macbook-pro-main",
      summary: "Captured 2 notes from 3 conversations into episodic/2026-12-01.",
      revertible: true,
      files: [
        {
          pageId: "episodic/2026-12-01/macbook-pro-main.md",
          path: "episodic/2026-12-01/macbook-pro-main.md",
          afterRevision: "rev-episodic-2026-12-01-macbook-pro-main-md-1",
          unifiedDiff: [
            "--- /dev/null",
            "+++ b/episodic/2026-12-01/macbook-pro-main.md",
            "@@ -0,0 +1,4 @@",
            "+## 21:15 UTC · thread:thread-memory-ui · project:goat2",
            "+- Chose Bekko a8m as the default local semantic search model.",
            "+- Confirmed 3-tab Settings layout: Overview, History, and Configure.",
          ].join("\n"),
          factsAdded: 2,
          factsMovedToHistory: 0,
          factsRemoved: 0,
        },
      ],
    },
    {
      runId: "run-edit-20261130-01",
      kind: "edit",
      at: "2026-11-30T18:15:00Z",
      actor: "ui",
      deviceId: "macbook-pro-main",
      summary: "Edited USER.md from Memory settings.",
      revertible: true,
      files: [
        {
          pageId: "USER.md",
          path: "USER.md",
          beforeRevision: "rev-user-md-1",
          afterRevision: "rev-user-md-2",
          unifiedDiff: [
            "--- a/USER.md",
            "+++ b/USER.md",
            "@@ -3,3 +3,4 @@",
            " - Prefers concise, direct summaries with exact file paths.",
            "+- Keeps daily work on MacBook Pro and heavy builds on Mac Studio.",
          ].join("\n"),
          factsAdded: 1,
          factsMovedToHistory: 0,
          factsRemoved: 0,
        },
      ],
    },
  ];
}

export function buildInitialSemanticStatus(
  kind: "memory" | "memory-conflict" | "memory-full" | "memory-sync-degraded",
  fileCount: number,
): MemorySemanticStatus {
  if (kind === "memory-sync-degraded") {
    return {
      enabled: true,
      state: "downloading",
      modelId: MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
      downloadPercent: 42,
      indexedChunks: fileCount * 2,
      staleFiles: 3,
      ramBytes: 0,
    };
  }
  return {
    enabled: true,
    state: "ready_warm",
    modelId: MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
    downloadPercent: 100,
    indexedChunks: fileCount * 3,
    staleFiles: 0,
    ramBytes: 89 * 1024 * 1024,
  };
}

export function buildSimpleUnifiedDiff(
  path: string,
  before: string | null,
  after: string | null,
): string {
  const beforeLines = before === null ? [] : before.split(/\r?\n/);
  const afterLines = after === null ? [] : after.split(/\r?\n/);
  const out: string[] = [
    before === null ? "--- /dev/null" : `--- a/${path}`,
    after === null ? "+++ /dev/null" : `+++ b/${path}`,
    `@@ -1,${beforeLines.length} +1,${afterLines.length} @@`,
  ];
  for (const line of beforeLines) {
    if (!afterLines.includes(line)) out.push(`-${line}`);
  }
  for (const line of afterLines) {
    if (!beforeLines.includes(line)) out.push(`+${line}`);
  }
  return out.join("\n");
}

function hashL1Preview(text: string): string {
  let hash = 2166136261;
  for (let i = 0; i < text.length; i++) {
    hash ^= text.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

export function buildFakeEffectivePromptPreview(
  files: ReadonlyMap<string, FakeMemoryFile>,
  botId: string | null,
  excludeSharedMemory: boolean,
): MemoryEffectivePromptPreview {
  const slots: MemoryEffectivePromptSlot[] = [];
  const sections: string[] = [];

  const appendSlot = (
    slot: string,
    heading: string,
    path: string,
    budget: number,
    omittedReason: string | null,
  ) => {
    if (omittedReason !== null) {
      slots.push({ slot, path, charsUsed: 0, charsBudget: budget, truncatedChars: 0, included: false, reason: omittedReason });
      return;
    }
    const content = files.get(path)?.content.trim() ?? "";
    if (content.length === 0) {
      slots.push({ slot, path, charsUsed: 0, charsBudget: budget, truncatedChars: 0, included: false, reason: "Page is empty or not created yet" });
      return;
    }
    const truncatedChars = Math.max(0, content.length - budget);
    const body = truncatedChars > 0 ? `${content.slice(0, budget)}\n... [truncated: ${truncatedChars} chars]` : content;
    slots.push({
      slot,
      path,
      charsUsed: Math.min(content.length, budget),
      charsBudget: budget,
      truncatedChars,
      included: true,
    });
    sections.push(`## ${heading} (${path} · ${Math.min(content.length, budget)}/${budget} chars)\n${body}`);
  };

  appendSlot(
    "user",
    "User Profile",
    "USER.md",
    MEMORY_USER_L1_MAX_CHARS,
    excludeSharedMemory ? "Excluded by bot shared memory isolation" : null,
  );
  appendSlot(
    "global_rules",
    "Global Operating Rules",
    "MEMORY.md",
    MEMORY_RULES_L1_MAX_CHARS,
    excludeSharedMemory ? "Excluded by bot shared memory isolation" : null,
  );
  if (botId !== null) {
    appendSlot("bot", "Bot Memory", `bots/${botId}/MEMORY.md`, MEMORY_BOT_L1_MAX_CHARS, null);
  }
  slots.push({
    slot: "taxonomy",
    path: "TAXONOMY.md",
    charsUsed: 0,
    charsBudget: 0,
    truncatedChars: 0,
    included: false,
    reason: "Filing guide only (never injected on normal turns)",
  });

  const scope = botId ? (excludeSharedMemory ? `bot:${botId}` : `bot:${botId}|shared`) : "shared";
  const body = sections.join("\n\n");
  const l1Hash = hashL1Preview(`${scope}\n${body}`);
  const rendered = `<goat_memory l1_hash="${l1Hash}" scope="${scope}">\n${body}\n</goat_memory>`;
  return { ...(botId !== null ? { botId } : {}), excludeSharedMemory, l1Hash, slots, rendered };
}

export function buildBaseRunPreImages(): Map<string, Map<string, string | null>> {
  return new Map<string, Map<string, string | null>>([
    [
      "run-dream-20261202-01",
      new Map<string, string | null>([
        ["machines/mac-studio.md", "# Mac Studio\n\n## Current\n- Primary build machine on local network.\n"],
      ]),
    ],
    [
      "run-extract-20261201-01",
      new Map<string, string | null>([["episodic/2026-12-01/macbook-pro-main.md", null]]),
    ],
  ]);
}

export function buildSceneConflictFiles(
  kind: "memory" | "memory-conflict" | "memory-full" | "memory-sync-degraded",
): FakeMemoryFile[] {
  if (kind === "memory-conflict") {
    return [
      seedFakeMemoryFile(
        "conflicts/user-md/1764598080000-0-mac-studio-desk.md",
        "2026-12-01T14:08:00Z",
        "sync:mac-studio-desk",
        [
          "# Conflicting copy of USER.md (from Mac Studio)",
          "",
          "- Prefers concise, direct summaries with exact file paths.",
          "- Uses dark mode on external display.",
          "",
          "## History",
          "- 2026-12-01: Saved conflicting edit from Mac Studio.",
        ],
        [{ at: "2026-12-01T14:08:00Z", content: "2026-12-01: Saved conflicting edit from Mac Studio." }],
      ),
    ];
  }
  if (kind === "memory-sync-degraded") {
    return [
      seedFakeMemoryFile(
        "conflicts/memory-md/1764596700000-0-mac-mini-lab.md",
        "2026-12-01T13:45:00Z",
        "sync:mac-mini-lab",
        [
          "# Conflicting copy of MEMORY.md (from Mac Mini)",
          "",
          "- Offline edits made while Mac Mini was disconnected.",
          "",
          "## History",
          "- 2026-12-01: Saved conflicting edit from Mac Mini.",
        ],
        [{ at: "2026-12-01T13:45:00Z", content: "2026-12-01: Saved conflicting edit from Mac Mini." }],
      ),
    ];
  }
  return [];
}

export function buildScenePeers(
  kind: "memory" | "memory-conflict" | "memory-full" | "memory-sync-degraded",
): MemorySyncPeerStatus[] {
  if (kind === "memory-sync-degraded") {
    return [
      makeFakePeer("mac-studio-desk", "node-mac-studio", "Mac Studio", "caught_up", "2026-12-01T14:12:00Z", 0, false),
      makeFakePeer("mac-pro-office", "node-mac-pro", "Mac Pro", "idle", "2026-12-01T14:05:00Z", 0, false),
      makeFakePeer("ipad-pro", "node-ipad-pro", "iPad Pro", "connecting", "2026-12-01T14:00:00Z", 4, false),
      makeFakePeer("macbook-air-travel", "node-macbook-air", "MacBook Air", "syncing", "2026-12-01T13:55:00Z", 12, false),
      makeFakePeer(
        "mac-mini-lab",
        "node-mac-mini",
        "Mac Mini",
        "snapshot_required",
        "2026-11-28T21:10:00Z",
        48,
        true,
        "Needs a fresh copy of memory before syncing again.",
      ),
      makeFakePeer(
        "work-laptop-corp",
        "node-work-laptop",
        "Work Laptop",
        "error",
        "2026-11-27T15:00:00Z",
        4,
        false,
        "Sync was declined by this device.",
      ),
      makeFakePeer("old-macbook-2022", "node-old-macbook", "Old MacBook", "disabled", "2026-10-15T09:00:00Z", 0, false),
    ];
  }
  return [
    makeFakePeer("mac-studio-desk", "node-mac-studio", "Mac Studio", "caught_up", "2026-12-01T14:12:00Z", 0, false),
    makeFakePeer("iphone-17-pro", "node-iphone-17", "iPhone 17 Pro", "caught_up", "2026-12-01T14:09:00Z", 0, false),
  ];
}

export function searchFakeMemoryFiles(
  files: ReadonlyMap<string, FakeMemoryFile>,
  indexState: MemoryIndexState,
  input: {
    readonly query: string;
    readonly scope?: MemoryScope;
    readonly projectKey?: string;
    readonly threadId?: string;
    readonly limit?: number;
  },
): MemorySearchResult {
  const query = input.query.trim();
  const needle = query.toLowerCase();
  const rawLimit =
    typeof input.limit === "number" && Number.isFinite(input.limit)
      ? input.limit
      : MEMORY_SEARCH_DEFAULT_LIMIT;
  const limit = Math.max(1, Math.min(MEMORY_SEARCH_MAX_LIMIT, Math.floor(rawLimit)));

  const eligibleFiles = [...files.values()]
    .sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0))
    .filter((file) => {
      if (input.scope === "project" && file.kind !== "project") return false;
      if (input.scope === "thread" && file.kind !== "thread") return false;
      if (input.scope === "user" && (file.kind === "project" || file.kind === "thread")) return false;
      if (input.projectKey && file.path !== `projects/${input.projectKey}.md`) return false;
      if (input.threadId && file.path !== `threads/${input.threadId}.md`) return false;
      return true;
    });

  const allHits: MemorySearchHit[] = [];
  for (const file of eligibleFiles) {
    const lines = file.content.split(/\r?\n/);
    const firstLine = (lines[0] ?? file.path).trim();
    if (needle.length === 0) {
      allHits.push({
        path: file.path, kind: file.kind, line: 1, endLine: 1, excerpt: firstLine,
        matchKind: "fts", score: 50, revision: file.revision, updatedAt: file.updatedAt,
      });
      continue;
    }
    let matchedLine: { line: number; text: string } | null = null;
    for (let i = 0; i < lines.length; i++) {
      const lineText = lines[i] ?? "";
      if (lineText.toLowerCase().includes(needle)) {
        matchedLine = { line: i + 1, text: lineText.trim() };
        break;
      }
    }
    if (matchedLine) {
      allHits.push({
        path: file.path, kind: file.kind, line: matchedLine.line, endLine: matchedLine.line,
        excerpt: matchedLine.text, matchKind: "exact", score: 420,
        revision: file.revision, updatedAt: file.updatedAt,
      });
    } else if (file.path.toLowerCase().includes(needle)) {
      allHits.push({
        path: file.path, kind: file.kind, line: 1, endLine: 1, excerpt: firstLine,
        matchKind: "fts", score: 210, revision: file.revision, updatedAt: file.updatedAt,
      });
    }
  }

  const hits = allHits.slice(0, limit);
  const incompleteReasons: MemoryIncompleteReason[] = [];
  if (indexState === "building") incompleteReasons.push("index_building");
  else if (indexState === "error") incompleteReasons.push("index_unavailable");
  if (allHits.length > limit) incompleteReasons.push("result_cap");

  return {
    query,
    hits,
    incomplete: incompleteReasons.length > 0,
    incompleteReasons,
    scannedFiles: eligibleFiles.length,
  };
}
