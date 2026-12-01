// In-page demo/test backing store for Settings > Memory and Pen 2 sync scenes.
// Drives realistic mutable memory files, revision conflicts, budget-full enforcement,
// shrink confirmation, search pagination, forgetting, compaction, sync, and index rebuilds.
import {
  MEMORY_FILES_BUDGET_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_L1_CAP_BYTES,
  MEMORY_L1_FILES,
  MEMORY_PAGE_CAP_BYTES,
  MEMORY_SYNC_QUEUE_CAP_BYTES,
  type MemoryFileEntry,
  type MemoryForgetSelector,
  type MemoryHistoryEntry,
  type MemoryIndexState,
  type MemoryPeerState,
  type MemoryPeerStatus,
  type MemoryRelatedThread,
  type MemorySearchHit,
  type MemoryStatus,
} from "./memory.ts";

export type MemorySceneKind =
  | "memory"
  | "memory-conflict"
  | "memory-full"
  | "memory-sync-degraded";

interface FakeMemoryFile {
  path: string;
  content: string;
  revision: string;
  revisionNumber: number;
  updatedAt: string;
  updatedBy: string;
  history: MemoryHistoryEntry[];
}

interface FakeMemoryHooks {
  readonly emit: (frame: unknown) => void;
  readonly now: () => string;
}

const UTF8_ENCODER = new TextEncoder();
const L1_SET: ReadonlySet<string> = new Set<string>(MEMORY_L1_FILES);
const HISTORY_CAP_BYTES = 16 * 1024 * 1024;
const BUDGET_FULL_MESSAGE =
  "Memory is full. Forget items or shorten pages to save more. Forgetting always works.";

const RELATED_THREADS_FIXTURE: readonly MemoryRelatedThread[] = [
  {
    threadId: "thread-memory-ui",
    title: "Memory settings review and Pen 2 sync checks",
    updatedAt: "2026-12-01T14:10:00Z",
    snippet: "Reviewed conflict recovery, storage bars, and device sync status.",
  },
  {
    threadId: "thread-release-checklist",
    title: "Release checklist for December desktop build",
    updatedAt: "2026-11-30T19:45:00Z",
    snippet: "Verified clean builds, storage budgets, and macOS signing.",
  },
  {
    threadId: "thread-team-onboarding",
    title: "Alex onboarding notes for GOAT 2 workspace",
    updatedAt: "2026-11-29T16:20:00Z",
    snippet: "Shared local test commands and project folder layout.",
  },
];

function utf8Bytes(text: string): number {
  return UTF8_ENCODER.encode(text).byteLength;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function slugifyPath(path: string): string {
  return path.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

function makeFile(
  path: string,
  revisionNumber: number,
  updatedAt: string,
  updatedBy: string,
  content: string,
  history: MemoryHistoryEntry[],
): FakeMemoryFile {
  return {
    path,
    content,
    revision: `rev-${slugifyPath(path)}-${revisionNumber}`,
    revisionNumber,
    updatedAt,
    updatedBy,
    history,
  };
}

function seedFile(
  path: string,
  updatedAt: string,
  updatedBy: string,
  lines: readonly string[],
  historyItems: readonly { id: string; updatedAt: string; summary: string; lineText: string }[],
): FakeMemoryFile {
  const slug = slugifyPath(path);
  return makeFile(
    path,
    1,
    updatedAt,
    updatedBy,
    lines.join("\n"),
    historyItems.map((item, idx) => ({
      id: item.id,
      revision: `rev-${slug}-${Math.max(0, 1 - idx)}`,
      updatedAt: item.updatedAt,
      updatedBy,
      summary: item.summary,
      lineText: item.lineText,
    })),
  );
}

function makePeer(
  nodeId: string,
  deviceId: string,
  name: string,
  state: MemoryPeerState,
  lastSyncAt: string | null,
  behindOps: number,
  aheadOps: number,
  lastError: string | null = null,
): MemoryPeerStatus {
  return { nodeId, deviceId, name, state, lastSyncAt, behindOps, aheadOps, lastError };
}

function buildBaseFiles(): FakeMemoryFile[] {
  return [
    seedFile(
      "USER.md",
      "2026-12-01T14:00:00Z",
      "MacBook Pro",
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
          id: "hist-user-2",
          updatedAt: "2026-11-30T18:15:00Z",
          summary: "Noted Mac Studio as the primary build machine",
          lineText: "2026-11-30: Noted Mac Studio as the primary build machine.",
        },
        {
          id: "hist-user-1",
          updatedAt: "2026-11-28T11:30:00Z",
          summary: "Added preference for concise status updates",
          lineText: "2026-11-28: Added preference for concise status updates.",
        },
      ],
    ),
    seedFile(
      "MEMORY.md",
      "2026-12-01T13:50:00Z",
      "MacBook Pro",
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
      [
        {
          id: "hist-memory-1",
          updatedAt: "2026-12-01T13:50:00Z",
          summary: "Added device sync overview notes",
          lineText: "2026-12-01: Added device sync overview notes.",
        },
      ],
    ),
    seedFile(
      "TAXONOMY.md",
      "2026-11-29T10:00:00Z",
      "MacBook Pro",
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
      [
        {
          id: "hist-taxonomy-1",
          updatedAt: "2026-11-29T10:00:00Z",
          summary: "Established default folder taxonomy",
          lineText: "2026-11-29: Established default folder taxonomy.",
        },
      ],
    ),
    seedFile(
      "projects/goat2.md",
      "2026-12-01T12:30:00Z",
      "Mac Studio",
      [
        "# GOAT 2",
        "",
        "- Web client lives in `apps/web` with Vitest and Playwright coverage.",
        "- Quality ratchets block non-null assertions and `any` casts.",
        "",
        "## History",
        "- 2026-12-01: Documented ratchet check command `pnpm check:ratchets`.",
      ],
      [
        {
          id: "hist-proj-1",
          updatedAt: "2026-12-01T12:30:00Z",
          summary: "Documented ratchet check command",
          lineText: "2026-12-01: Documented ratchet check command `pnpm check:ratchets`.",
        },
      ],
    ),
    seedFile(
      "concepts/sync-safety.md",
      "2026-11-30T15:00:00Z",
      "MacBook Pro",
      [
        "# Safe Multi-Device Sync",
        "",
        "- Concurrent edits preserve both versions by creating a conflict page.",
        "- Forgetting an item always works even when storage is full.",
        "",
        "## History",
        "- 2026-11-30: Captured conflict handling rules.",
      ],
      [
        {
          id: "hist-concept-1",
          updatedAt: "2026-11-30T15:00:00Z",
          summary: "Captured conflict handling rules",
          lineText: "2026-11-30: Captured conflict handling rules.",
        },
      ],
    ),
    seedFile(
      "agent/preferences.md",
      "2026-11-28T09:15:00Z",
      "MacBook Pro",
      [
        "# Agent Collaboration",
        "",
        "- Run targeted tests before handing off changes.",
        "- Keep UI copy in plain everyday language.",
        "",
        "## History",
        "- 2026-11-28: Added plain-language UI reminder.",
      ],
      [
        {
          id: "hist-agent-1",
          updatedAt: "2026-11-28T09:15:00Z",
          summary: "Added plain-language UI reminder",
          lineText: "2026-11-28: Added plain-language UI reminder.",
        },
      ],
    ),
    seedFile(
      "people/alex.md",
      "2026-11-29T16:40:00Z",
      "MacBook Pro",
      [
        "# Alex",
        "",
        "- Leads release verification on macOS and Linux.",
        "- Prefers async review notes in pull requests.",
        "",
        "## History",
        "- 2026-11-29: Added Alex's release review focus.",
      ],
      [
        {
          id: "hist-people-1",
          updatedAt: "2026-11-29T16:40:00Z",
          summary: "Added Alex's release review focus",
          lineText: "2026-11-29: Added Alex's release review focus.",
        },
      ],
    ),
    seedFile(
      "sites/github.md",
      "2026-11-26T17:10:00Z",
      "Mac Studio",
      [
        "# GitHub Workflow",
        "",
        "- Branch names use `goat2_<lane>` for parallel work.",
        "- Squash-merge is avoided when preserving lane review commits.",
        "",
        "## History",
        "- 2026-11-26: Added branch naming convention.",
      ],
      [
        {
          id: "hist-sites-1",
          updatedAt: "2026-11-26T17:10:00Z",
          summary: "Added branch naming convention",
          lineText: "2026-11-26: Added branch naming convention.",
        },
      ],
    ),
    seedFile(
      "episodic/2026-11-30-release.md",
      "2026-11-30T20:00:00Z",
      "Mac Studio",
      [
        "# 2026-11-30 Release Summary",
        "",
        "- Disk budgets enforced across all build machines.",
        "- All unit and browser tests passed before tagging.",
        "",
        "## History",
        "- 2026-11-30: Logged release summary after verification.",
      ],
      [
        {
          id: "hist-episodic-1",
          updatedAt: "2026-11-30T20:00:00Z",
          summary: "Logged release summary after verification",
          lineText: "2026-11-30: Logged release summary after verification.",
        },
      ],
    ),
    seedFile(
      "threads/memory-settings-review.md",
      "2026-12-01T14:05:00Z",
      "MacBook Pro",
      [
        "# Memory Settings Review",
        "",
        "- Confirmed storage meters use friendly names and clear alerts.",
        "- Checked that search shows a notice while indexing is running.",
        "",
        "## History",
        "- 2026-12-01: Summarized settings UI decisions.",
      ],
      [
        {
          id: "hist-threads-1",
          updatedAt: "2026-12-01T14:05:00Z",
          summary: "Summarized settings UI decisions",
          lineText: "2026-12-01: Summarized settings UI decisions.",
        },
      ],
    ),
  ];
}

export class FakeMemory {
  private readonly hooks: FakeMemoryHooks;
  private readonly subscribers = new Set<string>();
  private readonly files = new Map<string, FakeMemoryFile>();
  private readonly pendingSimulatedConflict = new Set<string>();
  private enabled = true;
  private syncEnabled = true;
  private readonly deviceId = "macbook-pro-main";
  private fileBytesOverhead = 0;
  private historyBytes = 4 * 1024 * 1024;
  private indexState: MemoryIndexState = "ready";
  private indexBytes = Math.round(2.8 * 1024 * 1024);
  private indexRows = 148;
  private indexProgress: { done: number; total: number } | null = null;
  private journalBytes = Math.round(1.2 * 1024 * 1024);
  private readonly journalTargetBytes = 16 * 1024 * 1024;
  private readonly journalCapBytes = MEMORY_SYNC_QUEUE_CAP_BYTES;
  private journalPendingOps = 0;
  private journalOldestUnackedAt: string | null = null;
  private journalSnapshotNeeded = false;
  private journalInboxOps = 0;
  private journalInboxBytes = 0;
  private peers: MemoryPeerStatus[] = [];
  private lastGcAt: string | null = "2026-11-30T08:00:00Z";
  private lastIndexBuildAt: string | null = "2026-12-01T13:55:00Z";
  private forgetSeq = 0;

  constructor(kind: MemorySceneKind, hooks: FakeMemoryHooks) {
    this.hooks = hooks;
    for (const file of buildBaseFiles()) this.files.set(file.path, file);

    if (kind === "memory-conflict") {
      this.files.set(
        "conflicts/USER.md.conflict-mac-studio.md",
        seedFile(
          "conflicts/USER.md.conflict-mac-studio.md",
          "2026-12-01T14:08:00Z",
          "Mac Studio",
          [
            "# Conflicting copy of USER.md (from Mac Studio)",
            "",
            "- Prefers concise, direct summaries with exact file paths.",
            "- Uses dark mode on external display.",
            "",
            "## History",
            "- 2026-12-01: Saved conflicting edit from Mac Studio.",
          ],
          [
            {
              id: "hist-conflict-user-1",
              updatedAt: "2026-12-01T14:08:00Z",
              summary: "Saved conflicting edit from Mac Studio",
              lineText: "2026-12-01: Saved conflicting edit from Mac Studio.",
            },
          ],
        ),
      );
      this.pendingSimulatedConflict.add("USER.md");
    }

    if (kind === "memory-sync-degraded") {
      this.files.set(
        "conflicts/MEMORY.md.conflict-mac-mini.md",
        seedFile(
          "conflicts/MEMORY.md.conflict-mac-mini.md",
          "2026-12-01T13:45:00Z",
          "Mac Mini",
          [
            "# Conflicting copy of MEMORY.md (from Mac Mini)",
            "",
            "- Offline edits made while Mac Mini was disconnected.",
            "",
            "## History",
            "- 2026-12-01: Saved conflicting edit from Mac Mini.",
          ],
          [
            {
              id: "hist-conflict-memory-1",
              updatedAt: "2026-12-01T13:45:00Z",
              summary: "Saved conflicting edit from Mac Mini",
              lineText: "2026-12-01: Saved conflicting edit from Mac Mini.",
            },
          ],
        ),
      );
    }

    const actualInitialBytes = this.actualFileBytes();
    const targetInitialBytes =
      kind === "memory-full"
        ? MEMORY_FILES_BUDGET_BYTES
        : kind === "memory-sync-degraded"
          ? 40 * 1024 * 1024
          : 18 * 1024 * 1024;
    this.fileBytesOverhead = Math.max(0, targetInitialBytes - actualInitialBytes);

    if (kind === "memory-sync-degraded") {
      this.indexState = "building";
      this.indexBytes = Math.round(1.9 * 1024 * 1024);
      this.indexRows = 54;
      this.indexProgress = { done: 42, total: 120 };
      this.journalBytes = 24 * 1024 * 1024;
      this.journalPendingOps = 19;
      this.journalOldestUnackedAt = "2026-12-01T13:20:00Z";
      this.journalSnapshotNeeded = true;
      this.journalInboxOps = 3;
      this.journalInboxBytes = 18 * 1024;
      this.peers = [
        makePeer("node-mac-studio", "mac-studio-desk", "Mac Studio", "in_sync", "2026-12-01T14:12:00Z", 0, 0),
        makePeer("node-macbook-air", "macbook-air-travel", "MacBook Air", "catching_up", "2026-12-01T13:55:00Z", 12, 2),
        makePeer("node-iphone-17", "iphone-17-pro", "iPhone 17 Pro", "offline", "2026-12-01T10:30:00Z", 7, 0),
        makePeer("node-mac-mini", "mac-mini-lab", "Mac Mini", "needs_snapshot", "2026-11-28T21:10:00Z", 48, 0, "Needs a fresh copy of memory before syncing again."),
        makePeer("node-work-laptop", "work-laptop-corp", "Work Laptop", "refused", "2026-11-27T15:00:00Z", 4, 0, "Sync was declined by this device."),
        makePeer("node-old-macbook", "old-macbook-2022", "Old MacBook", "departed", "2026-10-15T09:00:00Z", 0, 0),
      ];
    } else {
      this.peers = [
        makePeer("node-mac-studio", "mac-studio-desk", "Mac Studio", "in_sync", "2026-12-01T14:12:00Z", 0, 0),
        makePeer("node-iphone-17", "iphone-17-pro", "iPhone 17 Pro", "in_sync", "2026-12-01T14:09:00Z", 0, 0),
      ];
    }
  }

  private actualFileBytes(): number {
    let total = 0;
    for (const file of this.files.values()) total += utf8Bytes(file.content);
    return total;
  }

  private totalFileBytes(): number {
    return Math.max(0, this.fileBytesOverhead + this.actualFileBytes());
  }

  private conflictCount(): number {
    let count = 0;
    for (const path of this.files.keys()) {
      if (path.startsWith("conflicts/")) count++;
    }
    return count;
  }

  private broadcastStatus(): void {
    const status = this.getStatus();
    for (const subId of this.subscribers) {
      this.hooks.emit({ type: "memory_status", subId, status });
    }
  }

  private emitOk(reqId: string, value: Record<string, unknown>): void {
    this.hooks.emit({ type: "command_result", reqId, ok: true, value });
  }

  private emitError(reqId: string, code: string, reason: string, message: string): void {
    this.hooks.emit({
      type: "command_result",
      reqId,
      ok: false,
      error: { code, reason, message, retryable: false },
    });
  }

  subscribe(subId: string): void {
    this.subscribers.add(subId);
    this.hooks.emit({ type: "memory_status", subId, status: this.getStatus() });
  }

  unsubscribe(subId: string): void {
    this.subscribers.delete(subId);
  }

  applySettingsPatch(frame: {
    readonly memoryEnabled?: boolean;
    readonly memorySyncEnabled?: boolean;
  }): void {
    let changed = false;
    if (typeof frame.memoryEnabled === "boolean" && frame.memoryEnabled !== this.enabled) {
      this.enabled = frame.memoryEnabled;
      changed = true;
    }
    if (typeof frame.memorySyncEnabled === "boolean" && frame.memorySyncEnabled !== this.syncEnabled) {
      this.syncEnabled = frame.memorySyncEnabled;
      changed = true;
    }
    if (changed) this.broadcastStatus();
  }

  getStatus(): MemoryStatus {
    return {
      enabled: this.enabled,
      syncEnabled: this.syncEnabled,
      deviceId: this.deviceId,
      files: {
        count: this.files.size,
        bytes: this.totalFileBytes(),
        targetBytes: MEMORY_FILES_TARGET_BYTES,
        budgetBytes: MEMORY_FILES_BUDGET_BYTES,
      },
      history: { bytes: this.historyBytes, capBytes: HISTORY_CAP_BYTES },
      index: {
        state: this.indexState,
        bytes: this.indexBytes,
        rows: this.indexRows,
        progress: this.indexProgress ? { ...this.indexProgress } : null,
      },
      journal: {
        bytes: this.journalBytes,
        targetBytes: this.journalTargetBytes,
        capBytes: this.journalCapBytes,
        pendingOps: this.journalPendingOps,
        oldestUnackedAt: this.journalOldestUnackedAt,
        snapshotNeeded: this.journalSnapshotNeeded,
        inboxOps: this.journalInboxOps,
        inboxBytes: this.journalInboxBytes,
      },
      peers: this.peers.map((peer) => ({ ...peer })),
      conflicts: this.conflictCount(),
      lastGcAt: this.lastGcAt,
      lastIndexBuildAt: this.lastIndexBuildAt,
    };
  }

  handleCommand(frame: {
    readonly type: string;
    readonly reqId: string;
    readonly clientRequestId?: string;
    readonly [key: string]: unknown;
  }): boolean {
    switch (frame.type) {
      case "memory_list_files": this.handleListFiles(frame); return true;
      case "memory_read_file": this.handleReadFile(frame); return true;
      case "memory_write_file": this.handleWriteFile(frame); return true;
      case "memory_search": this.handleSearch(frame); return true;
      case "memory_forget": this.handleForget(frame); return true;
      case "memory_sync_now": this.handleSyncNow(frame.reqId); return true;
      case "memory_compact": this.handleCompact(frame.reqId); return true;
      case "memory_rebuild_index": this.handleRebuildIndex(frame.reqId); return true;
      default: return false;
    }
  }

  private handleListFiles(frame: { readonly reqId: string; readonly [key: string]: unknown }): void {
    const prefix = typeof frame.prefix === "string" ? frame.prefix : "";
    const entries: MemoryFileEntry[] = [];
    for (const file of this.files.values()) {
      if (prefix.length > 0 && !file.path.startsWith(prefix)) continue;
      entries.push({
        path: file.path,
        bytes: utf8Bytes(file.content),
        revision: file.revision,
        updatedAt: file.updatedAt,
        updatedBy: file.updatedBy,
      });
    }
    entries.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
    this.emitOk(frame.reqId, { files: entries, truncated: false });
  }

  private handleReadFile(frame: { readonly reqId: string; readonly [key: string]: unknown }): void {
    const path = typeof frame.path === "string" ? frame.path : "";
    const file = this.files.get(path);
    if (!file) {
      this.emitError(frame.reqId, "not_found", "file_not_found", `Memory file ${path} was not found.`);
      return;
    }
    this.emitOk(frame.reqId, {
      path: file.path,
      content: file.content,
      revision: file.revision,
      updatedAt: file.updatedAt,
      updatedBy: file.updatedBy,
      ...(frame.history === true ? { history: file.history.map((entry) => ({ ...entry })) } : {}),
      truncated: false,
    });
  }

  private handleWriteFile(frame: { readonly reqId: string; readonly [key: string]: unknown }): void {
    const path = typeof frame.path === "string" ? frame.path.trim() : "";
    const baseRevision = typeof frame.baseRevision === "string" ? frame.baseRevision : "";
    const content = typeof frame.content === "string" ? frame.content : "";
    const allowShrink = frame.allowShrink === true;

    if (path.length === 0) {
      this.emitError(frame.reqId, "invalid_request", "invalid_request", "Path is required.");
      return;
    }

    const cap = L1_SET.has(path) ? MEMORY_L1_CAP_BYTES : MEMORY_PAGE_CAP_BYTES;
    const nextBytes = utf8Bytes(content);
    if (nextBytes > cap) {
      this.emitError(frame.reqId, "invalid_request", "too_large", `This page exceeds the ${Math.round(cap / 1024)} KB size limit.`);
      return;
    }

    const existing = this.files.get(path);
    const now = this.hooks.now();
    const slug = slugifyPath(path);

    if (existing && this.pendingSimulatedConflict.has(path) && baseRevision === existing.revision) {
      this.pendingSimulatedConflict.delete(path);
      existing.revisionNumber += 1;
      existing.revision = `rev-${slug}-${existing.revisionNumber}`;
      existing.updatedAt = now;
      existing.updatedBy = "Mac Studio";
      existing.content = `${existing.content}\n- Updated on Mac Studio just before your save.`;
      existing.history.unshift({
        id: `hist-conflict-${existing.revisionNumber}`,
        revision: existing.revision,
        updatedAt: now,
        updatedBy: "Mac Studio",
        summary: "Concurrent edit synced from Mac Studio",
        lineText: "Updated on Mac Studio just before your save.",
      });
      this.broadcastStatus();
      this.emitOk(frame.reqId, {
        status: "conflict",
        currentRevision: existing.revision,
        currentContent: existing.content,
        currentUpdatedBy: existing.updatedBy,
        currentUpdatedAt: existing.updatedAt,
      });
      return;
    }

    if (existing && baseRevision !== existing.revision) {
      this.emitOk(frame.reqId, {
        status: "conflict",
        currentRevision: existing.revision,
        currentContent: existing.content,
        currentUpdatedBy: existing.updatedBy,
        currentUpdatedAt: existing.updatedAt,
      });
      return;
    }

    const previousBytes = existing ? utf8Bytes(existing.content) : 0;
    const delta = nextBytes - previousBytes;
    if (delta > 0 && this.totalFileBytes() + delta > MEMORY_FILES_BUDGET_BYTES) {
      this.emitError(frame.reqId, "failed_precondition", "budget_full", BUDGET_FULL_MESSAGE);
      return;
    }

    if (existing && previousBytes >= 200 && nextBytes < previousBytes * 0.5 && !allowShrink) {
      this.emitOk(frame.reqId, { status: "shrink_confirmation_required", previousBytes, nextBytes });
      return;
    }

    if (existing) {
      existing.revisionNumber += 1;
      existing.revision = `rev-${slug}-${existing.revisionNumber}`;
      existing.content = content;
      existing.updatedAt = now;
      existing.updatedBy = "MacBook Pro";
      existing.history.unshift({
        id: `hist-write-${slug}-${existing.revisionNumber}`,
        revision: existing.revision,
        updatedAt: now,
        updatedBy: "MacBook Pro",
        summary: "Edited in Settings",
      });
      this.historyBytes = Math.min(HISTORY_CAP_BYTES, this.historyBytes + Math.max(256, Math.abs(delta)));
      this.journalBytes = Math.min(this.journalCapBytes, this.journalBytes + Math.max(512, nextBytes));
      this.broadcastStatus();
      this.emitOk(frame.reqId, { status: "ok", revision: existing.revision });
      return;
    }

    const created = makeFile(path, 1, now, "MacBook Pro", content, [
      { id: `hist-create-${slug}-1`, revision: `rev-${slug}-1`, updatedAt: now, updatedBy: "MacBook Pro", summary: "Created in Settings" },
    ]);
    this.files.set(path, created);
    this.indexRows += 1;
    this.journalBytes = Math.min(this.journalCapBytes, this.journalBytes + Math.max(512, nextBytes));
    this.broadcastStatus();
    this.emitOk(frame.reqId, { status: "ok", revision: created.revision });
  }

  private handleSearch(frame: { readonly reqId: string; readonly [key: string]: unknown }): void {
    const query = typeof frame.query === "string" ? frame.query.trim() : "";
    const needle = query.toLowerCase();
    const rawLimit = typeof frame.limit === "number" && Number.isFinite(frame.limit) ? frame.limit : 20;
    const limit = Math.max(1, Math.min(100, Math.floor(rawLimit)));
    const offset = typeof frame.cursor === "string" && /^\d+$/.test(frame.cursor) ? Number.parseInt(frame.cursor, 10) : 0;

    const allHits: MemorySearchHit[] = [];
    const sortedFiles = [...this.files.values()].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));

    for (const file of sortedFiles) {
      const lines = file.content.split(/\r?\n/);
      const firstLine = (lines[0] ?? file.path).trim();
      const firstHeading = firstLine.startsWith("#") ? firstLine.replace(/^#+\s*/, "").trim() : null;
      if (needle.length === 0) {
        allHits.push({ path: file.path, snippet: firstLine, heading: firstHeading, line: 1, updatedAt: file.updatedAt, score: 0.5 });
        continue;
      }

      let currentHeading: string | null = null;
      let matchedLine: { line: number; text: string; heading: string | null } | null = null;
      for (let i = 0; i < lines.length; i++) {
        const lineText = lines[i] ?? "";
        const headingMatch = /^#+\s+(.+)$/.exec(lineText.trim());
        if (headingMatch?.[1]) currentHeading = headingMatch[1].trim();
        if (lineText.toLowerCase().includes(needle)) {
          matchedLine = { line: i + 1, text: lineText.trim(), heading: currentHeading };
          break;
        }
      }

      if (matchedLine) {
        allHits.push({ path: file.path, snippet: matchedLine.text, heading: matchedLine.heading, line: matchedLine.line, updatedAt: file.updatedAt, score: 1.0 });
      } else if (file.path.toLowerCase().includes(needle)) {
        allHits.push({ path: file.path, snippet: firstLine, heading: firstHeading, line: 1, updatedAt: file.updatedAt, score: 0.75 });
      }
    }

    const pageHits = allHits.slice(offset, offset + limit);
    const nextCursor = offset + limit < allHits.length ? String(offset + limit) : null;
    const incomplete = this.indexState !== "ready";
    const incompleteReasons =
      this.indexState === "building" ? ["index_building"] : this.indexState === "missing" ? ["index_missing"] : [];
    const relatedThreads =
      needle.length === 0
        ? RELATED_THREADS_FIXTURE.slice(0, 2)
        : RELATED_THREADS_FIXTURE.filter(
            (t) => t.title.toLowerCase().includes(needle) || (t.snippet?.toLowerCase().includes(needle) ?? false),
          );

    this.emitOk(frame.reqId, { hits: pageHits, incomplete, incompleteReasons, nextCursor, relatedThreads });
  }

  private removeFileWithOverhead(path: string): boolean {
    const previousCount = this.files.size;
    if (!this.files.delete(path)) return false;
    if (this.fileBytesOverhead > 0 && previousCount > 0) {
      const share = Math.max(Math.floor(this.fileBytesOverhead / previousCount), Math.min(this.fileBytesOverhead, 1024 * 1024));
      this.fileBytesOverhead = Math.max(0, this.fileBytesOverhead - share);
    }
    this.indexRows = Math.max(0, this.indexRows - 1);
    return true;
  }

  private parseForgetSelector(raw: unknown): MemoryForgetSelector | null {
    if (!isRecord(raw)) return null;
    if (raw.kind === "file" && typeof raw.path === "string") return { kind: "file", path: raw.path };
    if (raw.kind === "history_line" && typeof raw.path === "string" && typeof raw.lineText === "string") {
      return {
        kind: "history_line",
        path: raw.path,
        lineText: raw.lineText,
        ...(typeof raw.entryId === "string" ? { entryId: raw.entryId } : {}),
      };
    }
    if (raw.kind === "query" && typeof raw.query === "string") return { kind: "query", query: raw.query };
    return null;
  }

  private handleForget(frame: { readonly reqId: string; readonly [key: string]: unknown }): void {
    const selector = this.parseForgetSelector(frame.selector);
    if (!selector) {
      this.emitError(frame.reqId, "invalid_request", "invalid_request", "Invalid forget selector.");
      return;
    }

    const forgottenId = `forget-${++this.forgetSeq}`;
    let removed = 0;

    if (selector.kind === "file") {
      if (this.removeFileWithOverhead(selector.path)) removed = 1;
    } else if (selector.kind === "history_line") {
      const file = this.files.get(selector.path);
      if (file) {
        const needle = selector.lineText.trim();
        const keptLines: string[] = [];
        for (const line of file.content.split(/\r?\n/)) {
          const stripped = line.trim().replace(/^(?:[-*+]|\d+\.)\s+/, "").trim();
          if (needle.length > 0 && (line.trim() === needle || stripped === needle)) {
            removed++;
            continue;
          }
          keptLines.push(line);
        }
        const prevHistCount = file.history.length;
        file.history = file.history.filter((entry) => {
          if (selector.entryId && entry.id === selector.entryId) return false;
          if (needle.length > 0 && (entry.lineText?.trim() === needle || entry.summary.trim() === needle)) return false;
          return true;
        });
        const histRemoved = prevHistCount - file.history.length;
        if (removed === 0 && histRemoved > 0) removed = histRemoved;
        if (removed > 0) {
          file.content = keptLines.join("\n");
          file.revisionNumber += 1;
          file.revision = `rev-${slugifyPath(file.path)}-${file.revisionNumber}`;
          file.updatedAt = this.hooks.now();
          file.updatedBy = "MacBook Pro";
          if (this.fileBytesOverhead > 0) this.fileBytesOverhead = Math.max(0, this.fileBytesOverhead - 64 * 1024);
        }
      }
    } else {
      const needle = selector.query.trim().toLowerCase();
      if (needle.length > 0) {
        const matchingPaths = [...this.files.values()]
          .filter((f) => !L1_SET.has(f.path) && (f.path.toLowerCase().includes(needle) || f.content.toLowerCase().includes(needle)))
          .map((f) => f.path);
        for (const path of matchingPaths) {
          if (this.removeFileWithOverhead(path)) removed++;
        }
      }
    }

    this.broadcastStatus();
    this.emitOk(frame.reqId, { forgottenId, removed });
  }

  private handleSyncNow(reqId: string): void {
    const now = this.hooks.now();
    this.peers = this.peers.map((peer) => {
      if (peer.state === "catching_up") {
        return { ...peer, state: "in_sync", behindOps: 0, aheadOps: 0, lastSyncAt: now, lastError: null };
      }
      if (peer.state === "in_sync") return { ...peer, lastSyncAt: now };
      return peer;
    });
    this.journalPendingOps = 0;
    this.journalOldestUnackedAt = null;
    this.journalBytes = Math.min(this.journalBytes, 256 * 1024);
    this.broadcastStatus();
    this.emitOk(reqId, { started: true });
  }

  private handleCompact(reqId: string): void {
    const freedHistory = Math.floor(this.historyBytes * 0.45);
    const freedQueue = Math.floor(this.journalBytes * 0.35);
    this.historyBytes = Math.max(0, this.historyBytes - freedHistory);
    this.journalBytes = Math.max(0, this.journalBytes - freedQueue);
    this.lastGcAt = this.hooks.now();
    this.broadcastStatus();
    this.emitOk(reqId, { freedBytes: freedHistory + freedQueue });
  }

  private handleRebuildIndex(reqId: string): void {
    if (this.indexState === "building" && this.indexProgress) {
      const nextDone = Math.min(
        this.indexProgress.total,
        this.indexProgress.done + Math.max(1, Math.ceil(this.indexProgress.total / 2)),
      );
      if (nextDone >= this.indexProgress.total) {
        this.indexState = "ready";
        this.indexProgress = null;
        this.indexRows = Math.max(this.indexRows, this.files.size * 12);
        this.lastIndexBuildAt = this.hooks.now();
      } else {
        this.indexProgress = { done: nextDone, total: this.indexProgress.total };
      }
    } else {
      this.indexState = "building";
      this.indexProgress = { done: 0, total: Math.max(this.files.size * 10, 40) };
    }
    this.broadcastStatus();
    this.emitOk(reqId, { started: true });
  }

  /** Simulates a remote device updating a file while this client is editing or offline (tests). */
  simulateRemoteEdit(path: string, content: string, updatedBy: string): void {
    const existing = this.files.get(path);
    if (!existing) return;
    const updatedAt = this.hooks.now();
    const nextRevisionNumber = existing.revisionNumber + 1;
    const nextRevision = `rev-${slugifyPath(path)}-${nextRevisionNumber}`;
    const updated = makeFile(path, nextRevisionNumber, updatedAt, updatedBy, content, [
      {
        id: `hist-remote-${nextRevision}`,
        revision: nextRevision,
        updatedAt,
        updatedBy,
        summary: `Edited on ${updatedBy}`,
      },
      ...existing.history,
    ]);
    this.files.set(path, updated);
    this.broadcastStatus();
  }
}
