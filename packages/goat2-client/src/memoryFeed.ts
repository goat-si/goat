// Host wire protocol helpers and live status feed for Settings > Memory and Pen 2 sync.
// Uses the Rust-generated `@goat2/contracts-rs` wire types and limits directly (1:1 with MS-H).
//
// Platform-neutral core (Part 3 slice 5A): the platform passes a timer port and a structural transport (send, frames,
// connection state), so nothing here touches DOM, Node timer globals, React, Electron or React Native. The Web module
// apps/web/src/host/memory.ts re-exports this with the browser timers and its Transport.
import type {
  ClientFrame, HostFrame, MemoryDreamReport, MemoryEditResult, MemoryEffectivePromptPreview, MemoryEffectivePromptSlot,
  MemoryEpisodicRetention, MemoryCompactResult, MemoryExternalSourcesResult, MemoryFileDocument, MemoryFileEntry, MemoryForgetResult,
  MemoryHistoryRun, MemoryHistoryRunFileDiff, MemoryHistoryRunKind, MemoryRebuildIndexResult, MemoryRemoveResult,
  MemoryRevertResult, MemoryScope, MemorySearchResult, MemorySemanticState, MemorySemanticStatus,
  MemoryStatusSnapshot, ThreadId,
} from "@goat2/contracts-rs";
import type { TimerPort } from "./ports.ts";
import type { CommandResult } from "./wire.ts";

type WithoutIds<F> = F extends unknown ? Omit<F, "reqId" | "clientRequestId"> : never;
/** The commands Memory sends (memory_*, its settings and a bot's memory isolation), without the correlation ids the
 * platform's command API adds (reqId, clientRequestId). Kept to commands so any platform command API accepts it. */
export type MemoryCommandBody = WithoutIds<Extract<ClientFrame, { type: `memory_${string}` | "update_settings" | "update_bot" }>>;

/** Host frames a memory command watches for an unscoped refusal of its own frame type (Web: its Transport). */
export interface MemoryFrameSource {
  onFrame(cb: (frame: HostFrame) => void): () => void;
}

export type MemoryConnectionState = "connecting" | "open" | "closed";

/** The connection watchMemoryStatus subscribes through (Web: its Transport). */
export interface MemoryStatusTransport extends MemoryFrameSource {
  readonly state: MemoryConnectionState;
  send(frame: ClientFrame): void;
  onState(cb: (state: MemoryConnectionState) => void): () => void;
}

export const MEMORY_L1_FILES = ["USER.md", "MEMORY.md", "TAXONOMY.md"] as const;
export const MEMORY_FOLDERS = [
  "projects/", "machines/", "companies/", "concepts/", "agent/",
  "people/", "sites/", "bots/", "episodic/", "threads/", "conflicts/",
] as const;

export const MEMORY_DEFAULT_SEMANTIC_MODEL_ID = "hotchpotch/bekko-embedding-v1-a8m";

// Client-side command vocabularies (the wire carries these as strings).
export type MemorySemanticActionKind = "download" | "unload" | "prewarm" | "rebuild";
export type MemoryDreamStage = "collect" | "consolidate" | "gate" | "commit";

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
}

export const DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS = 4000;

export interface MemoryStatusFeed {
  readonly state: "loading" | "ready" | "unavailable" | "disconnected";
  readonly status: MemoryStatusSnapshot | null;
  readonly message: string | null;
}

export type MemoryWriteFileOutcome =
  | { readonly status: "ok"; readonly edit: MemoryEditResult }
  | { readonly status: "conflict"; readonly currentRevision: string; readonly currentContent: string }
  | {
      readonly status: "shrink_refused";
      readonly path: string;
      readonly oldBytes: number;
      readonly newBytes: number;
      readonly dropPercent: number;
    };

export type MemoryCommandErrorKind =
  | "unavailable" | "budget_full" | "too_large" | "secret_refused"
  | "forgotten" | "not_found" | "failed";

export type MemoryCommandOutcome<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly kind: MemoryCommandErrorKind; readonly message: string; readonly reason?: string };

/** Any command body a platform's command API takes (it carries at least its frame type). */
export interface MemoryBodyLike {
  readonly type: string;
}

/**
 * The platform's command API as Memory calls it. Body is the widest body the caller sends: the Memory commands by
 * default, or the platform's whole command union when it forwards other bodies through the same client (Web's remote
 * memory client does).
 */
export interface MemoryClientLike<Body extends MemoryBodyLike = MemoryCommandBody> {
  /** A function property (not a method) so the body type is checked contravariantly. */
  readonly command: (body: Body, clientRequestId?: string) => Promise<CommandResult>;
}

const DEFAULT_UNAVAILABLE_MESSAGE = "Memory is not available on this host yet.";
const DEFAULT_DISCONNECTED_MESSAGE = "Disconnected from host.";
const DEFAULT_FAILED_MESSAGE = "Memory request failed.";

const UNAVAILABLE_REASONS: ReadonlySet<string> = new Set([
  "not_available", "unavailable", "unknown_command", "fake_host_unsupported",
  "invalid_frame", "unknown_frame", "bad_frame",
]);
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

let memorySubSeq = 0;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function readString(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

export function readNonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

function readNonNegativeNumber(value: unknown): number | null {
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

function readInt(record: Record<string, unknown>, camel: string, snake?: string): number {
  return Math.round(readNonNegativeNumber(pickField(record, camel, snake)) ?? 0);
}

function unwrapPayload(
  value: unknown,
  keys: ReadonlyArray<readonly [string, string]>,
): Record<string, unknown> {
  const val = isRecord(value) ? value : {};
  for (const [camel, snake] of keys) {
    const found = pickField(val, camel, snake);
    if (isRecord(found)) return found;
  }
  return val;
}

export function buildMemoryCommandBody(type: string, fields?: Record<string, unknown>): MemoryCommandBody {
  const out: Record<string, unknown> = { type };
  if (fields) {
    for (const [key, value] of Object.entries(fields)) {
      if (value !== undefined) out[key] = value;
    }
  }
  return out as unknown as MemoryCommandBody;
}

function isUnscopedBadFrameFor(frame: HostFrame, frameType: string): boolean {
  if (frame.type !== "error" || frame.subId !== undefined || frame.reqId !== undefined) return false;
  if (frame.code !== "bad_frame" && frame.code !== "not_available") return false;
  const escaped = frameType.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?:^|[^a-z0-9_])${escaped}(?:$|[^a-z0-9_])`).test(frame.message);
}

/** Shared controller for the live `subscribe_memory` -> `memory_status` subscription. */
export class MemoryStatusFeedController<Handle = unknown> {
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: () => string;
  private readonly timeoutMs: number;
  private readonly watchers = new Set<(feed: MemoryStatusFeed) => void>();
  private connectionState: "connecting" | "open" | "closed" = "connecting";
  private subId: string | null = null;
  private lastStatus: MemoryStatusSnapshot | null = null;
  private feed: MemoryStatusFeed = { state: "loading", status: null, message: null };
  private readonly timers: TimerPort<Handle>;
  /** The armed reply deadline, boxed so any handle the timer port returns (including 0) counts as armed. */
  private replyTimer: { readonly handle: Handle } | null = null;

  constructor(
    send: (frame: ClientFrame) => void,
    nextSubId: () => string,
    timers: TimerPort<Handle>,
    timeoutMs: number = DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS,
  ) {
    this.send = send;
    this.nextSubId = nextSubId;
    this.timers = timers;
    this.timeoutMs = timeoutMs;
  }

  private clearReplyTimer(): void {
    if (this.replyTimer !== null) {
      this.timers.clearTimeout(this.replyTimer.handle);
      this.replyTimer = null;
    }
  }

  private publish(next: MemoryStatusFeed): void {
    this.feed = next;
    for (const cb of [...this.watchers]) cb(next);
  }

  private markUnavailable(message?: string | null): void {
    this.clearReplyTimer();
    this.subId = null;
    const trimmed = message?.trim();
    this.publish({
      state: "unavailable",
      status: null,
      message: trimmed && trimmed.length > 0 ? trimmed : DEFAULT_UNAVAILABLE_MESSAGE,
    });
  }

  private subscribe(): void {
    this.clearReplyTimer();
    const nextSubId = this.nextSubId();
    this.subId = nextSubId;
    if (this.timeoutMs > 0) {
      const handle = this.timers.setTimeout(() => {
        this.replyTimer = null;
        if (this.watchers.size === 0 || this.subId !== nextSubId) return;
        if (this.lastStatus === null) {
          this.publish({ state: "unavailable", status: null, message: DEFAULT_UNAVAILABLE_MESSAGE });
        }
      }, this.timeoutMs);
      this.replyTimer = { handle };
    }
    this.send({ type: "subscribe_memory", subId: nextSubId });
  }

  watch(cb: (feed: MemoryStatusFeed) => void): () => void {
    const firstWatcher = this.watchers.size === 0;
    this.watchers.add(cb);
    if (firstWatcher) {
      if (this.connectionState === "open") {
        if (this.lastStatus === null) this.feed = { state: "loading", status: null, message: null };
        cb(this.feed);
        this.subscribe();
      } else if (this.connectionState === "closed") {
        this.feed = {
          state: "disconnected",
          status: this.lastStatus,
          message: DEFAULT_DISCONNECTED_MESSAGE,
        };
        cb(this.feed);
      } else {
        cb(this.feed);
      }
    } else {
      cb(this.feed);
    }

    return () => {
      this.watchers.delete(cb);
      if (this.watchers.size > 0) return;
      this.clearReplyTimer();
      if (this.subId !== null && this.connectionState === "open") {
        this.send({ type: "unsubscribe", subId: this.subId });
      }
      this.subId = null;
    };
  }

  onOpen(): void {
    this.connectionState = "open";
    if (this.watchers.size === 0) return;
    if (this.lastStatus === null) this.publish({ state: "loading", status: null, message: null });
    this.subscribe();
  }

  onClosed(): void {
    this.connectionState = "closed";
    this.clearReplyTimer();
    this.subId = null;
    if (this.watchers.size === 0) return;
    this.publish({
      state: "disconnected",
      status: this.lastStatus,
      message: DEFAULT_DISCONNECTED_MESSAGE,
    });
  }

  onConnecting(): void {
    this.connectionState = "connecting";
    if (this.watchers.size === 0) return;
    if (this.lastStatus === null) this.publish({ state: "loading", status: null, message: null });
  }

  /** Returns true when `frame` belonged to this memory subscription. */
  onFrame(frame: HostFrame): boolean {
    if (this.subId !== null && isUnscopedBadFrameFor(frame, "subscribe_memory")) {
      this.markUnavailable(DEFAULT_UNAVAILABLE_MESSAGE);
      return true;
    }
    if (frame.type === "memory_status") {
      if (frame.subId !== this.subId) return true;
      this.clearReplyTimer();
      this.lastStatus = frame.status;
      this.publish({ state: "ready", status: frame.status, message: null });
      return true;
    }
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.subId) {
      this.markUnavailable(frame.message);
      return true;
    }
    return false;
  }
}

export function watchMemoryStatus<Handle>(
  transport: MemoryStatusTransport | undefined | null,
  cb: (feed: MemoryStatusFeed) => void,
  timers: TimerPort<Handle>,
  options?: { readonly timeoutMs?: number },
): () => void {
  if (!transport) {
    cb({ state: "unavailable", status: null, message: DEFAULT_UNAVAILABLE_MESSAGE });
    return () => {};
  }
  const controller = new MemoryStatusFeedController(
    (frame) => transport.send(frame),
    () => `memory-${++memorySubSeq}`,
    timers,
    options?.timeoutMs ?? DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS,
  );
  const offState = transport.onState((state) => {
    if (state === "open") controller.onOpen();
    else if (state === "closed") controller.onClosed();
    else controller.onConnecting();
  });
  const offFrame = transport.onFrame((frame) => {
    controller.onFrame(frame);
  });
  if (transport.state === "open") controller.onOpen();
  else if (transport.state === "closed") controller.onClosed();
  else controller.onConnecting();
  const offWatch = controller.watch(cb);
  return () => {
    offWatch();
    offState();
    offFrame();
  };
}

export function classifyMemoryCommandError(result: CommandResult): {
  readonly kind: MemoryCommandErrorKind;
  readonly message: string;
} {
  const err = result.error;
  const code = err?.code ?? "";
  const reason = err?.reason ?? "";
  const rawMessage = err?.message?.trim() ?? "";

  if (code === "unavailable" || UNAVAILABLE_REASONS.has(reason)) {
    return { kind: "unavailable", message: DEFAULT_UNAVAILABLE_MESSAGE };
  }
  if (reason === "memory_store_full") {
    return {
      kind: "budget_full",
      message: "Memory is full. Forget items or shorten pages to save more. Forgetting always works.",
    };
  }
  if (reason === "memory_cap_exceeded") {
    return { kind: "too_large", message: "This memory page exceeds the size limit." };
  }
  if (reason === "memory_secret_refused") {
    return {
      kind: "secret_refused",
      message: "Save blocked because this page appears to contain a secret or credential.",
    };
  }
  if (reason === "memory_forgotten") {
    return {
      kind: "forgotten",
      message: "This content was previously forgotten and cannot be saved again.",
    };
  }
  if (reason === "memory_path_invalid") {
    return { kind: "failed", message: "This memory page cannot be written to." };
  }
  if (code === "not_found" || reason === "memory_not_found") {
    return { kind: "not_found", message: "Memory file not found." };
  }
  return { kind: "failed", message: rawMessage || DEFAULT_FAILED_MESSAGE };
}

const V2_OPTIONAL_COMMANDS: ReadonlySet<string> = new Set([
  "memory_dream_now", "memory_cancel_dream", "memory_list_history_runs", "memory_revert_run",
  "memory_semantic_action", "memory_effective_prompt", "memory_remove_file",
]);

function classifyThrownCommandError(
  bodyType: string,
  error: unknown,
): { readonly ok: false; readonly kind: MemoryCommandErrorKind; readonly message: string } {
  const msg = error instanceof Error && error.message.trim() ? error.message.trim() : DEFAULT_FAILED_MESSAGE;
  if (V2_OPTIONAL_COMMANDS.has(bodyType) && error instanceof TypeError && /reading 'ok'|undefined/.test(msg)) {
    return { ok: false, kind: "unavailable", message: DEFAULT_UNAVAILABLE_MESSAGE };
  }
  return { ok: false, kind: "failed", message: msg };
}

export async function runMemoryCommand<Body extends MemoryBodyLike>(
  client: MemoryClientLike<Body>,
  body: Body,
  transport?: MemoryFrameSource | null,
): Promise<
  | { readonly ok: true; readonly result: CommandResult }
  | { readonly ok: false; readonly kind: MemoryCommandErrorKind; readonly message: string }
> {
  const normalize = (result: unknown) =>
    isRecord(result) && typeof result.ok === "boolean"
      ? ({ ok: true, result: result as unknown as CommandResult } as const)
      : ({ ok: false, kind: "unavailable", message: DEFAULT_UNAVAILABLE_MESSAGE } as const);
  if (!transport) {
    try { return normalize(await client.command(body)); } catch (error) { return classifyThrownCommandError(body.type, error); }
  }
  return new Promise((resolve) => {
    let settled = false;
    const finish = (
      outcome:
        | { readonly ok: true; readonly result: CommandResult }
        | { readonly ok: false; readonly kind: MemoryCommandErrorKind; readonly message: string },
    ) => { if (settled) return; settled = true; offFrame(); resolve(outcome); };
    const offFrame = transport.onFrame((frame) => {
      if (isUnscopedBadFrameFor(frame, body.type)) finish({ ok: false, kind: "unavailable", message: DEFAULT_UNAVAILABLE_MESSAGE });
    });
    client.command(body)
      .then((result) => finish(normalize(result)))
      .catch((error: unknown) => finish(classifyThrownCommandError(body.type, error)));
  });
}

export async function execMemoryCommand<T, Body extends MemoryBodyLike = MemoryCommandBody>(
  client: MemoryClientLike<Body>,
  body: Body,
  transport: MemoryFrameSource | null | undefined,
  invalidMessage: string,
  extract: (result: CommandResult) => T | null,
): Promise<MemoryCommandOutcome<T>> {
  const call = await runMemoryCommand(client, body, transport);
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyMemoryCommandError(call.result) };
  const parsed = extract(call.result);
  return parsed === null ? { ok: false, kind: "failed", message: invalidMessage } : { ok: true, value: parsed };
}

function parseSemanticStatus(raw: unknown): MemorySemanticStatus {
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
      ? { vectorBuild: { reason, provider, outcome, items, chunks, ...(duration === null ? {} : { durationMs: duration }), ...optionalField("error", readNonEmptyString(pickField(build, "error"))) } }
      : {}),
    ramBytes: readInt(rec, "ramBytes", "ram_bytes"),
    ...optionalField("error", readNonEmptyString(pickField(rec, "error"))),
  };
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
    pickField(rec, "hasGitDir", "has_git_dir") !== undefined;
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
  };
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

function parseHistoryRun(raw: unknown): MemoryHistoryRun | null {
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

function parseDreamReport(raw: unknown): MemoryDreamReport | null {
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
  };
}

function parseConflictDetails(
  details: unknown,
): { readonly status: "conflict"; readonly currentRevision: string; readonly currentContent: string } | null {
  if (!isRecord(details)) return null;
  const currentRevision = readString(details.currentRevision);
  const currentContent = readString(details.currentContent);
  return currentRevision !== null && currentContent !== null
    ? { status: "conflict", currentRevision, currentContent }
    : null;
}

function parseShrinkRefusedDetails(
  details: unknown,
  fallbackPath: string,
): {
  readonly status: "shrink_refused";
  readonly path: string;
  readonly oldBytes: number;
  readonly newBytes: number;
  readonly dropPercent: number;
} | null {
  if (!isRecord(details)) return null;
  const oldBytes = readNonNegativeNumber(details.oldBytes);
  const newBytes = readNonNegativeNumber(details.newBytes);
  const dropPercent = readNonNegativeNumber(details.dropPercent);
  if (oldBytes === null || newBytes === null || dropPercent === null) return null;
  return { status: "shrink_refused", path: readString(details.path) ?? fallbackPath, oldBytes, newBytes, dropPercent };
}

export async function memoryListFiles(
  client: MemoryClientLike,
  input?: { readonly prefix?: string; readonly includeConflicts?: boolean },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<readonly MemoryFileEntry[]>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_list_files", { prefix: input?.prefix, includeConflicts: input?.includeConflicts }),
    transport,
    "Invalid memory file list response.",
    (r) => (Array.isArray(r.value?.memoryFiles) ? r.value.memoryFiles : null),
  );
}

export async function memoryReadFile(
  client: MemoryClientLike,
  input: { readonly path: string; readonly includeHistory?: boolean },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryFileDocument>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_read_file", { path: input.path, includeHistory: input.includeHistory }),
    transport,
    "Invalid memory file response.",
    (r) => r.value?.memoryFile ?? null,
  );
}

export async function memoryWriteFile(
  client: MemoryClientLike,
  input: { readonly path: string; readonly content: string; readonly baseRevision?: string; readonly allowShrink?: boolean },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryWriteFileOutcome>> {
  const call = await runMemoryCommand(
    client,
    buildMemoryCommandBody("memory_write_file", {
      path: input.path,
      content: input.content,
      baseRevision: input.baseRevision,
      allowShrink: input.allowShrink,
    }),
    transport,
  );
  if (!call.ok) return call;
  if (!call.result.ok) {
    const err = call.result.error;
    if (err?.code === "conflict" || err?.reason === "memory_conflict") {
      const conflict = parseConflictDetails(err.details);
      if (conflict) return { ok: true, value: conflict };
    }
    if (err?.reason === "memory_shrink_refused") {
      const shrink = parseShrinkRefusedDetails(err.details, input.path);
      if (shrink) return { ok: true, value: shrink };
    }
    return { ok: false, ...classifyMemoryCommandError(call.result) };
  }
  const edit = call.result.value?.memoryEdit;
  if (!edit) return { ok: false, kind: "failed", message: "Invalid memory write response." };
  return { ok: true, value: { status: "ok", edit } };
}

export async function memorySearch(
  client: MemoryClientLike,
  input: { readonly query: string; readonly scope?: MemoryScope; readonly projectKey?: string; readonly threadId?: ThreadId; readonly limit?: number },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemorySearchResult>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_search", {
      query: input.query,
      scope: input.scope,
      projectKey: input.projectKey,
      threadId: input.threadId,
      limit: input.limit,
    }),
    transport,
    "Invalid memory search response.",
    (r) => r.value?.memorySearch ?? null,
  );
}

export async function memoryForget(
  client: MemoryClientLike,
  input: { readonly memoryId?: string; readonly sentence?: string; readonly sourceId?: string; readonly path?: string },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryForgetResult>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_forget", {
      memoryId: input.memoryId,
      sentence: input.sentence,
      sourceId: input.sourceId,
      path: input.path,
    }),
    transport,
    "Invalid memory forget response.",
    (r) => r.value?.memoryForget ?? null,
  );
}

export async function memorySyncNow(
  client: MemoryClientLike,
  input?: { readonly deviceId?: string },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryStatusSnapshot>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_sync_now", { deviceId: input?.deviceId }),
    transport,
    "Invalid memory sync response.",
    (r) => r.value?.memoryStatus ?? null,
  );
}

export async function memoryCompact(
  client: MemoryClientLike,
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryCompactResult>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_compact"),
    transport,
    "Invalid memory compact response.",
    (r) => r.value?.memoryCompact ?? null,
  );
}

export async function memoryRebuildIndex(
  client: MemoryClientLike,
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryRebuildIndexResult>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_rebuild_index"),
    transport,
    "Invalid memory index rebuild response.",
    (r) => r.value?.memoryRebuildIndex ?? null,
  );
}

async function externalSourcesCommand(
  client: MemoryClientLike,
  body: MemoryCommandBody,
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryExternalSourcesResult>> {
  const call = await runMemoryCommand(client, body, transport);
  if (!call.ok) return call;
  if (!call.result.ok) {
    const reason = call.result.error?.reason;
    return { ok: false, ...classifyMemoryCommandError(call.result), ...(reason ? { reason } : {}) };
  }
  const value = call.result.value?.memoryExternalSources;
  return value ? { ok: true, value } : { ok: false, kind: "failed", message: "Invalid external sources response." };
}

export function memoryExternalSources(client: MemoryClientLike, transport?: MemoryFrameSource | null) {
  return externalSourcesCommand(client, buildMemoryCommandBody("memory_external_sources"), transport);
}

export function memoryExternalSourceAdd(
  client: MemoryClientLike, input: { readonly path: string; readonly label?: string }, transport?: MemoryFrameSource | null,
) {
  return externalSourcesCommand(client, buildMemoryCommandBody("memory_external_source_add", { path: input.path, label: input.label }), transport);
}

export function memoryExternalSourceRefresh(
  client: MemoryClientLike, input: { readonly sourceId: string }, transport?: MemoryFrameSource | null,
) {
  return externalSourcesCommand(client, buildMemoryCommandBody("memory_external_source_refresh", { sourceId: input.sourceId }), transport);
}

export function memoryExternalSourceRemove(
  client: MemoryClientLike, input: { readonly sourceId: string }, transport?: MemoryFrameSource | null,
) {
  return externalSourcesCommand(client, buildMemoryCommandBody("memory_external_source_remove", { sourceId: input.sourceId }), transport);
}

export async function updateMemorySettings(
  client: MemoryClientLike,
  patch: {
    readonly memoryEnabled?: boolean;
    readonly memorySyncEnabled?: boolean;
    readonly memoryEpisodicRetention?: MemoryEpisodicRetention;
    readonly memoryDreamEnabled?: boolean;
    readonly memoryDreamRequireL1Approval?: boolean;
    readonly memorySemanticEnabled?: boolean;
  },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<void>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("update_settings", patch),
    transport,
    DEFAULT_FAILED_MESSAGE,
    () => undefined,
  );
}

export async function memoryDreamNow(
  client: MemoryClientLike,
  input?: { readonly dryRun?: boolean },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryDreamReport>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_dream_now", { dryRun: input?.dryRun }),
    transport,
    "Invalid memory dream response.",
    (r) => {
      const val = isRecord(r.value) ? r.value : {};
      return parseDreamReport(pickField(val, "memoryDream", "memory_dream"));
    },
  );
}

export async function memoryCancelDream(
  client: MemoryClientLike,
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<void>> {
  return execMemoryCommand(client, buildMemoryCommandBody("memory_cancel_dream"), transport, DEFAULT_FAILED_MESSAGE, () => undefined);
}


export async function memoryListHistoryRuns(
  client: MemoryClientLike,
  input?: { readonly limit?: number; readonly kind?: MemoryHistoryRunKind },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<readonly MemoryHistoryRun[]>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_list_history_runs", { limit: input?.limit, kind: input?.kind }),
    transport,
    "Invalid memory history runs response.",
    (r) => {
      const val = isRecord(r.value) ? r.value : {};
      const rawList = pickField(val, "memoryHistoryRuns", "memory_history_runs") ?? pickField(val, "runs");
      return Array.isArray(rawList)
        ? rawList.map(parseHistoryRun).filter((run): run is MemoryHistoryRun => run !== null)
        : null;
    },
  );
}

export async function memoryRevertRun(
  client: MemoryClientLike,
  input: { readonly runId: string; readonly path?: string },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryRevertResult>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_revert_run", { runId: input.runId, path: input.path }),
    transport,
    "Invalid memory revert response.",
    (r) => {
      const payload = unwrapPayload(r.value, [["memoryRevert", "memory_revert"], ["memoryRevertRun", "memory_revert_run"]]);
      const revertRunId = readString(pickField(payload, "revertRunId", "revert_run_id"));
      if (revertRunId === null) return null;
      return {
        revertRunId,
        targetRunId: readString(pickField(payload, "targetRunId", "target_run_id")) ?? input.runId,
        restoredFiles: readStringArray(pickField(payload, "restoredFiles", "restored_files")),
        skippedTombstoned: readInt(payload, "skippedTombstoned", "skipped_tombstoned"),
        mergedWithLaterEdits: readStringArray(pickField(payload, "mergedWithLaterEdits", "merged_with_later_edits")),
      };
    },
  );
}

export async function memorySemanticAction(
  client: MemoryClientLike,
  input: { readonly action: MemorySemanticActionKind },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemorySemanticStatus>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_semantic_action", { action: input.action }),
    transport,
    "Invalid semantic search status response.",
    (r) => {
      const val = isRecord(r.value) ? r.value : {};
      const statusRec = pickField(val, "memoryStatus", "memory_status");
      const rawSemantic =
        pickField(val, "memorySemantic", "memory_semantic") ??
        pickField(val, "memorySemanticStatus", "memory_semantic_status") ??
        pickField(val, "semantic") ??
        (isRecord(statusRec) ? pickField(statusRec, "semantic") : undefined);
      return isRecord(rawSemantic) ? parseSemanticStatus(rawSemantic) : null;
    },
  );
}

export async function memoryEffectivePrompt(
  client: MemoryClientLike,
  input?: { readonly botId?: string | null },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryEffectivePromptPreview>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_effective_prompt", { botId: input?.botId ?? undefined }),
    transport,
    "Invalid effective prompt response.",
    (r) => {
      const payload = unwrapPayload(r.value, [
        ["memoryEffectivePrompt", "memory_effective_prompt"],
        ["effectivePrompt", "effective_prompt"],
      ]);
      const rendered = readString(pickField(payload, "rendered"));
      const rawSlots = pickField(payload, "slots");
      if (rendered === null || !Array.isArray(rawSlots)) return null;
      const slots: MemoryEffectivePromptSlot[] = [];
      for (const item of rawSlots) {
        if (!isRecord(item)) continue;
        const slot = readString(pickField(item, "slot"));
        if (slot === null) continue;
        slots.push({
          slot,
          ...optionalField("path", readString(pickField(item, "path"))),
          charsUsed: readInt(item, "charsUsed", "chars_used"),
          charsBudget: readInt(item, "charsBudget", "chars_budget"),
          truncatedChars: readInt(item, "truncatedChars", "truncated_chars"),
          included: readBool(pickField(item, "included"), false),
          ...optionalField("reason", readString(pickField(item, "reason"))),
        });
      }
      return {
        ...optionalField("botId", readString(pickField(payload, "botId", "bot_id"))),
        excludeSharedMemory: readBool(pickField(payload, "excludeSharedMemory", "exclude_shared_memory"), false),
        l1Hash: readString(pickField(payload, "l1Hash", "l1_hash")) ?? "",
        slots,
        rendered,
      };
    },
  );
}

export async function memoryRemoveFile(
  client: MemoryClientLike,
  input: { readonly path: string; readonly baseRevision?: string },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<MemoryRemoveResult>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("memory_remove_file", { path: input.path, baseRevision: input.baseRevision }),
    transport,
    "Invalid memory remove response.",
    (r) => {
      const payload = unwrapPayload(r.value, [["memoryRemove", "memory_remove"], ["memoryRemoveFile", "memory_remove_file"]]);
      const removedRaw = pickField(payload, "removed");
      const runId = readString(pickField(payload, "runId", "run_id"));
      if (typeof removedRaw !== "boolean" || runId === null) return null;
      return {
        path: readString(pickField(payload, "path")) ?? input.path,
        runId,
        removed: removedRaw,
      };
    },
  );
}

export async function updateBotMemoryIsolation(
  client: MemoryClientLike,
  input: { readonly botId: string; readonly excludeSharedMemory: boolean },
  transport?: MemoryFrameSource | null,
): Promise<MemoryCommandOutcome<void>> {
  return execMemoryCommand(
    client,
    buildMemoryCommandBody("update_bot", { botId: input.botId, excludeSharedMemory: input.excludeSharedMemory }),
    transport,
    DEFAULT_FAILED_MESSAGE,
    () => undefined,
  );
}
