// Wire parsers for Memory v2 status, dream reports, and history runs.
import type {
  MemoryDreamModelConfig,
  MemoryDreamModelMode,
  MemoryDreamReport,
  MemoryDreamRunOutcome,
  MemoryEpisodicRetention,
  MemoryHistoryRun,
  MemoryHistoryRunFileDiff,
  MemoryHistoryRunKind,
  MemorySemanticState,
  MemorySemanticStatus,
  MemoryStatusSnapshot,
  ModelSelection,
} from "@goat2/contracts-rs";

export const MEMORY_DEFAULT_SEMANTIC_MODEL_ID = "hotchpotch/bekko-embedding-v1-a8m";

/** Normalized Memory v2 status fields, defaulted for hosts that predate them. */
export interface MemoryStatusDetail {
  readonly hasV2Fields: boolean;
  readonly memoryRootPath: string | null;
  readonly semantic: MemorySemanticStatus;
  readonly episodicRetention: MemoryEpisodicRetention;
  readonly dreamEnabled: boolean;
  readonly dreamRequireL1Approval: boolean;
  readonly dreamLeaderDevice: string | null;
  readonly dreamPendingSessions: number;
  readonly dreamLastRunAt: string | null;
  readonly dreamStage: string | null;
  readonly hasGitDir: boolean;
  readonly dreamModel: MemoryDreamModelConfig;
  readonly dreamResolvedModel: string | null;
  readonly dreamResolvedMode: "agentic" | "deterministic" | null;
  readonly dreamFallbackReason: string | null;
  readonly dreamLastRunTier: string | null;
  readonly dreamLastRunModel: string | null;
  readonly dreamLastRunSummary: string | null;
  /** Recently settled Dreaming runs, newest first; empty for hosts that predate the field. */
  readonly dreamRecentOutcomes: readonly MemoryDreamRunOutcome[];
}

const SEMANTIC_STATES: ReadonlySet<string> = new Set<MemorySemanticState>([
  "disabled", "not_downloaded", "downloading", "ready_warm",
  "ready_unloaded", "fallback_fts_only", "error",
]);
const EPISODIC_RETENTIONS: ReadonlySet<string> = new Set<MemoryEpisodicRetention>(["never", "30d", "90d"]);
const DREAM_STATUSES: ReadonlySet<string> = new Set<MemoryDreamReport["status"]>([
  "idle", "running", "completed", "skipped", "failed",
]);
const HISTORY_RUN_KINDS: ReadonlySet<string> = new Set<MemoryHistoryRunKind>([
  "extraction", "dreaming", "edit", "remove", "revert",
]);
const DREAM_MODEL_MODES: ReadonlySet<string> = new Set<MemoryDreamModelMode>([
  "auto", "pinned", "deterministic_only",
]);

export function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function readString(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

export function readNonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

export function readNonNegativeNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;
}

export function readBool(value: unknown, fallback: boolean): boolean {
  return typeof value === "boolean" ? value : fallback;
}

export function readStringArray(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
}

/** Spreads `{ [key]: value }` only when present, matching the generated optional wire fields. */
export function optionalField<K extends string, V>(key: K, value: V | null): { [P in K]?: V } {
  return (value === null ? {} : { [key]: value }) as { [P in K]?: V };
}

export function pickField(record: Record<string, unknown>, camel: string, snake?: string): unknown {
  return record[camel] !== undefined ? record[camel] : snake !== undefined ? record[snake] : undefined;
}

export function readInt(record: Record<string, unknown>, camel: string, snake?: string): number {
  return Math.round(readNonNegativeNumber(pickField(record, camel, snake)) ?? 0);
}

export function parseSemanticStatus(raw: unknown): MemorySemanticStatus {
  const rec = isRecord(raw) ? raw : {};
  const rawState = readString(pickField(rec, "state"));
  const state: MemorySemanticState =
    rawState !== null && SEMANTIC_STATES.has(rawState) ? (rawState as MemorySemanticState) : "not_downloaded";
  const dlRaw = readNonNegativeNumber(pickField(rec, "downloadPercent", "download_percent"));
  const rawBuild = pickField(rec, "vectorBuild", "vector_build");
  const build = isRecord(rawBuild) ? rawBuild : {};
  const reason = readNonEmptyString(pickField(build, "reason"));
  const provider = readNonEmptyString(pickField(build, "provider"));
  const outcome = readNonEmptyString(pickField(build, "outcome"));
  const items = readNonNegativeNumber(pickField(build, "items"));
  const chunks = readNonNegativeNumber(pickField(build, "chunks"));
  const reused = readNonNegativeNumber(pickField(build, "reusedChunks", "reused_chunks"));
  const duration = readNonNegativeNumber(pickField(build, "durationMs", "duration_ms"));
  return {
    enabled: readBool(pickField(rec, "enabled"), false),
    state,
    modelId: readNonEmptyString(pickField(rec, "modelId", "model_id")) ?? MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
    ...(dlRaw === null ? {} : { downloadPercent: Math.min(100, Math.round(dlRaw)) }),
    indexedChunks: readInt(rec, "indexedChunks", "indexed_chunks"),
    staleFiles: readInt(rec, "staleFiles", "stale_files"),
    ...optionalField("lastBuiltAt", readNonEmptyString(pickField(rec, "lastBuiltAt", "last_built_at"))),
    ...(reason !== null && provider !== null && outcome !== null && items !== null && chunks !== null
      ? {
          vectorBuild: {
            reason,
            provider,
            outcome,
            items,
            chunks,
            ...(reused === null ? {} : { reusedChunks: reused }),
            ...(duration === null ? {} : { durationMs: duration }),
            ...optionalField("error", readNonEmptyString(pickField(build, "error"))),
          },
        }
      : {}),
    ramBytes: readInt(rec, "ramBytes", "ram_bytes"),
    ...optionalField("error", readNonEmptyString(pickField(rec, "error"))),
  };
}

function parseDreamModelConfig(raw: unknown): MemoryDreamModelConfig {
  if (!isRecord(raw)) return { mode: "auto" };
  const modeRaw = readString(pickField(raw, "mode"));
  const mode: MemoryDreamModelMode =
    modeRaw !== null && DREAM_MODEL_MODES.has(modeRaw) ? (modeRaw as MemoryDreamModelMode) : "auto";
  const rawSel = pickField(raw, "selection");
  if (mode === "pinned" && isRecord(rawSel)) {
    const instanceId = readNonEmptyString(pickField(rawSel, "instanceId", "instance_id"));
    const model = readNonEmptyString(pickField(rawSel, "model"));
    if (instanceId !== null && model !== null) {
      const options = pickField(rawSel, "options");
      const selection: ModelSelection = Array.isArray(options)
        ? { instanceId, model, options: options as NonNullable<ModelSelection["options"]> }
        : { instanceId, model };
      return { mode: "pinned", selection };
    }
  }
  return { mode: mode === "pinned" ? "auto" : mode };
}

export function readMemoryStatusDetail(status: MemoryStatusSnapshot): MemoryStatusDetail {
  const rec: Record<string, unknown> = isRecord(status) ? status : {};
  const retRaw = readString(pickField(rec, "episodicRetention", "episodic_retention"));

  const hasV2Fields =
    pickField(rec, "memoryRootPath", "memory_root_path") !== undefined ||
    pickField(rec, "semantic") !== undefined ||
    retRaw !== null ||
    pickField(rec, "dreamEnabled", "dream_enabled") !== undefined ||
    pickField(rec, "dreamRequireL1Approval", "dream_require_l1_approval") !== undefined ||
    pickField(rec, "dreamLeaderDevice", "dream_leader_device") !== undefined ||
    pickField(rec, "dreamStage", "dream_stage") !== undefined ||
    pickField(rec, "dreamModel", "dream_model") !== undefined ||
    pickField(rec, "hasGitDir", "has_git_dir") !== undefined;
  const resolvedModeRaw = readNonEmptyString(pickField(rec, "dreamResolvedMode", "dream_resolved_mode"));
  const dreamResolvedMode =
    resolvedModeRaw === "agentic" || resolvedModeRaw === "deterministic" ? resolvedModeRaw : null;
  return {
    hasV2Fields,
    memoryRootPath: readNonEmptyString(pickField(rec, "memoryRootPath", "memory_root_path")),
    semantic: parseSemanticStatus(pickField(rec, "semantic")),
    episodicRetention:
      retRaw !== null && EPISODIC_RETENTIONS.has(retRaw) ? (retRaw as MemoryEpisodicRetention) : "90d",
    dreamEnabled: readBool(pickField(rec, "dreamEnabled", "dream_enabled"), false),
    dreamRequireL1Approval: readBool(pickField(rec, "dreamRequireL1Approval", "dream_require_l1_approval"), false),
    dreamLeaderDevice: readNonEmptyString(pickField(rec, "dreamLeaderDevice", "dream_leader_device")),
    dreamPendingSessions: readInt(rec, "dreamPendingSessions", "dream_pending_sessions"),
    dreamLastRunAt: readNonEmptyString(pickField(rec, "dreamLastRunAt", "dream_last_run_at")),
    dreamStage: readNonEmptyString(pickField(rec, "dreamStage", "dream_stage")),
    hasGitDir: readBool(pickField(rec, "hasGitDir", "has_git_dir"), false),
    dreamModel: parseDreamModelConfig(pickField(rec, "dreamModel", "dream_model")),
    dreamResolvedModel: readNonEmptyString(pickField(rec, "dreamResolvedModel", "dream_resolved_model")),
    dreamResolvedMode,
    dreamFallbackReason: readNonEmptyString(pickField(rec, "dreamFallbackReason", "dream_fallback_reason")),
    dreamLastRunTier: readNonEmptyString(pickField(rec, "dreamLastRunTier", "dream_last_run_tier")),
    dreamLastRunModel: readNonEmptyString(pickField(rec, "dreamLastRunModel", "dream_last_run_model")),
    dreamLastRunSummary: readNonEmptyString(pickField(rec, "dreamLastRunSummary", "dream_last_run_summary")),
    dreamRecentOutcomes: parseDreamRunOutcomes(pickField(rec, "dreamRecentOutcomes", "dream_recent_outcomes")),
  };
}

function parseDreamRunOutcome(raw: unknown): MemoryDreamRunOutcome | null {
  if (!isRecord(raw)) return null;
  const runId = readNonEmptyString(pickField(raw, "runId", "run_id"));
  const status = readString(pickField(raw, "status"));
  if (runId === null || status === null || !DREAM_STATUSES.has(status)) return null;
  return {
    runId,
    status: status as MemoryDreamRunOutcome["status"],
    finishedAt: readString(pickField(raw, "finishedAt", "finished_at")) ?? "",
    factsWritten: readInt(raw, "factsWritten", "facts_written"),
    ...optionalField("fallbackReason", readNonEmptyString(pickField(raw, "fallbackReason", "fallback_reason"))),
    ...optionalField("note", readNonEmptyString(pickField(raw, "note"))),
    ...optionalField("error", readNonEmptyString(pickField(raw, "error"))),
  };
}

export function parseDreamRunOutcomes(raw: unknown): MemoryDreamRunOutcome[] {
  return Array.isArray(raw)
    ? raw.map(parseDreamRunOutcome).filter((o): o is MemoryDreamRunOutcome => o !== null)
    : [];
}

function parseHistoryRunFileDiff(raw: unknown): MemoryHistoryRunFileDiff | null {
  if (!isRecord(raw)) return null;
  const path = readString(pickField(raw, "path"));
  if (path === null) return null;
  return {
    pageId: readString(pickField(raw, "pageId", "page_id")) ?? path,
    path,
    ...optionalField("beforeRevision", readString(pickField(raw, "beforeRevision", "before_revision"))),
    ...optionalField("afterRevision", readString(pickField(raw, "afterRevision", "after_revision"))),
    unifiedDiff: readString(pickField(raw, "unifiedDiff", "unified_diff")) ?? "",
    factsAdded: readInt(raw, "factsAdded", "facts_added"),
    factsMovedToHistory: readInt(raw, "factsMovedToHistory", "facts_moved_to_history"),
    factsRemoved: readInt(raw, "factsRemoved", "facts_removed"),
  };
}

export function parseHistoryRun(raw: unknown): MemoryHistoryRun | null {
  if (!isRecord(raw)) return null;
  const runId = readString(pickField(raw, "runId", "run_id"));
  const rawKind = readString(pickField(raw, "kind"));
  const at = readString(pickField(raw, "at"));
  if (runId === null || rawKind === null || !HISTORY_RUN_KINDS.has(rawKind) || at === null) return null;
  const rawFiles = pickField(raw, "files");
  const files: MemoryHistoryRunFileDiff[] = Array.isArray(rawFiles)
    ? rawFiles.map(parseHistoryRunFileDiff).filter((f): f is MemoryHistoryRunFileDiff => f !== null)
    : [];
  return {
    runId,
    kind: rawKind as MemoryHistoryRunKind,
    at,
    actor: readString(pickField(raw, "actor")) ?? "system",
    deviceId: readString(pickField(raw, "deviceId", "device_id")) ?? "local",
    summary: readString(pickField(raw, "summary")) ?? "",
    revertible: readBool(pickField(raw, "revertible"), false),
    ...optionalField("revertedBy", readString(pickField(raw, "revertedBy", "reverted_by"))),
    files,
  };
}

export function parseDreamReport(raw: unknown): MemoryDreamReport | null {
  if (!isRecord(raw)) return null;
  const runId = readString(pickField(raw, "runId", "run_id"));
  const status = readString(pickField(raw, "status"));
  if (runId === null || status === null || !DREAM_STATUSES.has(status)) return null;
  const conflicts = pickField(raw, "conflicts");
  const watermarks = pickField(raw, "watermarks");
  return {
    runId,
    status: status as MemoryDreamReport["status"],
    startedAt: readString(pickField(raw, "startedAt", "started_at")) ?? "",
    finishedAt: readString(pickField(raw, "finishedAt", "finished_at")) ?? "",
    threadsScanned: readInt(raw, "threadsScanned", "threads_scanned"),
    turnsScanned: readInt(raw, "turnsScanned", "turns_scanned"),
    factsExtracted: readInt(raw, "factsExtracted", "facts_extracted"),
    factsVerified: readInt(raw, "factsVerified", "facts_verified"),
    factsRejectedUnverified: readInt(raw, "factsRejectedUnverified", "facts_rejected_unverified"),
    factsWritten: readInt(raw, "factsWritten", "facts_written"),
    duplicatesPruned: readInt(raw, "duplicatesPruned", "duplicates_pruned"),
    staleEntriesDecayed: readInt(raw, "staleEntriesDecayed", "stale_entries_decayed"),
    deferredContradictions: readInt(raw, "deferredContradictions", "deferred_contradictions"),
    conflicts: Array.isArray(conflicts) ? (conflicts as MemoryDreamReport["conflicts"]) : [],
    watermarks: Array.isArray(watermarks) ? (watermarks as MemoryDreamReport["watermarks"]) : [],
    bounded: readBool(pickField(raw, "bounded"), false),
    ...optionalField("executedTier", readNonEmptyString(pickField(raw, "executedTier", "executed_tier"))),
    ...optionalField("resolvedModel", readNonEmptyString(pickField(raw, "resolvedModel", "resolved_model"))),
    ...optionalField("fallbackReason", readNonEmptyString(pickField(raw, "fallbackReason", "fallback_reason"))),
    ...optionalField("agentTurns", readNonNegativeNumber(pickField(raw, "agentTurns", "agent_turns"))),
    ...optionalField("durationMs", readNonNegativeNumber(pickField(raw, "durationMs", "duration_ms"))),
    ...optionalField("usageSummary", readNonEmptyString(pickField(raw, "usageSummary", "usage_summary"))),
  };
}
