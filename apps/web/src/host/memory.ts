// Host wire protocol helpers and live status feed for Settings > Memory and Pen 2 sync.
// Uses the Rust-generated `@goat2/contracts-rs` wire types and limits directly (1:1 with MS-H).
import {
  MEMORY_EPISODIC_SHARD_MAX_BYTES,
  MEMORY_FILES_HARD_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_HISTORY_MAX_BYTES_PER_FILE,
  MEMORY_HISTORY_MAX_VERSIONS,
  MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_PAGE_MAX_BYTES,
  MEMORY_SEARCH_DEFAULT_LIMIT,
  MEMORY_SEARCH_MAX_LIMIT,
  MEMORY_SHRINK_GATE_MAX_DROP_PERCENT,
  MEMORY_SHRINK_GATE_MIN_BYTES,
  MEMORY_STATUS_DEBOUNCE_MS,
  MEMORY_SYNC_INBOX_MAX_BYTES,
  MEMORY_SYNC_INBOX_MAX_OPS,
  MEMORY_SYNC_JOURNAL_HARD_BYTES,
  MEMORY_SYNC_JOURNAL_TARGET_BYTES,
} from "@goat2/contracts-rs";
import type {
  ClientFrame,
  CommandBody,
  CommandResult,
  HostFrame,
  MemoryBudgetSnapshot,
  MemoryCompactResult,
  MemoryEditResult,
  MemoryFileDocument,
  MemoryFileEntry,
  MemoryFileKind,
  MemoryForgetResult,
  MemoryHistoryEntry,
  MemoryIncompleteReason,
  MemoryIndexState,
  MemoryMatchKind,
  MemoryRebuildIndexResult,
  MemoryScope,
  MemorySearchHit,
  MemorySearchResult,
  MemoryStatusSnapshot,
  MemorySyncPeerState,
  MemorySyncPeerStatus,
  MemorySyncStatusSnapshot,
  ThreadId,
} from "./wire.ts";
import type { Transport } from "./transport.ts";

export {
  MEMORY_EPISODIC_SHARD_MAX_BYTES,
  MEMORY_FILES_HARD_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_HISTORY_MAX_BYTES_PER_FILE,
  MEMORY_HISTORY_MAX_VERSIONS,
  MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_PAGE_MAX_BYTES,
  MEMORY_SEARCH_DEFAULT_LIMIT,
  MEMORY_SEARCH_MAX_LIMIT,
  MEMORY_SHRINK_GATE_MAX_DROP_PERCENT,
  MEMORY_SHRINK_GATE_MIN_BYTES,
  MEMORY_STATUS_DEBOUNCE_MS,
  MEMORY_SYNC_INBOX_MAX_BYTES,
  MEMORY_SYNC_INBOX_MAX_OPS,
  MEMORY_SYNC_JOURNAL_HARD_BYTES,
  MEMORY_SYNC_JOURNAL_TARGET_BYTES,
};

export type {
  MemoryBudgetSnapshot,
  MemoryCompactResult,
  MemoryEditResult,
  MemoryFileDocument,
  MemoryFileEntry,
  MemoryFileKind,
  MemoryForgetResult,
  MemoryHistoryEntry,
  MemoryIncompleteReason,
  MemoryIndexState,
  MemoryMatchKind,
  MemoryRebuildIndexResult,
  MemoryScope,
  MemorySearchHit,
  MemorySearchResult,
  MemoryStatusSnapshot,
  MemorySyncPeerState,
  MemorySyncPeerStatus,
  MemorySyncStatusSnapshot,
};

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

export const DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS = 4000;

export interface MemoryStatusFeed {
  readonly state: "loading" | "ready" | "unavailable" | "disconnected";
  readonly status: MemoryStatusSnapshot | null;
  readonly message: string | null;
}

export type MemoryWriteFileOutcome =
  | { readonly status: "ok"; readonly edit: MemoryEditResult }
  | {
      readonly status: "conflict";
      readonly currentRevision: string;
      readonly currentContent: string;
    }
  | {
      readonly status: "shrink_refused";
      readonly path: string;
      readonly oldBytes: number;
      readonly newBytes: number;
      readonly dropPercent: number;
    };

export type MemoryCommandErrorKind =
  | "unavailable"
  | "budget_full"
  | "too_large"
  | "secret_refused"
  | "forgotten"
  | "not_found"
  | "failed";

export type MemoryCommandOutcome<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly kind: MemoryCommandErrorKind; readonly message: string };

export interface MemoryClientLike {
  command<T extends CommandBody>(body: T, clientRequestId?: string): Promise<CommandResult>;
}

const DEFAULT_UNAVAILABLE_MESSAGE = "Memory is not available on this host yet.";
const DEFAULT_DISCONNECTED_MESSAGE = "Disconnected from host.";
const DEFAULT_FAILED_MESSAGE = "Memory request failed.";

const UNAVAILABLE_REASONS: ReadonlySet<string> = new Set([
  "not_available",
  "unavailable",
  "unknown_command",
  "fake_host_unsupported",
  "invalid_frame",
  "unknown_frame",
  "bad_frame",
]);

let memorySubSeq = 0;

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function readString(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function readNonNegativeNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;
}

function isUnscopedBadFrameFor(frame: HostFrame, frameType: string): boolean {
  if (frame.type !== "error" || frame.subId !== undefined || frame.reqId !== undefined) return false;
  if (frame.code !== "bad_frame" && frame.code !== "not_available") return false;
  const escaped = frameType.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?:^|[^a-z0-9_])${escaped}(?:$|[^a-z0-9_])`).test(frame.message);
}

/**
 * Shared controller for the live `subscribe_memory` -> `memory_status` subscription.
 * Used by `HostClient.watchMemoryStatus` and standalone `watchMemoryStatus(transport, ...)`.
 */
export class MemoryStatusFeedController {
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: () => string;
  private readonly timeoutMs: number;
  private readonly watchers = new Set<(feed: MemoryStatusFeed) => void>();
  private connectionState: "connecting" | "open" | "closed" = "connecting";
  private subId: string | null = null;
  private lastStatus: MemoryStatusSnapshot | null = null;
  private feed: MemoryStatusFeed = { state: "loading", status: null, message: null };
  private replyTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    send: (frame: ClientFrame) => void,
    nextSubId: () => string,
    timeoutMs: number = DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS,
  ) {
    this.send = send;
    this.nextSubId = nextSubId;
    this.timeoutMs = timeoutMs;
  }

  private clearReplyTimer(): void {
    if (this.replyTimer !== null) {
      clearTimeout(this.replyTimer);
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
      this.replyTimer = setTimeout(() => {
        this.replyTimer = null;
        if (this.watchers.size === 0 || this.subId !== nextSubId) return;
        if (this.lastStatus === null) {
          this.publish({
            state: "unavailable",
            status: null,
            message: DEFAULT_UNAVAILABLE_MESSAGE,
          });
        }
      }, this.timeoutMs);
    }
    this.send({ type: "subscribe_memory", subId: nextSubId });
  }

  watch(cb: (feed: MemoryStatusFeed) => void): () => void {
    const firstWatcher = this.watchers.size === 0;
    this.watchers.add(cb);
    if (firstWatcher) {
      if (this.connectionState === "open") {
        if (this.lastStatus === null) {
          this.feed = { state: "loading", status: null, message: null };
        }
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
    if (this.lastStatus === null) {
      this.publish({ state: "loading", status: null, message: null });
    }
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
    if (this.lastStatus === null) {
      this.publish({ state: "loading", status: null, message: null });
    }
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

export function watchMemoryStatus(
  transport: Transport | undefined | null,
  cb: (feed: MemoryStatusFeed) => void,
  options?: { readonly timeoutMs?: number },
): () => void {
  if (!transport) {
    cb({ state: "unavailable", status: null, message: DEFAULT_UNAVAILABLE_MESSAGE });
    return () => {};
  }

  const controller = new MemoryStatusFeedController(
    (frame) => transport.send(frame),
    () => `memory-${++memorySubSeq}`,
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

function classifyError(result: CommandResult): {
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
      message:
        "Memory is full. Forget items or shorten pages to save more. Forgetting always works.",
    };
  }
  if (reason === "memory_cap_exceeded") {
    return {
      kind: "too_large",
      message: "This memory page exceeds the size limit.",
    };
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
    return {
      kind: "failed",
      message: "This memory page cannot be written to.",
    };
  }
  if (code === "not_found" || reason === "memory_not_found") {
    return { kind: "not_found", message: "Memory file not found." };
  }
  return { kind: "failed", message: rawMessage || DEFAULT_FAILED_MESSAGE };
}

async function runCommand<T extends CommandBody>(
  client: MemoryClientLike,
  body: T,
  transport?: Transport | null,
): Promise<
  | { readonly ok: true; readonly result: CommandResult }
  | { readonly ok: false; readonly kind: MemoryCommandErrorKind; readonly message: string }
> {
  if (!transport) {
    try {
      return { ok: true, result: await client.command(body) };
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

    const offFrame = transport.onFrame((frame) => {
      if (isUnscopedBadFrameFor(frame, body.type)) {
        finish({ ok: false, kind: "unavailable", message: DEFAULT_UNAVAILABLE_MESSAGE });
      }
    });

    client
      .command(body)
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

function parseConflictDetails(
  details: unknown,
): { readonly status: "conflict"; readonly currentRevision: string; readonly currentContent: string } | null {
  if (!isRecord(details)) return null;
  const currentRevision = readString(details.currentRevision);
  const currentContent = readString(details.currentContent);
  if (currentRevision === null || currentContent === null) return null;
  return { status: "conflict", currentRevision, currentContent };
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
  const path = readString(details.path) ?? fallbackPath;
  return { status: "shrink_refused", path, oldBytes, newBytes, dropPercent };
}

export async function memoryListFiles(
  client: MemoryClientLike,
  input?: { readonly prefix?: string; readonly includeConflicts?: boolean },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<readonly MemoryFileEntry[]>> {
  const call = await runCommand(
    client,
    {
      type: "memory_list_files",
      ...(input?.prefix !== undefined ? { prefix: input.prefix } : {}),
      ...(input?.includeConflicts !== undefined
        ? { includeConflicts: input.includeConflicts }
        : {}),
    },
    transport,
  );
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const files = call.result.value?.memoryFiles;
  if (!Array.isArray(files)) {
    return { ok: false, kind: "failed", message: "Invalid memory file list response." };
  }
  return { ok: true, value: files };
}

export async function memoryReadFile(
  client: MemoryClientLike,
  input: { readonly path: string; readonly includeHistory?: boolean },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryFileDocument>> {
  const call = await runCommand(
    client,
    {
      type: "memory_read_file",
      path: input.path,
      ...(input.includeHistory !== undefined ? { includeHistory: input.includeHistory } : {}),
    },
    transport,
  );
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const doc = call.result.value?.memoryFile;
  if (!doc) {
    return { ok: false, kind: "failed", message: "Invalid memory file response." };
  }
  return { ok: true, value: doc };
}

export async function memoryWriteFile(
  client: MemoryClientLike,
  input: {
    readonly path: string;
    readonly content: string;
    readonly baseRevision?: string;
    readonly allowShrink?: boolean;
  },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryWriteFileOutcome>> {
  const call = await runCommand(
    client,
    {
      type: "memory_write_file",
      path: input.path,
      content: input.content,
      ...(input.baseRevision !== undefined ? { baseRevision: input.baseRevision } : {}),
      ...(input.allowShrink !== undefined ? { allowShrink: input.allowShrink } : {}),
    },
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
    return { ok: false, ...classifyError(call.result) };
  }

  const edit = call.result.value?.memoryEdit;
  if (!edit) {
    return { ok: false, kind: "failed", message: "Invalid memory write response." };
  }
  return { ok: true, value: { status: "ok", edit } };
}

export async function memorySearch(
  client: MemoryClientLike,
  input: {
    readonly query: string;
    readonly scope?: MemoryScope;
    readonly projectKey?: string;
    readonly threadId?: ThreadId;
    readonly limit?: number;
  },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemorySearchResult>> {
  const call = await runCommand(
    client,
    {
      type: "memory_search",
      query: input.query,
      ...(input.scope !== undefined ? { scope: input.scope } : {}),
      ...(input.projectKey !== undefined ? { projectKey: input.projectKey } : {}),
      ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
      ...(input.limit !== undefined ? { limit: input.limit } : {}),
    },
    transport,
  );
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const search = call.result.value?.memorySearch;
  if (!search) {
    return { ok: false, kind: "failed", message: "Invalid memory search response." };
  }
  return { ok: true, value: search };
}

export async function memoryForget(
  client: MemoryClientLike,
  input: {
    readonly memoryId?: string;
    readonly sentence?: string;
    readonly sourceId?: string;
    readonly path?: string;
  },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryForgetResult>> {
  const call = await runCommand(
    client,
    {
      type: "memory_forget",
      ...(input.memoryId !== undefined ? { memoryId: input.memoryId } : {}),
      ...(input.sentence !== undefined ? { sentence: input.sentence } : {}),
      ...(input.sourceId !== undefined ? { sourceId: input.sourceId } : {}),
      ...(input.path !== undefined ? { path: input.path } : {}),
    },
    transport,
  );
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const forgotten = call.result.value?.memoryForget;
  if (!forgotten) {
    return { ok: false, kind: "failed", message: "Invalid memory forget response." };
  }
  return { ok: true, value: forgotten };
}

export async function memorySyncNow(
  client: MemoryClientLike,
  input?: { readonly deviceId?: string },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryStatusSnapshot>> {
  const call = await runCommand(
    client,
    {
      type: "memory_sync_now",
      ...(input?.deviceId !== undefined ? { deviceId: input.deviceId } : {}),
    },
    transport,
  );
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const status = call.result.value?.memoryStatus;
  if (!status) {
    return { ok: false, kind: "failed", message: "Invalid memory sync response." };
  }
  return { ok: true, value: status };
}

export async function memoryCompact(
  client: MemoryClientLike,
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryCompactResult>> {
  const call = await runCommand(client, { type: "memory_compact" }, transport);
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const compact = call.result.value?.memoryCompact;
  if (!compact) {
    return { ok: false, kind: "failed", message: "Invalid memory compact response." };
  }
  return { ok: true, value: compact };
}

export async function memoryRebuildIndex(
  client: MemoryClientLike,
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryRebuildIndexResult>> {
  const call = await runCommand(client, { type: "memory_rebuild_index" }, transport);
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };

  const rebuild = call.result.value?.memoryRebuildIndex;
  if (!rebuild) {
    return { ok: false, kind: "failed", message: "Invalid memory index rebuild response." };
  }
  return { ok: true, value: rebuild };
}

export async function updateMemorySettings(
  client: MemoryClientLike,
  patch: { readonly memoryEnabled?: boolean; readonly memorySyncEnabled?: boolean },
): Promise<MemoryCommandOutcome<void>> {
  const call = await runCommand(client, {
    type: "update_settings",
    ...(patch.memoryEnabled !== undefined ? { memoryEnabled: patch.memoryEnabled } : {}),
    ...(patch.memorySyncEnabled !== undefined
      ? { memorySyncEnabled: patch.memorySyncEnabled }
      : {}),
  });
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };
  return { ok: true, value: undefined };
}
