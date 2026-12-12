// Host wire protocol helpers and live status feed for Settings > Memory and Pen 2 sync.
// The status controller, commands and wire parsers live in @goat2/client (memoryFeed.ts, Part 3 slice 5A) so Web and
// Mobile share them; this module keeps the Web names, the contract re-exports, the Web Transport and the browser timers.
import {
  MEMORY_EPISODIC_SHARD_MAX_BYTES, MEMORY_FILES_HARD_BYTES, MEMORY_FILES_TARGET_BYTES,
  MEMORY_HISTORY_MAX_BYTES_PER_FILE, MEMORY_HISTORY_MAX_VERSIONS, MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_PAGE_MAX_BYTES, MEMORY_SEARCH_DEFAULT_LIMIT, MEMORY_SEARCH_MAX_LIMIT,
  MEMORY_SHRINK_GATE_MAX_DROP_PERCENT, MEMORY_SHRINK_GATE_MIN_BYTES, MEMORY_STATUS_DEBOUNCE_MS,
  MEMORY_SYNC_INBOX_MAX_BYTES, MEMORY_SYNC_INBOX_MAX_OPS, MEMORY_SYNC_JOURNAL_HARD_BYTES,
  MEMORY_SYNC_JOURNAL_TARGET_BYTES, MEMORY_USER_L1_MAX_CHARS, MEMORY_RULES_L1_MAX_CHARS,
  MEMORY_BOT_L1_MAX_CHARS, MEMORY_HISTORY_GLOBAL_MAX_BYTES,
} from "@goat2/contracts-rs";
import type {
  MemoryDreamModelConfig, MemoryDreamModelMode, MemoryDreamPendingApproval, MemoryDreamReport,
  MemoryEffectivePromptPreview, MemoryEffectivePromptSlot,
  MemoryEpisodicRetention, MemoryHistoryRun, MemoryHistoryRunFileDiff, MemoryHistoryRunKind,
  MemoryRemoveResult, MemoryRevertResult, MemorySemanticState, MemorySemanticStatus, TurnMemoryReceipt,
} from "@goat2/contracts-rs";
import type {
  ClientFrame, CommandBody, MemoryBudgetSnapshot, MemoryCompactResult,
  MemoryEditResult, MemoryFileDocument, MemoryFileEntry, MemoryFileKind, MemoryForgetResult,
  MemoryHistoryEntry, MemoryIncompleteReason, MemoryIndexState, MemoryMatchKind,
  MemoryRebuildIndexResult, MemoryScope, MemorySearchHit, MemorySearchResult, MemoryStatusSnapshot,
  MemorySyncPeerState, MemorySyncPeerStatus, MemorySyncStatusSnapshot,
} from "./wire.ts";
import {
  DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS,
  MemoryStatusFeedController as CoreMemoryStatusFeedController,
  watchMemoryStatus as watchMemoryStatusWith,
  type MemoryClientLike as MemoryCommandClient,
  type MemoryStatusFeed,
  type TimerPort,
} from "@goat2/client";
import type { Transport } from "./transport.ts";

export {
  MEMORY_EPISODIC_SHARD_MAX_BYTES, MEMORY_FILES_HARD_BYTES, MEMORY_FILES_TARGET_BYTES,
  MEMORY_HISTORY_MAX_BYTES_PER_FILE, MEMORY_HISTORY_MAX_VERSIONS, MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_PAGE_MAX_BYTES, MEMORY_SEARCH_DEFAULT_LIMIT, MEMORY_SEARCH_MAX_LIMIT,
  MEMORY_SHRINK_GATE_MAX_DROP_PERCENT, MEMORY_SHRINK_GATE_MIN_BYTES, MEMORY_STATUS_DEBOUNCE_MS,
  MEMORY_SYNC_INBOX_MAX_BYTES, MEMORY_SYNC_INBOX_MAX_OPS, MEMORY_SYNC_JOURNAL_HARD_BYTES,
  MEMORY_SYNC_JOURNAL_TARGET_BYTES, MEMORY_USER_L1_MAX_CHARS, MEMORY_RULES_L1_MAX_CHARS,
  MEMORY_BOT_L1_MAX_CHARS, MEMORY_HISTORY_GLOBAL_MAX_BYTES,
};

export type {
  MemoryDreamModelConfig, MemoryDreamModelMode, MemoryDreamPendingApproval, MemoryDreamReport,
  MemoryEffectivePromptPreview, MemoryEffectivePromptSlot,
  MemoryEpisodicRetention, MemoryHistoryRun, MemoryHistoryRunFileDiff, MemoryHistoryRunKind,
  MemoryRemoveResult, MemoryRevertResult, MemorySemanticState, MemorySemanticStatus, TurnMemoryReceipt,
};

export type {
  MemoryBudgetSnapshot, MemoryCompactResult, MemoryEditResult, MemoryFileDocument, MemoryFileEntry,
  MemoryFileKind, MemoryForgetResult, MemoryHistoryEntry, MemoryIncompleteReason, MemoryIndexState,
  MemoryMatchKind, MemoryRebuildIndexResult, MemoryScope, MemorySearchHit, MemorySearchResult,
  MemoryStatusSnapshot, MemorySyncPeerState, MemorySyncPeerStatus, MemorySyncStatusSnapshot,
};

export {
  DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS,
  MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
  MEMORY_FOLDERS,
  MEMORY_L1_FILES,
  buildMemoryCommandBody as buildBody,
  classifyMemoryCommandError as classifyError,
  execMemoryCommand as execCommand,
  isRecord,
  memoryCancelDream,
  memoryCompact,
  memoryDreamNow,
  memoryEffectivePrompt,
  memoryExternalSources,
  memoryExternalSourceAdd,
  memoryExternalSourceRefresh,
  memoryExternalSourceRemove,
  memoryForget,
  memoryListFiles,
  memoryListHistoryRuns,
  memoryReadFile,
  memoryRebuildIndex,
  memoryRemoveFile,
  memoryRevertRun,
  memorySearch,
  memorySemanticAction,
  memorySyncNow,
  memoryWriteFile,
  optionalField,
  pickField,
  readBool,
  readMemoryStatusDetail,
  readNonEmptyString,
  readString,
  readStringArray,
  runMemoryCommand as runCommand,
  updateBotMemoryIsolation,
  updateMemorySettings,
  type MemoryCommandErrorKind,
  type MemoryCommandOutcome,
  type MemoryDreamStage,
  type MemorySemanticActionKind,
  type MemoryStatusDetail,
  type MemoryStatusFeed,
  type MemoryWriteFileOutcome,
} from "@goat2/client";

/** The Web command API as Memory calls it; it also forwards other Web commands (the remote memory client does). */
export type MemoryClientLike = MemoryCommandClient<CommandBody>;

type BrowserTimerHandle = ReturnType<typeof setTimeout>;
const browserTimers: TimerPort<BrowserTimerHandle> = {
  setTimeout: (callback, ms) => setTimeout(callback, ms),
  clearTimeout: (handle) => clearTimeout(handle),
};

/** Shared controller for the live `subscribe_memory` -> `memory_status` subscription, on the browser timers. */
export class MemoryStatusFeedController extends CoreMemoryStatusFeedController<BrowserTimerHandle> {
  constructor(
    send: (frame: ClientFrame) => void,
    nextSubId: () => string,
    timeoutMs: number = DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS,
  ) {
    super(send, nextSubId, browserTimers, timeoutMs);
  }
}

export function watchMemoryStatus(
  transport: Transport | undefined | null,
  cb: (feed: MemoryStatusFeed) => void,
  options?: { readonly timeoutMs?: number },
): () => void {
  return watchMemoryStatusWith(transport, cb, browserTimers, options);
}
