// In-page demo/test backing store for Settings > Memory and Pen 2 sync scenes.
// Speaks the exact Rust-generated `@goat2/contracts-rs` wire types and error shapes (1:1 with MS-H).
import {
  MEMORY_FILES_HARD_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_SEARCH_DEFAULT_LIMIT,
  MEMORY_SEARCH_MAX_LIMIT,
  MEMORY_SHRINK_GATE_MAX_DROP_PERCENT,
  MEMORY_SHRINK_GATE_MIN_BYTES,
  MEMORY_SYNC_JOURNAL_HARD_BYTES,
  MEMORY_SYNC_JOURNAL_TARGET_BYTES,
  type MemoryBudgetSnapshot,
  type MemoryCompactResult,
  type MemoryFileDocument,
  type MemoryFileEntry,
  type MemoryForgetResult,
  type MemoryIncompleteReason,
  type MemoryIndexState,
  type MemorySearchHit,
  type MemorySearchResult,
  type MemoryStatusSnapshot,
  type MemorySyncPeerStatus,
} from "./memory.ts";
import {
  buildBaseMemoryFiles,
  capBytesForKind,
  classifyMemoryFileKind,
  makeFakeMemoryFile,
  makeFakePeer,
  seedFakeMemoryFile,
  slugifyPath,
  utf8Bytes,
  type FakeMemoryFile,
} from "./fakeMemoryFixtures.ts";
import type { ClientFrame, CommandError, CommandResult, CommandValue, FrameOf, HostFrame } from "./wire.ts";

export { classifyMemoryFileKind };

export type MemorySceneKind =
  | "memory"
  | "memory-conflict"
  | "memory-full"
  | "memory-sync-degraded";

export type MemoryCommandFrame = FrameOf<
  ClientFrame,
  | "memory_list_files"
  | "memory_read_file"
  | "memory_write_file"
  | "memory_search"
  | "memory_forget"
  | "memory_sync_now"
  | "memory_compact"
  | "memory_rebuild_index"
>;

interface FakeMemoryHooks {
  readonly emit: (frame: HostFrame) => void;
  readonly now: () => string;
}

const BUDGET_FULL_MESSAGE =
  "Memory is full. Forget items or shorten pages to save more. Forgetting always works.";

function commandOk(value: CommandValue): Omit<CommandResult, "reqId"> {
  return { type: "command_result", ok: true, value };
}

function commandError(error: CommandError): Omit<CommandResult, "reqId"> {
  return { type: "command_result", ok: false, error };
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
  private indexError: string | undefined = undefined;
  private indexBytes = Math.round(2.8 * 1024 * 1024);
  private syncJournalBytes = Math.round(1.2 * 1024 * 1024);
  private localSeq = 42;
  private journalOps = 42;
  private inboxOps = 0;
  private inboxBytes = 0;
  private snapshotNeeded = false;
  private tombstoneCount = 0;
  private peers: MemorySyncPeerStatus[] = [];
  private forgetSeq = 0;

  constructor(kind: MemorySceneKind, hooks: FakeMemoryHooks) {
    this.hooks = hooks;
    for (const file of buildBaseMemoryFiles()) this.files.set(file.path, file);

    if (kind === "memory-conflict") {
      this.files.set(
        "conflicts/user-md/1764598080000-0-mac-studio-desk.md",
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
      );
      this.pendingSimulatedConflict.add("USER.md");
    }

    if (kind === "memory-sync-degraded") {
      this.files.set(
        "conflicts/memory-md/1764596700000-0-mac-mini-lab.md",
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
      );
    }

    const actualInitialBytes = this.actualFileBytes();
    const targetInitialBytes =
      kind === "memory-full"
        ? MEMORY_FILES_HARD_BYTES
        : kind === "memory-sync-degraded"
          ? 40 * 1024 * 1024
          : 18 * 1024 * 1024;
    this.fileBytesOverhead = Math.max(0, targetInitialBytes - actualInitialBytes);

    if (kind === "memory-sync-degraded") {
      this.indexState = "building";
      this.indexBytes = Math.round(1.9 * 1024 * 1024);
      this.syncJournalBytes = 24 * 1024 * 1024;
      this.journalOps = 190;
      this.inboxOps = 3;
      this.inboxBytes = 18 * 1024;
      this.snapshotNeeded = true;
      this.peers = [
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
    } else {
      this.peers = [
        makeFakePeer("mac-studio-desk", "node-mac-studio", "Mac Studio", "caught_up", "2026-12-01T14:12:00Z", 0, false),
        makeFakePeer("iphone-17-pro", "node-iphone-17", "iPhone 17 Pro", "caught_up", "2026-12-01T14:09:00Z", 0, false),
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

  private conflictPathsFor(path: string): string[] {
    const prefix = `conflicts/${slugifyPath(path)}/`;
    const matches: string[] = [];
    for (const key of this.files.keys()) {
      if (key.startsWith(prefix)) matches.push(key);
    }
    return matches.sort();
  }

  private conflictCount(): number {
    let count = 0;
    for (const file of this.files.values()) {
      if (file.kind === "conflict") count++;
    }
    return count;
  }

  private buildBudget(): MemoryBudgetSnapshot {
    const filesBytes = this.totalFileBytes();
    return {
      filesBytes,
      filesTargetBytes: MEMORY_FILES_TARGET_BYTES,
      filesHardBytes: MEMORY_FILES_HARD_BYTES,
      historyBytes: this.historyBytes,
      indexBytes: this.indexBytes,
      syncJournalBytes: this.syncJournalBytes,
      syncJournalTargetBytes: MEMORY_SYNC_JOURNAL_TARGET_BYTES,
      syncJournalHardBytes: MEMORY_SYNC_JOURNAL_HARD_BYTES,
      inboxOps: this.inboxOps,
      inboxBytes: this.inboxBytes,
      overTarget: filesBytes > MEMORY_FILES_TARGET_BYTES,
      overHardCap: filesBytes >= MEMORY_FILES_HARD_BYTES,
    };
  }

  private broadcastStatus(): void {
    const status = this.getStatus();
    for (const subId of this.subscribers) {
      this.hooks.emit({ type: "memory_status", subId, status });
    }
  }

  subscribe(subId: string): void {
    this.subscribers.add(subId);
    this.hooks.emit({ type: "memory_status", subId, status: this.getStatus() });
  }

  unsubscribe(subId: string): void {
    this.subscribers.delete(subId);
  }

  applySettingsPatch(patch: {
    readonly memoryEnabled?: boolean;
    readonly memorySyncEnabled?: boolean;
  }): void {
    let changed = false;
    if (patch.memoryEnabled !== undefined && patch.memoryEnabled !== this.enabled) {
      this.enabled = patch.memoryEnabled;
      changed = true;
    }
    if (patch.memorySyncEnabled !== undefined && patch.memorySyncEnabled !== this.syncEnabled) {
      this.syncEnabled = patch.memorySyncEnabled;
      changed = true;
    }
    if (changed) this.broadcastStatus();
  }

  getStatus(): MemoryStatusSnapshot {
    return {
      enabled: this.enabled,
      syncEnabled: this.syncEnabled,
      deviceId: this.deviceId,
      fileCount: this.files.size,
      conflictCount: this.conflictCount(),
      tombstoneCount: this.tombstoneCount,
      indexState: this.indexState,
      ...(this.indexError !== undefined ? { indexError: this.indexError } : {}),
      budget: this.buildBudget(),
      sync: {
        enabled: this.syncEnabled,
        protocolVersion: 1,
        localSeq: this.localSeq,
        journalOps: this.journalOps,
        journalBytes: this.syncJournalBytes,
        inboxOps: this.inboxOps,
        snapshotNeeded: this.snapshotNeeded,
        peers: this.peers.map((peer) => ({ ...peer })),
      },
      updatedAt: this.hooks.now(),
    };
  }

  handleCommand(frame: MemoryCommandFrame): Omit<CommandResult, "reqId"> {
    switch (frame.type) {
      case "memory_list_files":
        return this.handleListFiles(frame);
      case "memory_read_file":
        return this.handleReadFile(frame);
      case "memory_write_file":
        return this.handleWriteFile(frame);
      case "memory_search":
        return this.handleSearch(frame);
      case "memory_forget":
        return this.handleForget(frame);
      case "memory_sync_now":
        return this.handleSyncNow(frame);
      case "memory_compact":
        return this.handleCompact();
      case "memory_rebuild_index":
        return this.handleRebuildIndex();
    }
  }

  private handleListFiles(
    frame: FrameOf<ClientFrame, "memory_list_files">,
  ): Omit<CommandResult, "reqId"> {
    const prefix = frame.prefix ?? "";
    const includeConflicts = frame.includeConflicts ?? true;
    const entries: MemoryFileEntry[] = [];
    for (const file of this.files.values()) {
      if (!includeConflicts && file.kind === "conflict") continue;
      if (prefix.length > 0 && !file.path.startsWith(prefix)) continue;
      const hasConflict = file.kind !== "conflict" && this.conflictPathsFor(file.path).length > 0;
      entries.push({
        path: file.path,
        kind: file.kind,
        bytes: utf8Bytes(file.content),
        revision: file.revision,
        updatedAt: file.updatedAt,
        synced: file.synced,
        virtualMerged: file.virtualMerged,
        hasConflict,
        ...(file.provenance !== undefined ? { provenance: file.provenance } : {}),
      });
    }
    entries.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
    return commandOk({ memoryFiles: entries });
  }

  private handleReadFile(
    frame: FrameOf<ClientFrame, "memory_read_file">,
  ): Omit<CommandResult, "reqId"> {
    const file = this.files.get(frame.path);
    if (!file) {
      return commandError({
        code: "not_found",
        reason: "memory_not_found",
        message: `Memory file not found: ${frame.path}`,
        retryable: false,
        details: { path: frame.path },
      });
    }
    const doc: MemoryFileDocument = {
      path: file.path,
      kind: file.kind,
      content: file.content,
      revision: file.revision,
      bytes: utf8Bytes(file.content),
      updatedAt: file.updatedAt,
      synced: file.synced,
      virtualMerged: file.virtualMerged,
      ...(frame.includeHistory === true
        ? { history: file.history.map((entry) => ({ ...entry })) }
        : {}),
      conflicts: file.kind === "conflict" ? [] : this.conflictPathsFor(file.path),
    };
    return commandOk({ memoryFile: doc });
  }

  private handleWriteFile(
    frame: FrameOf<ClientFrame, "memory_write_file">,
  ): Omit<CommandResult, "reqId"> {
    const path = frame.path.trim();
    const content = frame.content;
    const baseRevision = frame.baseRevision;
    const allowShrink = frame.allowShrink === true;

    if (path.length === 0) {
      return commandError({
        code: "invalid_request",
        reason: "memory_path_invalid",
        message: "Path is required.",
        retryable: false,
        details: { path },
      });
    }

    if (/\b(?:sk-live-[A-Za-z0-9]{12,}|ghp_[A-Za-z0-9]{20,})\b/.test(content)) {
      return commandError({
        code: "invalid_request",
        reason: "memory_secret_refused",
        message: "Memory write refused because content appears to contain a secret.",
        retryable: false,
        details: { rules: ["api_key"] },
      });
    }

    const kind = classifyMemoryFileKind(path);
    const cap = capBytesForKind(kind);
    const nextBytes = utf8Bytes(content);
    if (nextBytes > cap) {
      return commandError({
        code: "failed_precondition",
        reason: "memory_cap_exceeded",
        message: `Memory file ${path} (${nextBytes} bytes) exceeds cap (${cap} bytes).`,
        retryable: false,
        details: { path, bytes: nextBytes, maxBytes: cap },
      });
    }

    const existing = this.files.get(path);
    const now = this.hooks.now();
    const slug = slugifyPath(path);

    if (
      existing &&
      this.pendingSimulatedConflict.has(path) &&
      baseRevision !== undefined &&
      baseRevision === existing.revision
    ) {
      this.pendingSimulatedConflict.delete(path);
      const prevRev = existing.revision;
      existing.revisionNumber += 1;
      existing.revision = `rev-${slug}-${existing.revisionNumber}`;
      existing.updatedAt = now;
      existing.content = `${existing.content}\n- Updated on Mac Studio just before your save.`;
      existing.history.unshift({
        revision: existing.revision,
        previousRevision: prevRev,
        at: now,
        actor: "sync:mac-studio-desk",
        content: "Updated on Mac Studio just before your save.",
      });
      this.broadcastStatus();
      return commandError({
        code: "conflict",
        reason: "memory_conflict",
        message: "Memory file revision mismatch; reload current content and retry.",
        retryable: false,
        details: { currentRevision: existing.revision, currentContent: existing.content },
      });
    }

    if (existing && baseRevision !== undefined && baseRevision !== existing.revision) {
      return commandError({
        code: "conflict",
        reason: "memory_conflict",
        message: "Memory file revision mismatch; reload current content and retry.",
        retryable: false,
        details: { currentRevision: existing.revision, currentContent: existing.content },
      });
    }

    const oldBytes = existing ? utf8Bytes(existing.content) : 0;
    if (!allowShrink && existing && oldBytes > MEMORY_SHRINK_GATE_MIN_BYTES && nextBytes < oldBytes) {
      const dropPercent = Math.floor(((oldBytes - nextBytes) * 100) / oldBytes);
      if (dropPercent > MEMORY_SHRINK_GATE_MAX_DROP_PERCENT) {
        return commandError({
          code: "failed_precondition",
          reason: "memory_shrink_refused",
          message: `Memory write refused on ${path}: shrinking from ${oldBytes} to ${nextBytes} bytes (${dropPercent}% drop on >4 KiB file).`,
          retryable: false,
          details: { path, oldBytes, newBytes: nextBytes, dropPercent },
        });
      }
    }

    const delta = nextBytes - oldBytes;
    const currentBytes = this.totalFileBytes();
    if (delta > 0 && currentBytes + delta > MEMORY_FILES_HARD_BYTES) {
      return commandError({
        code: "failed_precondition",
        reason: "memory_store_full",
        message: BUDGET_FULL_MESSAGE,
        retryable: false,
        details: { currentBytes, projectedBytes: currentBytes + delta, hardBytes: MEMORY_FILES_HARD_BYTES },
      });
    }

    if (existing) {
      const previousRevision = existing.revision;
      existing.revisionNumber += 1;
      existing.revision = `rev-${slug}-${existing.revisionNumber}`;
      existing.content = content;
      existing.updatedAt = now;
      existing.history.unshift({
        revision: existing.revision,
        previousRevision,
        at: now,
        actor: "ui",
        content,
      });
      this.historyBytes += Math.max(256, Math.abs(delta));
      this.syncJournalBytes = Math.min(
        MEMORY_SYNC_JOURNAL_HARD_BYTES,
        this.syncJournalBytes + Math.max(512, nextBytes),
      );
      this.localSeq += 1;
      this.journalOps += 1;
      this.broadcastStatus();
      return commandOk({
        memoryEdit: {
          path: existing.path,
          revision: existing.revision,
          previousRevision,
          bytes: nextBytes,
          created: false,
        },
      });
    }

    const created = makeFakeMemoryFile(path, 1, now, content, [
      { revision: `rev-${slug}-1`, at: now, actor: "ui", content },
    ]);
    this.files.set(path, created);
    this.syncJournalBytes = Math.min(
      MEMORY_SYNC_JOURNAL_HARD_BYTES,
      this.syncJournalBytes + Math.max(512, nextBytes),
    );
    this.localSeq += 1;
    this.journalOps += 1;
    this.broadcastStatus();
    return commandOk({
      memoryEdit: { path: created.path, revision: created.revision, bytes: nextBytes, created: true },
    });
  }

  private handleSearch(
    frame: FrameOf<ClientFrame, "memory_search">,
  ): Omit<CommandResult, "reqId"> {
    const query = frame.query.trim();
    const needle = query.toLowerCase();
    const rawLimit =
      typeof frame.limit === "number" && Number.isFinite(frame.limit)
        ? frame.limit
        : MEMORY_SEARCH_DEFAULT_LIMIT;
    const limit = Math.max(1, Math.min(MEMORY_SEARCH_MAX_LIMIT, Math.floor(rawLimit)));

    const eligibleFiles = [...this.files.values()]
      .sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0))
      .filter((file) => {
        if (frame.scope === "project" && file.kind !== "project") return false;
        if (frame.scope === "thread" && file.kind !== "thread") return false;
        if (frame.scope === "user" && (file.kind === "project" || file.kind === "thread")) return false;
        if (frame.projectKey && file.path !== `projects/${frame.projectKey}.md`) return false;
        if (frame.threadId && file.path !== `threads/${frame.threadId}.md`) return false;
        return true;
      });

    const allHits: MemorySearchHit[] = [];
    for (const file of eligibleFiles) {
      const lines = file.content.split(/\r?\n/);
      const firstLine = (lines[0] ?? file.path).trim();

      if (needle.length === 0) {
        allHits.push({
          path: file.path,
          kind: file.kind,
          line: 1,
          endLine: 1,
          excerpt: firstLine,
          matchKind: "fts",
          score: 50,
          revision: file.revision,
          updatedAt: file.updatedAt,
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
          path: file.path,
          kind: file.kind,
          line: matchedLine.line,
          endLine: matchedLine.line,
          excerpt: matchedLine.text,
          matchKind: "exact",
          score: 420,
          revision: file.revision,
          updatedAt: file.updatedAt,
        });
      } else if (file.path.toLowerCase().includes(needle)) {
        allHits.push({
          path: file.path,
          kind: file.kind,
          line: 1,
          endLine: 1,
          excerpt: firstLine,
          matchKind: "fts",
          score: 210,
          revision: file.revision,
          updatedAt: file.updatedAt,
        });
      }
    }

    const hits = allHits.slice(0, limit);
    const incompleteReasons: MemoryIncompleteReason[] = [];
    if (this.indexState === "building") incompleteReasons.push("index_building");
    else if (this.indexState === "error") incompleteReasons.push("index_unavailable");
    if (allHits.length > limit) incompleteReasons.push("result_cap");

    const result: MemorySearchResult = {
      query,
      hits,
      incomplete: incompleteReasons.length > 0,
      incompleteReasons,
      scannedFiles: eligibleFiles.length,
    };
    return commandOk({ memorySearch: result });
  }

  private removeFileWithOverhead(path: string): boolean {
    const previousCount = this.files.size;
    if (!this.files.delete(path)) return false;
    if (this.fileBytesOverhead > 0 && previousCount > 0) {
      const share = Math.max(
        Math.floor(this.fileBytesOverhead / previousCount),
        Math.min(this.fileBytesOverhead, 1024 * 1024),
      );
      this.fileBytesOverhead = Math.max(0, this.fileBytesOverhead - share);
    }
    return true;
  }

  private handleForget(
    frame: FrameOf<ClientFrame, "memory_forget">,
  ): Omit<CommandResult, "reqId"> {
    const targetPath = frame.path?.trim();
    const targetSentence = frame.sentence?.trim();
    const targetMemoryId = frame.memoryId?.trim();
    const targetSourceId = frame.sourceId?.trim();

    if (!targetPath && !targetSentence && !targetMemoryId && !targetSourceId) {
      return commandError({
        code: "invalid_request",
        reason: "invalid_request",
        message: "At least one forget selector (path, sentence, memoryId, or sourceId) is required.",
        retryable: false,
      });
    }

    const tombstoneId = `tomb-${++this.forgetSeq}`;
    const removedFiles: string[] = [];
    const updatedFiles: string[] = [];
    let scrubbedHistoryEntries = 0;
    let removedConflicts = 0;

    if (targetPath && !targetSentence && !targetMemoryId && !targetSourceId) {
      for (const conflictPath of this.conflictPathsFor(targetPath)) {
        if (this.files.delete(conflictPath)) removedConflicts++;
      }
      const existing = this.files.get(targetPath);
      if (existing) {
        scrubbedHistoryEntries += existing.history.length;
        this.removeFileWithOverhead(targetPath);
        removedFiles.push(targetPath);
      }
    } else {
      const candidateFiles = targetPath
        ? [this.files.get(targetPath)].filter((f): f is FakeMemoryFile => f !== undefined)
        : [...this.files.values()];

      for (const file of candidateFiles) {
        let contentChanged = false;
        const sentenceNeedle = targetSentence?.toLowerCase() ?? "";
        const memoryIdNeedle = targetMemoryId ?? "";
        const sourceTag = targetSourceId ? `src:${targetSourceId}` : "";
        if (sentenceNeedle.length > 0 || memoryIdNeedle.length > 0 || sourceTag.length > 0) {
          const keptLines: string[] = [];
          for (const line of file.content.split(/\r?\n/)) {
            const trimmed = line.trim();
            const stripped = trimmed.replace(/^(?:[-*+]|\d+\.)\s+/, "").trim();
            const matchesSentence =
              sentenceNeedle.length > 0 &&
              (trimmed.toLowerCase() === sentenceNeedle ||
                stripped.toLowerCase() === sentenceNeedle ||
                trimmed.toLowerCase().includes(sentenceNeedle));
            const matchesMemoryId = memoryIdNeedle.length > 0 && line.includes(memoryIdNeedle);
            const matchesSource = sourceTag.length > 0 && line.includes(sourceTag);
            if (matchesSentence || matchesMemoryId || matchesSource) {
              contentChanged = true;
              continue;
            }
            keptLines.push(line);
          }
          if (contentChanged) file.content = keptLines.join("\n");
        }

        const prevHistCount = file.history.length;
        file.history = file.history.filter((entry) => {
          if (targetSourceId && (entry.source === targetSourceId || entry.content.includes(sourceTag))) {
            return false;
          }
          if (sentenceNeedle.length > 0 && entry.content.toLowerCase().includes(sentenceNeedle)) {
            return false;
          }
          if (memoryIdNeedle.length > 0 && entry.content.includes(memoryIdNeedle)) {
            return false;
          }
          return true;
        });
        const histRemoved = prevHistCount - file.history.length;
        scrubbedHistoryEntries += histRemoved;

        if (contentChanged || histRemoved > 0) {
          file.revisionNumber += 1;
          file.revision = `rev-${slugifyPath(file.path)}-${file.revisionNumber}`;
          file.updatedAt = this.hooks.now();
          if (this.fileBytesOverhead > 0) {
            this.fileBytesOverhead = Math.max(0, this.fileBytesOverhead - 64 * 1024);
          }
          updatedFiles.push(file.path);
        }
      }
    }

    const noop =
      removedFiles.length === 0 &&
      updatedFiles.length === 0 &&
      scrubbedHistoryEntries === 0 &&
      removedConflicts === 0;
    if (!noop) {
      this.tombstoneCount += 1;
      this.localSeq += 1;
      this.journalOps += 1;
    }

    const result: MemoryForgetResult = {
      tombstoneId,
      removedFiles,
      updatedFiles,
      scrubbedHistoryEntries,
      purgedOps: noop ? 0 : 1,
      removedConflicts,
      noop,
    };
    this.broadcastStatus();
    return commandOk({ memoryForget: result });
  }

  private handleSyncNow(
    frame: FrameOf<ClientFrame, "memory_sync_now">,
  ): Omit<CommandResult, "reqId"> {
    const now = this.hooks.now();
    this.peers = this.peers.map((peer) => {
      if (frame.deviceId && peer.deviceId !== frame.deviceId) return peer;
      if (peer.state === "syncing" || peer.state === "connecting") {
        return {
          deviceId: peer.deviceId,
          ...(peer.nodeId !== undefined ? { nodeId: peer.nodeId } : {}),
          ...(peer.name !== undefined ? { name: peer.name } : {}),
          state: "caught_up",
          lastSeenAt: now,
          lastSyncedAt: now,
          pendingOps: 0,
          snapshotNeeded: false,
        };
      }
      if (peer.state === "caught_up" || peer.state === "idle") {
        return { ...peer, lastSeenAt: now, lastSyncedAt: now };
      }
      return peer;
    });
    this.syncJournalBytes = Math.min(this.syncJournalBytes, 256 * 1024);
    this.inboxOps = 0;
    this.inboxBytes = 0;
    const status = this.getStatus();
    this.broadcastStatus();
    return commandOk({ memoryStatus: status });
  }

  private handleCompact(): Omit<CommandResult, "reqId"> {
    const freedHistory = Math.floor(this.historyBytes * 0.45);
    const freedQueue = Math.floor(this.syncJournalBytes * 0.35);
    const journalDeletedOps = Math.floor(this.journalOps * 0.4);
    const inboxPrunedOps = this.inboxOps;
    const historyTrimmedEntries = freedHistory > 0 ? 4 : 0;

    this.historyBytes = Math.max(0, this.historyBytes - freedHistory);
    this.syncJournalBytes = Math.max(0, this.syncJournalBytes - freedQueue);
    this.journalOps = Math.max(0, this.journalOps - journalDeletedOps);
    this.inboxOps = 0;
    this.inboxBytes = 0;

    const result: MemoryCompactResult = {
      journalDeletedOps,
      inboxPrunedOps,
      historyTrimmedEntries,
      reclaimedBytes: freedHistory + freedQueue,
      budget: this.buildBudget(),
    };
    this.broadcastStatus();
    return commandOk({ memoryCompact: result });
  }

  private handleRebuildIndex(): Omit<CommandResult, "reqId"> {
    this.indexState = "ready";
    this.indexError = undefined;
    this.broadcastStatus();
    return commandOk({
      memoryRebuildIndex: {
        indexedFiles: this.files.size,
        durationMs: 24,
        indexState: this.indexState,
      },
    });
  }

  /** Simulates a remote device updating a file while this client is editing or offline (tests). */
  simulateRemoteEdit(path: string, content: string, actor = "sync:mac-studio-desk"): void {
    const existing = this.files.get(path);
    if (!existing) return;
    const updatedAt = this.hooks.now();
    const prevRev = existing.revision;
    const nextRevisionNumber = existing.revisionNumber + 1;
    const nextRevision = `rev-${slugifyPath(path)}-${nextRevisionNumber}`;
    const updated = makeFakeMemoryFile(path, nextRevisionNumber, updatedAt, content, [
      { revision: nextRevision, previousRevision: prevRev, at: updatedAt, actor, content },
      ...existing.history,
    ]);
    this.files.set(path, updated);
    this.broadcastStatus();
  }
}
