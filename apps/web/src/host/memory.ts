// Host wire protocol helpers and live status feed for Settings > Memory and Pen 2 sync.
// Handles both current hosts (where memory frames may be absent/refused with `not_available`)
// and forward-compatible flat or wrapped `@goat2/contracts-rs` command payloads.
import type { ClientFrame, CommandBody, CommandResult, HostFrame } from "./wire.ts";
import type { Transport } from "./transport.ts";

export const MEMORY_L1_FILES = ["USER.md", "MEMORY.md", "TAXONOMY.md"] as const;
export const MEMORY_FOLDERS = [
  "projects/",
  "concepts/",
  "agent/",
  "people/",
  "sites/",
  "episodic/",
  "threads/",
  "conflicts/",
] as const;

export const MEMORY_L1_CAP_BYTES = 8 * 1024;
export const MEMORY_PAGE_CAP_BYTES = 64 * 1024;
export const MEMORY_FILES_TARGET_BYTES = 32 * 1024 * 1024;
export const MEMORY_FILES_BUDGET_BYTES = 64 * 1024 * 1024;
export const MEMORY_SYNC_QUEUE_CAP_BYTES = 32 * 1024 * 1024;

export type MemoryIndexState = "ready" | "building" | "missing";
export type MemoryPeerState = "in_sync" | "catching_up" | "offline" | "needs_snapshot" | "refused" | "departed";

export interface MemoryPeerStatus {
  readonly nodeId: string;
  readonly deviceId: string;
  readonly name: string;
  readonly state: MemoryPeerState;
  readonly lastSyncAt?: string | null;
  readonly behindOps: number;
  readonly aheadOps: number;
  readonly lastError?: string | null;
}

export interface MemoryStatus {
  readonly enabled: boolean;
  readonly syncEnabled: boolean;
  readonly deviceId: string;
  readonly files: {
    readonly count: number;
    readonly bytes: number;
    readonly targetBytes: number;
    readonly budgetBytes: number;
  };
  readonly history: { readonly bytes: number; readonly capBytes: number };
  readonly index: {
    readonly state: MemoryIndexState;
    readonly bytes: number;
    readonly rows: number;
    readonly progress?: { readonly done: number; readonly total: number } | null;
  };
  readonly journal: {
    readonly bytes: number;
    readonly targetBytes: number;
    readonly capBytes: number;
    readonly pendingOps: number;
    readonly oldestUnackedAt?: string | null;
    readonly snapshotNeeded: boolean;
    readonly inboxOps: number;
    readonly inboxBytes: number;
  };
  readonly peers: readonly MemoryPeerStatus[];
  readonly conflicts: number;
  readonly lastGcAt?: string | null;
  readonly lastIndexBuildAt?: string | null;
}

export interface MemoryFileEntry {
  readonly path: string;
  readonly bytes: number;
  readonly revision: string;
  readonly updatedAt: string;
  readonly updatedBy: string;
}

export interface MemoryListFilesResult {
  readonly files: readonly MemoryFileEntry[];
  readonly truncated: boolean;
}

export interface MemoryHistoryEntry {
  readonly id: string;
  readonly revision: string;
  readonly updatedAt: string;
  readonly updatedBy: string;
  readonly summary: string;
  readonly lineText?: string;
}

export interface MemoryReadFileResult {
  readonly path: string;
  readonly content: string;
  readonly revision: string;
  readonly updatedAt: string;
  readonly updatedBy: string;
  readonly history?: readonly MemoryHistoryEntry[];
  readonly truncated: boolean;
}

export interface MemoryWriteFileInput {
  readonly path: string;
  readonly baseRevision: string;
  readonly content: string;
  readonly allowShrink?: boolean;
}

export type MemoryWriteFileResult =
  | { readonly status: "ok"; readonly revision: string }
  | {
      readonly status: "conflict";
      readonly currentRevision: string;
      readonly currentContent: string;
      readonly currentUpdatedBy?: string | null;
      readonly currentUpdatedAt?: string | null;
    }
  | {
      readonly status: "shrink_confirmation_required";
      readonly previousBytes: number;
      readonly nextBytes: number;
    };

export interface MemorySearchHit {
  readonly path: string;
  readonly snippet: string;
  readonly heading?: string | null;
  readonly line?: number | null;
  readonly updatedAt?: string | null;
  readonly score?: number | null;
}

export interface MemoryRelatedThread {
  readonly threadId: string;
  readonly title: string;
  readonly updatedAt?: string | null;
  readonly snippet?: string | null;
}

export interface MemorySearchResult {
  readonly hits: readonly MemorySearchHit[];
  readonly incomplete: boolean;
  readonly incompleteReasons: readonly string[];
  readonly nextCursor?: string | null;
  readonly relatedThreads: readonly MemoryRelatedThread[];
}

export type MemoryForgetSelector =
  | { readonly kind: "file"; readonly path: string }
  | { readonly kind: "history_line"; readonly path: string; readonly lineText: string; readonly entryId?: string }
  | { readonly kind: "query"; readonly query: string };

export interface MemoryForgetResult { readonly forgottenId: string; readonly removed: number; }
export interface MemorySyncNowResult { readonly started: boolean; }
export interface MemoryCompactResult { readonly freedBytes: number; }
export interface MemoryRebuildIndexResult { readonly started: boolean; }

export interface MemoryStatusFeed {
  readonly state: "loading" | "ready" | "unavailable" | "disconnected";
  readonly status: MemoryStatus | null;
  readonly message: string | null;
}

export type MemoryCommandErrorKind = "unavailable" | "budget_full" | "too_large" | "not_found" | "failed";
export type MemoryCommandOutcome<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly kind: MemoryCommandErrorKind; readonly message: string };

export interface MemoryClientLike {
  command(body: CommandBody, clientRequestId?: string): Promise<CommandResult>;
}

const DEFAULT_UNAVAILABLE_MESSAGE = "Memory is not available on this host yet.";
const DEFAULT_DISCONNECTED_MESSAGE = "Disconnected from host.";
const DEFAULT_FAILED_MESSAGE = "Memory request failed.";

const VALID_INDEX_STATES: ReadonlySet<string> = new Set<MemoryIndexState>(["ready", "building", "missing"]);
const VALID_PEER_STATES: ReadonlySet<string> = new Set<MemoryPeerState>([
  "in_sync",
  "catching_up",
  "offline",
  "needs_snapshot",
  "refused",
  "departed",
]);
const UNAVAILABLE_REASONS: ReadonlySet<string> = new Set([
  "not_available",
  "unavailable",
  "unknown_command",
  "fake_host_unsupported",
  "invalid_frame",
  "unknown_frame",
  "bad_frame",
]);
const BUDGET_FULL_REASONS: ReadonlySet<string> = new Set(["budget_full", "memory_full"]);
const TOO_LARGE_REASONS: ReadonlySet<string> = new Set(["too_large", "file_too_large", "payload_too_large"]);

let memorySubSeq = 0;

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function readString(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function readNullableString(value: unknown): string | null | undefined {
  if (value === undefined) return undefined;
  if (value === null) return null;
  return typeof value === "string" ? value : undefined;
}

function isValidOptionalNullableString(value: unknown): boolean {
  return value === undefined || value === null || typeof value === "string";
}

function readNonNegativeNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;
}

function readOptionalNonNegativeNumber(value: unknown, fallback: number): number | null {
  return value === undefined ? fallback : readNonNegativeNumber(value);
}

function parsePeerStatus(raw: unknown): MemoryPeerStatus | null {
  if (!isRecord(raw)) return null;
  const nodeId = readString(raw.nodeId);
  const deviceId = readString(raw.deviceId);
  const name = readString(raw.name);
  const state = typeof raw.state === "string" && VALID_PEER_STATES.has(raw.state) ? (raw.state as MemoryPeerState) : null;
  const behindOps = readOptionalNonNegativeNumber(raw.behindOps, 0);
  const aheadOps = readOptionalNonNegativeNumber(raw.aheadOps, 0);
  if (
    nodeId === null ||
    deviceId === null ||
    name === null ||
    state === null ||
    behindOps === null ||
    aheadOps === null ||
    !isValidOptionalNullableString(raw.lastSyncAt) ||
    !isValidOptionalNullableString(raw.lastError)
  ) {
    return null;
  }
  const lastSyncAt = readNullableString(raw.lastSyncAt);
  const lastError = readNullableString(raw.lastError);
  return {
    nodeId,
    deviceId,
    name,
    state,
    behindOps,
    aheadOps,
    ...(lastSyncAt !== undefined ? { lastSyncAt } : {}),
    ...(lastError !== undefined ? { lastError } : {}),
  };
}

export function parseMemoryStatus(raw: unknown): MemoryStatus | null {
  if (!isRecord(raw)) return null;
  if (typeof raw.enabled !== "boolean" || typeof raw.syncEnabled !== "boolean") return null;
  const deviceId = readString(raw.deviceId);
  if (deviceId === null) return null;
  if (!isRecord(raw.files) || !isRecord(raw.history) || !isRecord(raw.index) || !isRecord(raw.journal)) return null;

  const filesCount = readNonNegativeNumber(raw.files.count);
  const filesBytes = readNonNegativeNumber(raw.files.bytes);
  const filesTargetBytes = readOptionalNonNegativeNumber(raw.files.targetBytes, MEMORY_FILES_TARGET_BYTES);
  const filesBudgetBytes = readOptionalNonNegativeNumber(raw.files.budgetBytes, MEMORY_FILES_BUDGET_BYTES);
  const historyBytes = readNonNegativeNumber(raw.history.bytes);
  const historyCapBytes = readNonNegativeNumber(raw.history.capBytes);
  const indexState =
    typeof raw.index.state === "string" && VALID_INDEX_STATES.has(raw.index.state)
      ? (raw.index.state as MemoryIndexState)
      : null;
  const indexBytes = readNonNegativeNumber(raw.index.bytes);
  const indexRows = readNonNegativeNumber(raw.index.rows);

  if (
    filesCount === null || filesBytes === null || filesTargetBytes === null || filesBudgetBytes === null ||
    historyBytes === null || historyCapBytes === null ||
    indexState === null || indexBytes === null || indexRows === null
  ) {
    return null;
  }

  let indexProgress: { readonly done: number; readonly total: number } | null | undefined;
  if (raw.index.progress === null) {
    indexProgress = null;
  } else if (raw.index.progress !== undefined) {
    if (!isRecord(raw.index.progress)) return null;
    const done = readNonNegativeNumber(raw.index.progress.done);
    const total = readNonNegativeNumber(raw.index.progress.total);
    if (done === null || total === null) return null;
    indexProgress = { done, total };
  }

  const journalBytes = readNonNegativeNumber(raw.journal.bytes);
  const journalCapBytes = readOptionalNonNegativeNumber(raw.journal.capBytes, MEMORY_SYNC_QUEUE_CAP_BYTES);
  const journalTargetBytes = readOptionalNonNegativeNumber(
    raw.journal.targetBytes,
    Math.floor((journalCapBytes ?? MEMORY_SYNC_QUEUE_CAP_BYTES) / 2),
  );
  const pendingOps = readOptionalNonNegativeNumber(raw.journal.pendingOps, 0);
  const inboxOps = readOptionalNonNegativeNumber(raw.journal.inboxOps, 0);
  const inboxBytes = readOptionalNonNegativeNumber(raw.journal.inboxBytes, 0);
  if (
    journalBytes === null || journalTargetBytes === null || journalCapBytes === null ||
    pendingOps === null || inboxOps === null || inboxBytes === null ||
    typeof raw.journal.snapshotNeeded !== "boolean" ||
    !isValidOptionalNullableString(raw.journal.oldestUnackedAt)
  ) {
    return null;
  }

  const peers: MemoryPeerStatus[] = [];
  if (raw.peers !== undefined) {
    if (!Array.isArray(raw.peers)) return null;
    for (const item of raw.peers) {
      const parsedPeer = parsePeerStatus(item);
      if (!parsedPeer) return null;
      peers.push(parsedPeer);
    }
  }

  const conflicts = readOptionalNonNegativeNumber(raw.conflicts, 0);
  if (conflicts === null || !isValidOptionalNullableString(raw.lastGcAt) || !isValidOptionalNullableString(raw.lastIndexBuildAt)) {
    return null;
  }

  const oldestUnackedAt = readNullableString(raw.journal.oldestUnackedAt);
  const lastGcAt = readNullableString(raw.lastGcAt);
  const lastIndexBuildAt = readNullableString(raw.lastIndexBuildAt);

  return {
    enabled: raw.enabled,
    syncEnabled: raw.syncEnabled,
    deviceId,
    files: { count: filesCount, bytes: filesBytes, targetBytes: filesTargetBytes, budgetBytes: filesBudgetBytes },
    history: { bytes: historyBytes, capBytes: historyCapBytes },
    index: {
      state: indexState,
      bytes: indexBytes,
      rows: indexRows,
      ...(indexProgress !== undefined ? { progress: indexProgress } : {}),
    },
    journal: {
      bytes: journalBytes,
      targetBytes: journalTargetBytes,
      capBytes: journalCapBytes,
      pendingOps,
      snapshotNeeded: raw.journal.snapshotNeeded,
      inboxOps,
      inboxBytes,
      ...(oldestUnackedAt !== undefined ? { oldestUnackedAt } : {}),
    },
    peers,
    conflicts,
    ...(lastGcAt !== undefined ? { lastGcAt } : {}),
    ...(lastIndexBuildAt !== undefined ? { lastIndexBuildAt } : {}),
  };
}

export const DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS = 4000;

export const MEMORY_COMMAND_TYPES = new Set<string>([
  "memory_list_files",
  "memory_read_file",
  "memory_write_file",
  "memory_search",
  "memory_forget",
  "memory_sync_now",
  "memory_compact",
  "memory_rebuild_index",
]);

export function isMemoryCommandType(type: string): boolean {
  return MEMORY_COMMAND_TYPES.has(type);
}

function isUnscopedBadFrameFor(raw: Record<string, unknown>, frameType: string): boolean {
  if (raw.type !== "error" || raw.subId !== undefined || raw.reqId !== undefined) return false;
  if (raw.code !== "bad_frame" && raw.code !== "not_available") return false;
  return typeof raw.message === "string" && raw.message.includes(frameType);
}

export function watchMemoryStatus(
  transport: Transport | undefined | null,
  cb: (feed: MemoryStatusFeed) => void,
  options?: { readonly timeoutMs?: number },
): () => void {
  if (!transport) {
    cb({ state: "unavailable", status: null, message: DEFAULT_UNAVAILABLE_MESSAGE });
    return () => {};
  }

  const timeoutMs = options?.timeoutMs ?? DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS;
  let active = true;
  let subId: string | null = null;
  let lastStatus: MemoryStatus | null = null;
  let replyTimer: ReturnType<typeof setTimeout> | null = null;

  const clearReplyTimer = (): void => {
    if (replyTimer !== null) {
      clearTimeout(replyTimer);
      replyTimer = null;
    }
  };

  const publish = (feed: MemoryStatusFeed): void => {
    if (active) cb(feed);
  };

  const markUnavailable = (message?: string | null): void => {
    clearReplyTimer();
    subId = null;
    const trimmed = message?.trim();
    publish({
      state: "unavailable",
      status: null,
      message: trimmed && trimmed.length > 0 ? trimmed : DEFAULT_UNAVAILABLE_MESSAGE,
    });
  };

  const subscribe = (): void => {
    clearReplyTimer();
    const nextSubId = `memory-${++memorySubSeq}`;
    subId = nextSubId;
    if (timeoutMs > 0) {
      replyTimer = setTimeout(() => {
        replyTimer = null;
        if (!active || subId !== nextSubId) return;
        if (lastStatus === null) {
          publish({ state: "unavailable", status: null, message: DEFAULT_UNAVAILABLE_MESSAGE });
        }
      }, timeoutMs);
    }
    transport.send({ type: "subscribe_memory", subId: nextSubId } as unknown as ClientFrame);
  };

  const offState = transport.onState((state) => {
    if (!active) return;
    if (state === "open") {
      if (lastStatus === null) publish({ state: "loading", status: null, message: null });
      subscribe();
      return;
    }
    if (state === "closed") {
      clearReplyTimer();
      subId = null;
      publish({ state: "disconnected", status: lastStatus, message: DEFAULT_DISCONNECTED_MESSAGE });
      return;
    }
    if (lastStatus === null) publish({ state: "loading", status: null, message: null });
  });

  const offFrame = transport.onFrame((frame: HostFrame) => {
    if (!active) return;
    const raw = frame as unknown;
    if (!isRecord(raw)) return;

    // Older hosts without subscribe_memory answer with an unscoped bad_frame error
    // naming the unknown frame type (crates/goat2-host/src/ws/mod.rs:721).
    if (subId && isUnscopedBadFrameFor(raw, "subscribe_memory")) {
      markUnavailable(DEFAULT_UNAVAILABLE_MESSAGE);
      return;
    }

    // Explicit host capability switch off.
    if (raw.type === "host_status" && raw.memory === false && lastStatus === null) {
      markUnavailable(DEFAULT_UNAVAILABLE_MESSAGE);
      return;
    }

    if (!subId || raw.subId !== subId) return;

    if (raw.type === "memory_status") {
      const parsed = parseMemoryStatus(raw.status);
      if (parsed) {
        clearReplyTimer();
        lastStatus = parsed;
        publish({ state: "ready", status: parsed, message: null });
      }
      return;
    }

    if (raw.type === "error") {
      markUnavailable(readString(raw.message));
    }
  });

  if (transport.state === "open") {
    publish({ state: "loading", status: null, message: null });
    subscribe();
  } else if (transport.state === "closed") {
    publish({ state: "disconnected", status: null, message: DEFAULT_DISCONNECTED_MESSAGE });
  } else {
    publish({ state: "loading", status: null, message: null });
  }

  return () => {
    if (!active) return;
    active = false;
    clearReplyTimer();
    offState();
    offFrame();
    if (subId && transport.state === "open") {
      transport.send({ type: "unsubscribe", subId } as unknown as ClientFrame);
    }
    subId = null;
  };
}

function unwrapPayload(value: unknown, wrapperKey: string): Record<string, unknown> | null {
  if (!isRecord(value)) return null;
  const wrapped = value[wrapperKey];
  return isRecord(wrapped) ? wrapped : value;
}

function classifyError(result: CommandResult): { readonly kind: MemoryCommandErrorKind; readonly message: string } {
  const err = result.error;
  const code = err?.code ?? "";
  const reason = err?.reason ?? "";
  const rawMessage = err?.message?.trim() ?? "";

  if (code === "unavailable" || UNAVAILABLE_REASONS.has(reason)) {
    return { kind: "unavailable", message: rawMessage || DEFAULT_UNAVAILABLE_MESSAGE };
  }
  if (BUDGET_FULL_REASONS.has(reason)) {
    return {
      kind: "budget_full",
      message: rawMessage || "Memory is full. Forget items or shorten pages to save more. Forgetting always works.",
    };
  }
  if (TOO_LARGE_REASONS.has(reason)) {
    return { kind: "too_large", message: rawMessage || "This memory page exceeds the size limit." };
  }
  if (code === "not_found" || reason === "not_found" || reason === "file_not_found") {
    return { kind: "not_found", message: rawMessage || "Memory item not found." };
  }
  return { kind: "failed", message: rawMessage || DEFAULT_FAILED_MESSAGE };
}

async function runCommand(
  client: MemoryClientLike,
  body: Record<string, unknown>,
  transport?: Transport | null,
): Promise<
  | { readonly ok: true; readonly result: CommandResult }
  | { readonly ok: false; readonly kind: MemoryCommandErrorKind; readonly message: string }
> {
  const frameType = typeof body.type === "string" ? body.type : "";
  if (!transport || frameType.length === 0) {
    try {
      return { ok: true, result: await client.command(body as unknown as CommandBody) };
    } catch (error) {
      const message =
        error instanceof Error && error.message.trim().length > 0
          ? error.message.trim()
          : DEFAULT_FAILED_MESSAGE;
      return { ok: false, kind: "failed", message };
    }
  }

  return new Promise((resolve) => {
    let settled = false;
    const finish = (
      outcome:
        | { readonly ok: true; readonly result: CommandResult }
        | { readonly ok: false; readonly kind: MemoryCommandErrorKind; readonly message: string },
    ) => {
      if (settled) return;
      settled = true;
      offFrame();
      resolve(outcome);
    };

    const offFrame = transport.onFrame((frame: HostFrame) => {
      const raw = frame as unknown;
      if (isRecord(raw) && isUnscopedBadFrameFor(raw, frameType)) {
        finish({ ok: false, kind: "unavailable", message: DEFAULT_UNAVAILABLE_MESSAGE });
      }
    });

    client
      .command(body as unknown as CommandBody)
      .then((result) => finish({ ok: true, result }))
      .catch((error: unknown) => {
        const message =
          error instanceof Error && error.message.trim().length > 0
            ? error.message.trim()
            : DEFAULT_FAILED_MESSAGE;
        finish({ ok: false, kind: "failed", message });
      });
  });
}

function parseFileEntry(raw: unknown): MemoryFileEntry | null {
  if (!isRecord(raw)) return null;
  const path = readString(raw.path);
  const bytes = readNonNegativeNumber(raw.bytes);
  const revision = readString(raw.revision);
  const updatedAt = readString(raw.updatedAt);
  const updatedBy = readString(raw.updatedBy);
  if (path === null || bytes === null || revision === null || updatedAt === null || updatedBy === null) return null;
  return { path, bytes, revision, updatedAt, updatedBy };
}

function parseHistoryEntry(raw: unknown): MemoryHistoryEntry | null {
  if (!isRecord(raw)) return null;
  const id = readString(raw.id);
  const revision = readString(raw.revision);
  const updatedAt = readString(raw.updatedAt);
  const updatedBy = readString(raw.updatedBy);
  const summary = readString(raw.summary);
  if (id === null || revision === null || updatedAt === null || updatedBy === null || summary === null) return null;
  const lineText = readString(raw.lineText);
  return { id, revision, updatedAt, updatedBy, summary, ...(lineText !== null ? { lineText } : {}) };
}

function parseConflictOutcome(raw: unknown): MemoryWriteFileResult | null {
  if (!isRecord(raw)) return null;
  const currentRevision = readString(raw.currentRevision);
  const currentContent = readString(raw.currentContent);
  if (currentRevision === null || currentContent === null) return null;
  const currentUpdatedBy = readNullableString(raw.currentUpdatedBy);
  const currentUpdatedAt = readNullableString(raw.currentUpdatedAt);
  return {
    status: "conflict",
    currentRevision,
    currentContent,
    ...(currentUpdatedBy !== undefined ? { currentUpdatedBy } : {}),
    ...(currentUpdatedAt !== undefined ? { currentUpdatedAt } : {}),
  };
}

function parseShrinkOutcome(raw: unknown): MemoryWriteFileResult | null {
  if (!isRecord(raw)) return null;
  const previousBytes = readNonNegativeNumber(raw.previousBytes);
  const nextBytes = readNonNegativeNumber(raw.nextBytes);
  if (previousBytes === null || nextBytes === null) return null;
  return { status: "shrink_confirmation_required", previousBytes, nextBytes };
}

export async function memoryListFiles(
  client: MemoryClientLike,
  input?: { readonly prefix?: string },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryListFilesResult>> {
  const call = await runCommand(
    client,
    {
      type: "memory_list_files",
      ...(input?.prefix !== undefined ? { prefix: input.prefix } : {}),
    },
    transport,
  );
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const payload = unwrapPayload(call.result.value, "memoryListFiles");
  if (!payload || !Array.isArray(payload.files)) {
    return { ok: false, kind: "failed", message: "Invalid memory file list response." };
  }
  const files: MemoryFileEntry[] = [];
  for (const item of payload.files) {
    const entry = parseFileEntry(item);
    if (entry) files.push(entry);
  }
  return { ok: true, value: { files, truncated: payload.truncated === true } };
}

export async function memoryReadFile(
  client: MemoryClientLike,
  input: { readonly path: string; readonly history: boolean },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryReadFileResult>> {
  const call = await runCommand(
    client,
    { type: "memory_read_file", path: input.path, history: input.history },
    transport,
  );
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const payload = unwrapPayload(call.result.value, "memoryReadFile");
  if (!payload) return { ok: false, kind: "failed", message: "Invalid memory file response." };
  const path = readString(payload.path);
  const content = readString(payload.content);
  const revision = readString(payload.revision);
  const updatedAt = readString(payload.updatedAt);
  const updatedBy = readString(payload.updatedBy);
  if (path === null || content === null || revision === null || updatedAt === null || updatedBy === null) {
    return { ok: false, kind: "failed", message: "Invalid memory file response." };
  }
  let history: MemoryHistoryEntry[] | undefined;
  if (Array.isArray(payload.history)) {
    history = [];
    for (const item of payload.history) {
      const parsed = parseHistoryEntry(item);
      if (parsed) history.push(parsed);
    }
  }
  return {
    ok: true,
    value: { path, content, revision, updatedAt, updatedBy, ...(history !== undefined ? { history } : {}), truncated: payload.truncated === true },
  };
}

export async function memoryWriteFile(
  client: MemoryClientLike,
  input: MemoryWriteFileInput,
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryWriteFileResult>> {
  const call = await runCommand(
    client,
    {
      type: "memory_write_file",
      path: input.path,
      baseRevision: input.baseRevision,
      content: input.content,
      ...(input.allowShrink !== undefined ? { allowShrink: input.allowShrink } : {}),
    },
    transport,
  );
  if (!call.ok) return call;

  if (!call.result.ok) {
    const err = call.result.error;
    const payload = unwrapPayload(call.result.value, "memoryWriteFile");
    if (err?.code === "conflict") {
      const conflict = parseConflictOutcome(payload) ?? parseConflictOutcome(err.details);
      if (conflict) return { ok: true, value: conflict };
    }
    if (err?.reason === "shrink_confirmation_required") {
      const shrink = parseShrinkOutcome(payload) ?? parseShrinkOutcome(err.details);
      if (shrink) return { ok: true, value: shrink };
    }
    return { ok: false, ...classifyError(call.result) };
  }

  const payload = unwrapPayload(call.result.value, "memoryWriteFile");
  if (!payload) return { ok: false, kind: "failed", message: "Invalid memory write response." };
  if (payload.status === "conflict") {
    const conflict = parseConflictOutcome(payload);
    return conflict ? { ok: true, value: conflict } : { ok: false, kind: "failed", message: "Invalid conflict response." };
  }
  if (payload.status === "shrink_confirmation_required") {
    const shrink = parseShrinkOutcome(payload);
    return shrink ? { ok: true, value: shrink } : { ok: false, kind: "failed", message: "Invalid shrink confirmation response." };
  }
  const revision = readString(payload.revision);
  if ((payload.status === undefined || payload.status === "ok") && revision !== null) {
    return { ok: true, value: { status: "ok", revision } };
  }
  return { ok: false, kind: "failed", message: "Invalid memory write response." };
}

export async function memorySearch(
  client: MemoryClientLike,
  input: { readonly query: string; readonly limit?: number; readonly cursor?: string },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemorySearchResult>> {
  const call = await runCommand(
    client,
    {
      type: "memory_search",
      query: input.query,
      ...(input.limit !== undefined ? { limit: input.limit } : {}),
      ...(input.cursor !== undefined ? { cursor: input.cursor } : {}),
    },
    transport,
  );
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const payload = unwrapPayload(call.result.value, "memorySearch");
  if (!payload || !Array.isArray(payload.hits)) {
    return { ok: false, kind: "failed", message: "Invalid memory search response." };
  }

  const hits: MemorySearchHit[] = [];
  for (const item of payload.hits) {
    if (!isRecord(item)) continue;
    const path = readString(item.path);
    const snippet = readString(item.snippet);
    if (path === null || snippet === null) continue;
    const heading = readNullableString(item.heading);
    const line = item.line === null ? null : typeof item.line === "number" && Number.isFinite(item.line) ? item.line : undefined;
    const updatedAt = readNullableString(item.updatedAt);
    const score = item.score === null ? null : typeof item.score === "number" && Number.isFinite(item.score) ? item.score : undefined;
    hits.push({
      path,
      snippet,
      ...(heading !== undefined ? { heading } : {}),
      ...(line !== undefined ? { line } : {}),
      ...(updatedAt !== undefined ? { updatedAt } : {}),
      ...(score !== undefined ? { score } : {}),
    });
  }

  const incompleteReasons: string[] = [];
  if (Array.isArray(payload.incompleteReasons)) {
    for (const reason of payload.incompleteReasons) {
      if (typeof reason === "string") incompleteReasons.push(reason);
    }
  }

  const relatedThreads: MemoryRelatedThread[] = [];
  if (Array.isArray(payload.relatedThreads)) {
    for (const item of payload.relatedThreads) {
      if (!isRecord(item)) continue;
      const threadId = readString(item.threadId);
      const title = readString(item.title);
      if (threadId === null || title === null) continue;
      const updatedAt = readNullableString(item.updatedAt);
      const snippet = readNullableString(item.snippet);
      relatedThreads.push({
        threadId,
        title,
        ...(updatedAt !== undefined ? { updatedAt } : {}),
        ...(snippet !== undefined ? { snippet } : {}),
      });
    }
  }

  const nextCursor = readNullableString(payload.nextCursor);
  return {
    ok: true,
    value: {
      hits,
      incomplete: payload.incomplete === true,
      incompleteReasons,
      ...(nextCursor !== undefined ? { nextCursor } : {}),
      relatedThreads,
    },
  };
}

export async function memoryForget(
  client: MemoryClientLike,
  selector: MemoryForgetSelector,
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryForgetResult>> {
  const call = await runCommand(client, { type: "memory_forget", selector }, transport);
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const payload = unwrapPayload(call.result.value, "memoryForget");
  const forgottenId = payload ? readString(payload.forgottenId) : null;
  const removed = payload ? readNonNegativeNumber(payload.removed) : null;
  if (forgottenId === null || removed === null) {
    return { ok: false, kind: "failed", message: "Invalid memory forget response." };
  }
  return { ok: true, value: { forgottenId, removed } };
}

export async function memorySyncNow(
  client: MemoryClientLike,
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemorySyncNowResult>> {
  const call = await runCommand(client, { type: "memory_sync_now" }, transport);
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };
  const payload = unwrapPayload(call.result.value, "memorySyncNow");
  return { ok: true, value: { started: payload && typeof payload.started === "boolean" ? payload.started : true } };
}

export async function memoryCompact(
  client: MemoryClientLike,
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryCompactResult>> {
  const call = await runCommand(client, { type: "memory_compact" }, transport);
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };
  const payload = unwrapPayload(call.result.value, "memoryCompact");
  const freedBytes = payload ? readNonNegativeNumber(payload.freedBytes) : null;
  return { ok: true, value: { freedBytes: freedBytes ?? 0 } };
}

export async function memoryRebuildIndex(
  client: MemoryClientLike,
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryRebuildIndexResult>> {
  const call = await runCommand(client, { type: "memory_rebuild_index" }, transport);
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };
  const payload = unwrapPayload(call.result.value, "memoryRebuildIndex");
  return { ok: true, value: { started: payload && typeof payload.started === "boolean" ? payload.started : true } };
}

export async function updateMemorySettings(
  client: MemoryClientLike,
  patch: { readonly memoryEnabled?: boolean; readonly memorySyncEnabled?: boolean },
): Promise<MemoryCommandOutcome<void>> {
  const call = await runCommand(client, {
    type: "update_settings",
    ...(patch.memoryEnabled !== undefined ? { memoryEnabled: patch.memoryEnabled } : {}),
    ...(patch.memorySyncEnabled !== undefined ? { memorySyncEnabled: patch.memorySyncEnabled } : {}),
  });
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };
  return { ok: true, value: undefined };
}
