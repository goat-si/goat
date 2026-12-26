// In-page demo/test backing store for Settings > Memory and Pen 2 sync scenes.
// Speaks the exact Rust-generated `@goat2/contracts-rs` wire types and error shapes (1:1 with MS-H).
import {
  MEMORY_FILES_HARD_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_SHRINK_GATE_MAX_DROP_PERCENT,
  MEMORY_SHRINK_GATE_MIN_BYTES,
  MEMORY_SYNC_JOURNAL_HARD_BYTES,
  MEMORY_SYNC_JOURNAL_TARGET_BYTES,
  type MemoryBudgetSnapshot,
  type MemoryCompactResult,
  type MemoryDreamPendingApproval,
  type MemoryDreamReport,
  type MemoryEpisodicRetention,
  type MemoryFileDocument,
  type MemoryFileEntry,
  type MemoryForgetResult,
  type MemoryHistoryRun,
  type MemoryHistoryRunKind,
  type MemoryIndexState,
  type MemoryStatusSnapshot,
  type MemorySemanticActionKind,
  type MemorySemanticStatus,
  type MemorySyncPeerStatus,
  type TurnMemoryReceipt,
} from "./memory.ts";
import {
  buildBaseHistoryRuns,
  buildBaseMemoryFiles,
  buildBaseRunPreImages,
  buildFakeEffectivePromptPreview,
  buildInitialSemanticStatus,
  buildSceneConflictFiles,
  buildScenePeers,
  buildSimpleUnifiedDiff,
  capBytesForKind,
  classifyMemoryFileKind,
  makeFakeMemoryFile,
  searchFakeMemoryFiles,
  slugifyPath,
  fakeMemoryFileEntry,
  utf8Bytes,
  type FakeMemoryFile,
} from "./fakeMemoryFixtures.ts";
import type { ClientFrame, CommandError, CommandResult, CommandValue, FrameOf, HostFrame } from "./wire.ts";
import { FakeExternalSources } from "./fakeExternalSources.ts";
import { resolveFakeDreamReview } from "./fakeMemoryReview.ts";

export { classifyMemoryFileKind };

export type MemorySceneKind =
  | "memory"
  | "memory-conflict"
  | "memory-full"
  | "memory-sync-degraded";

import type { MemoryCommandFrame, MemoryV2CommandFrame } from "./fakeMemoryCommands.ts";
export type { MemoryCommandFrame, MemoryV2CommandFrame } from "./fakeMemoryCommands.ts";

const SEMANTIC_ACTIONS: ReadonlySet<string> = new Set<MemorySemanticActionKind>([
  "download", "unload", "prewarm", "rebuild",
]);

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
  private readonly externalSources = new FakeExternalSources();
  private readonly pendingSimulatedConflict = new Set<string>();
  private dreamReview: MemoryDreamPendingApproval | null = null;
  private readonly turnReceipts = new Map<string, TurnMemoryReceipt>();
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
  private runSeq = 0;
  private readonly historyRuns: MemoryHistoryRun[] = [];
  private readonly runPreImages = new Map<string, Map<string, string | null>>();
  private readonly tombstonedPaths = new Set<string>();
  private readonly botExclusions = new Map<string, boolean>();
  private semantic: MemorySemanticStatus;
  private episodicRetention: MemoryEpisodicRetention = "90d";
  private dreamEnabled = true;
  private dreamRequireL1Approval = true;
  private dreamLeaderDevice: string | null = "Mac Studio";
  private dreamPendingSessions = 7;
  private dreamLastRunAt: string | null = "2026-12-02T04:00:00Z";
  private dreamStage: string | null = null;
  private dreamModel: import("@goat2/contracts-rs").MemoryDreamModelConfig = { mode: "auto" };
  private hasGitDir = false;

  constructor(kind: MemorySceneKind, hooks: FakeMemoryHooks) {
    this.hooks = hooks;
    for (const file of buildBaseMemoryFiles()) this.files.set(file.path, file);
    for (const file of buildSceneConflictFiles(kind)) this.files.set(file.path, file);
    if (kind === "memory-conflict") this.pendingSimulatedConflict.add("USER.md");
    this.historyRuns.push(...buildBaseHistoryRuns());
    for (const [id, map] of buildBaseRunPreImages()) this.runPreImages.set(id, map);
    this.semantic = buildInitialSemanticStatus(kind, this.files.size);

    const actualInitialBytes = this.actualFileBytes();
    const targetInitialBytes =
      kind === "memory-full"
        ? MEMORY_FILES_HARD_BYTES
        : kind === "memory-sync-degraded"
          ? 40 * 1024 * 1024
          : 18 * 1024 * 1024;
    this.fileBytesOverhead = Math.max(0, targetInitialBytes - actualInitialBytes);

    if (kind === "memory-sync-degraded") {
      this.dreamPendingSessions = 12;
      this.indexState = "building";
      this.indexBytes = Math.round(1.9 * 1024 * 1024);
      this.syncJournalBytes = 24 * 1024 * 1024;
      this.journalOps = 190;
      this.inboxOps = 3;
      this.inboxBytes = 18 * 1024;
      this.snapshotNeeded = true;
    }
    this.peers = buildScenePeers(kind);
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
    readonly memoryEpisodicRetention?: MemoryEpisodicRetention;
    readonly memoryDreamEnabled?: boolean;
    readonly memoryDreamRequireL1Approval?: boolean;
    readonly memoryDreamModel?: import("@goat2/contracts-rs").MemoryDreamModelConfig;
    readonly memorySemanticEnabled?: boolean;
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
    if (patch.memoryEpisodicRetention !== undefined && patch.memoryEpisodicRetention !== this.episodicRetention) {
      this.episodicRetention = patch.memoryEpisodicRetention;
      changed = true;
    }
    if (patch.memoryDreamEnabled !== undefined && patch.memoryDreamEnabled !== this.dreamEnabled) {
      this.dreamEnabled = patch.memoryDreamEnabled;
      changed = true;
    }
    if (
      patch.memoryDreamRequireL1Approval !== undefined &&
      patch.memoryDreamRequireL1Approval !== this.dreamRequireL1Approval
    ) {
      this.dreamRequireL1Approval = patch.memoryDreamRequireL1Approval;
      changed = true;
    }
    if (patch.memoryDreamModel !== undefined) { this.dreamModel = patch.memoryDreamModel; changed = true; }
    if (patch.memorySemanticEnabled !== undefined && patch.memorySemanticEnabled !== this.semantic.enabled) {
      this.semantic = {
        ...this.semantic,
        enabled: patch.memorySemanticEnabled,
        state: patch.memorySemanticEnabled ? "ready_warm" : "disabled",
        ramBytes: patch.memorySemanticEnabled ? 89 * 1024 * 1024 : 0,
      };
      changed = true;
    }
    if (changed) this.broadcastStatus();
  }

  setDreamStageForTest(stage: string | null): void {
    this.dreamStage = stage;
    this.broadcastStatus();
  }

  setDreamReviewForTest(proposal: MemoryDreamPendingApproval | null): void { this.dreamReview = proposal; this.broadcastStatus(); }

  setTurnReceiptForTest(receipt: TurnMemoryReceipt): void { this.turnReceipts.set(`${receipt.threadId}/${receipt.turnId}`, receipt); }

  setHasGitDirForTest(hasGitDir: boolean): void {
    this.hasGitDir = hasGitDir;
    this.broadcastStatus();
  }

  setBotExclusionForTest(botId: string, excludeSharedMemory: boolean): void {
    this.botExclusions.set(botId, excludeSharedMemory);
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
      memoryRootPath: "/Users/demo/.goat/memory",
      semantic: { ...this.semantic },
      episodicRetention: this.episodicRetention,
      dreamEnabled: this.dreamEnabled,
      dreamRequireL1Approval: this.dreamRequireL1Approval,
      ...(this.dreamLeaderDevice !== null ? { dreamLeaderDevice: this.dreamLeaderDevice } : {}),
      dreamPendingSessions: this.dreamPendingSessions,
      ...(this.dreamLastRunAt !== null ? { dreamLastRunAt: this.dreamLastRunAt } : {}),
      ...(this.dreamStage !== null ? { dreamStage: this.dreamStage } : {}),
      hasGitDir: this.hasGitDir,
      dreamModel: this.dreamModel,
      dreamResolvedMode: this.dreamModel.mode === "deterministic_only" ? "deterministic" : "agentic",
      ...(this.dreamModel.mode === "deterministic_only"
        ? { dreamFallbackReason: "deterministic_only_selected" }
        : {
            dreamResolvedModel: this.dreamModel.mode === "pinned" && this.dreamModel.selection
              ? `${this.dreamModel.selection.instanceId}/${this.dreamModel.selection.model}`
              : "codex/gpt-6-luna",
          }),
      dreamLastRunTier: "agentic",
      dreamLastRunModel: "codex/gpt-6-luna",
      dreamLastRunSummary: "3 turns · 1.4s",
      // Like the host, announce the staged proposal so clients reload it when it changes.
      ...(this.dreamReview ? { pendingL1Approvals: this.dreamReview.approvals ?? [this.dreamReview] } : {}),
    };
  }

  handleCommand(frame: MemoryCommandFrame | MemoryV2CommandFrame): Omit<CommandResult, "reqId"> {
    switch (frame.type) {
      case "memory_list_files": return this.handleListFiles(frame);
      case "memory_read_file": return this.handleReadFile(frame);
      case "memory_write_file": return this.handleWriteFile(frame);
      case "memory_search": return this.handleSearch(frame);
      case "memory_forget": return this.handleForget(frame);
      case "memory_sync_now": return this.handleSyncNow(frame);
      case "memory_compact": return this.handleCompact();
      case "memory_rebuild_index": return this.handleRebuildIndex();
      case "memory_external_sources":
      case "memory_external_source_add":
      case "memory_external_source_refresh":
      case "memory_external_source_remove": return this.externalSources.handle(frame, this.hooks.now());
      default: return this.handleExtendedCommand(frame);
    }
  }

  handleExtendedCommand(frame: MemoryV2CommandFrame): Omit<CommandResult, "reqId"> {
    switch (frame.type) {
      case "memory_dream_now": return this.handleDreamNow(frame.dryRun === true);
      case "memory_cancel_dream":
        this.dreamStage = null;
        this.broadcastStatus();
        return commandOk({});
      case "memory_dream_pending": return commandOk({ ...(this.dreamReview ? { memoryDreamPending: this.dreamReview } : {}) });
      case "memory_dream_resolve":
      case "memory_approve_pending_l1":
      case "memory_reject_pending_l1":
        return resolveFakeDreamReview(frame, this.dreamReview, this.files, this.hooks.now(), () => {
          this.dreamReview = null; this.broadcastStatus();
        });
      case "memory_turn_receipt": {
        const receipt = this.turnReceipts.get(`${frame.threadId}/${frame.turnId}`);
        return commandOk({ ...(receipt ? { memoryTurnReceipt: receipt } : {}) });
      }
      case "memory_list_history_runs": return this.handleListHistoryRuns(frame.limit, frame.kind);
      case "memory_revert_run": return this.handleRevertRun(frame.runId, frame.path);
      case "memory_semantic_action":
        return SEMANTIC_ACTIONS.has(frame.action)
          ? this.handleSemanticAction(frame.action as MemorySemanticActionKind)
          : commandError({
              code: "invalid_request",
              reason: "invalid_request",
              message: "unsupported memory semantic action",
              retryable: false,
            });
      case "memory_effective_prompt": return this.handleEffectivePrompt(frame.botId ?? null);
      case "memory_remove_file": return this.handleRemoveFile(frame.path, frame.baseRevision);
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
      entries.push(fakeMemoryFileEntry(file, hasConflict));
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

    // The file was deleted since the edit began. An empty base says that the person knows it, and only creates the file.
    if (baseRevision !== undefined && baseRevision !== "") {
      return commandError({
        code: "conflict",
        reason: "memory_conflict",
        message: "Memory file revision mismatch; reload current content and retry.",
        retryable: false,
        details: { currentRevision: "", currentContent: "" },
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
    const result = searchFakeMemoryFiles(this.files, this.indexState, {
      query: frame.query,
      ...(frame.scope !== undefined ? { scope: frame.scope } : {}),
      ...(frame.projectKey !== undefined ? { projectKey: frame.projectKey } : {}),
      ...(frame.threadId !== undefined ? { threadId: frame.threadId } : {}),
      ...(frame.limit !== undefined ? { limit: frame.limit } : {}),
    });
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

  resetBotMemory(botId: string): string[] {
    const removed = [...this.files.keys()].filter((k) => k.startsWith(`bots/${botId}/`) && this.removeFileWithOverhead(k));
    if (removed.length > 0) this.broadcastStatus();
    return removed;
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
        this.tombstonedPaths.add(targetPath);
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

  private handleDreamNow(dryRun: boolean): Omit<CommandResult, "reqId"> {
    const pending = this.dreamPendingSessions;
    const now = this.hooks.now();
    const runId = dryRun ? `dry-run-dream-${++this.runSeq}` : `run-dream-${++this.runSeq}`;
    const report: MemoryDreamReport = {
      runId,
      status: "completed",
      startedAt: now,
      finishedAt: now,
      threadsScanned: pending,
      turnsScanned: pending,
      factsExtracted: dryRun ? 0 : pending,
      factsVerified: dryRun ? 0 : pending,
      factsRejectedUnverified: 0,
      factsWritten: dryRun ? 0 : pending,
      duplicatesPruned: 0,
      staleEntriesDecayed: 0,
      deferredContradictions: 0,
      conflicts: [],
      watermarks: [],
      bounded: false,
    };
    if (!dryRun) {
      this.dreamLastRunAt = now;
      this.dreamPendingSessions = 0;
      this.dreamStage = null;
      this.historyRuns.unshift({
        runId,
        kind: "dreaming",
        at: now,
        actor: "dream",
        deviceId: this.deviceId,
        summary: `Consolidated ${pending} pending sessions across memory pages.`,
        revertible: true,
        files: [],
      });
      this.broadcastStatus();
    }
    return commandOk({ memoryDream: report });
  }

  private handleListHistoryRuns(
    limit?: number,
    kind?: MemoryHistoryRunKind,
  ): Omit<CommandResult, "reqId"> {
    const filtered = kind ? this.historyRuns.filter((run) => run.kind === kind) : this.historyRuns;
    const capped = typeof limit === "number" && limit > 0 ? filtered.slice(0, Math.floor(limit)) : filtered;
    return commandOk({ memoryHistoryRuns: capped.map((run) => ({ ...run, files: [...run.files] })) } as unknown as CommandValue);
  }

  private handleRevertRun(runId: string, pathFilter?: string): Omit<CommandResult, "reqId"> {
    const idx = this.historyRuns.findIndex((run) => run.runId === runId);
    if (idx < 0) {
      return commandError({
        code: "not_found",
        reason: "memory_not_found",
        message: `History run not found: ${runId}`,
        retryable: false,
      });
    }
    const target = this.historyRuns[idx];
    if (!target) {
      return commandError({ code: "not_found", reason: "memory_not_found", message: "Run not found.", retryable: false });
    }
    const now = this.hooks.now();
    const revertRunId = `run-revert-${++this.runSeq}`;
    const preImages = this.runPreImages.get(runId);
    const paths = pathFilter ? [pathFilter] : target.files.map((f) => f.path);
    const restoredFiles: string[] = [];
    let skippedTombstoned = 0;
    for (const filePath of paths) {
      if (this.tombstonedPaths.has(filePath)) {
        skippedTombstoned += 1;
        continue;
      }
      if (preImages?.has(filePath)) {
        const before = preImages.get(filePath) ?? null;
        if (before === null) {
          this.files.delete(filePath);
        } else {
          const cur = this.files.get(filePath);
          const nextNum = (cur?.revisionNumber ?? 0) + 1;
          this.files.set(
            filePath,
            makeFakeMemoryFile(filePath, nextNum, now, before, [
              { revision: `rev-${slugifyPath(filePath)}-${nextNum}`, at: now, actor: "revert", content: before },
              ...(cur?.history ?? []),
            ]),
          );
        }
      }
      restoredFiles.push(filePath);
    }
    this.historyRuns[idx] = { ...target, revertedBy: revertRunId };
    this.historyRuns.unshift({
      runId: revertRunId,
      kind: "revert",
      at: now,
      actor: "ui",
      deviceId: this.deviceId,
      summary: `Reverted ${runId} (${restoredFiles.length} ${restoredFiles.length === 1 ? "file" : "files"}).`,
      revertible: false,
      files: [],
    });
    this.broadcastStatus();
    return commandOk({
      memoryRevert: { revertRunId, targetRunId: runId, restoredFiles, skippedTombstoned, mergedWithLaterEdits: [] },
    } as unknown as CommandValue);
  }

  private handleSemanticAction(action: MemorySemanticActionKind): Omit<CommandResult, "reqId"> {
    if (action === "download" || action === "prewarm") {
      this.semantic = { ...this.semantic, enabled: true, state: "ready_warm", downloadPercent: 100, ramBytes: 89 * 1024 * 1024 };
    } else if (action === "unload") {
      this.semantic = { ...this.semantic, state: "ready_unloaded", ramBytes: 0 };
    } else if (action === "rebuild") {
      this.semantic = {
        ...this.semantic,
        state: this.semantic.enabled ? "ready_warm" : "disabled",
        indexedChunks: this.files.size * 3,
        staleFiles: 0,
      };
    }
    this.broadcastStatus();
    return commandOk({ memorySemantic: { ...this.semantic } } as unknown as CommandValue);
  }

  private handleEffectivePrompt(botId: string | null): Omit<CommandResult, "reqId"> {
    const excludeSharedMemory = botId !== null ? (this.botExclusions.get(botId) ?? false) : false;
    const preview = buildFakeEffectivePromptPreview(this.files, botId, excludeSharedMemory);
    return commandOk({ memoryEffectivePrompt: preview } as unknown as CommandValue);
  }

  private handleRemoveFile(path: string, baseRevision?: string): Omit<CommandResult, "reqId"> {
    const existing = this.files.get(path);
    if (!existing) {
      return commandError({
        code: "not_found",
        reason: "memory_not_found",
        message: `Memory file not found: ${path}`,
        retryable: false,
      });
    }
    if (baseRevision !== undefined && baseRevision !== existing.revision) {
      return commandError({
        code: "conflict",
        reason: "memory_conflict",
        message: "Memory file revision mismatch; reload current content and retry.",
        retryable: false,
        details: { currentRevision: existing.revision, currentContent: existing.content },
      });
    }
    const now = this.hooks.now();
    const runId = `run-remove-${++this.runSeq}`;
    this.runPreImages.set(runId, new Map([[path, existing.content]]));
    this.removeFileWithOverhead(path);
    this.historyRuns.unshift({
      runId,
      kind: "remove",
      at: now,
      actor: "ui",
      deviceId: this.deviceId,
      summary: `Removed ${path} (can be reverted from History).`,
      revertible: true,
      files: [
        {
          pageId: path,
          path,
          beforeRevision: existing.revision,
          unifiedDiff: buildSimpleUnifiedDiff(path, existing.content, null),
          factsAdded: 0,
          factsMovedToHistory: 0,
          factsRemoved: existing.content.split(/\r?\n/).filter((l) => l.trim().startsWith("-")).length,
        },
      ],
    });
    this.broadcastStatus();
    return commandOk({ memoryRemove: { path, runId, removed: true } } as unknown as CommandValue);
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
