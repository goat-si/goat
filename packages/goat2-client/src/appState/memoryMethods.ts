// Memory settings on the phone: the session method names and the status decode the phone and the session share.
// The session's commands and feed are in @goat2/client-runtime (goat2/memoryMethods.ts).
import type { MemoryStatusSnapshot } from "@goat2/contracts-rs";
import { MEMORY_DEFAULT_SEMANTIC_MODEL_ID } from "../memoryFeed.ts";

export type {
  BotMemoryResetResult,
  MemoryFileDocument,
  MemoryFileEntry,
  MemoryHistoryRun,
  MemoryStatusSnapshot,
  SessionClearReason,
  SessionClearedResult,
} from "@goat2/contracts-rs";

export const GOAT2_MEMORY_METHODS = {
  status: "goat2.memory.status",
  listFiles: "goat2.memory.listFiles",
  readFile: "goat2.memory.readFile",
  writeFile: "goat2.memory.writeFile",
  search: "goat2.memory.search",
  listHistoryRuns: "goat2.memory.listHistoryRuns",
  effectivePrompt: "goat2.memory.effectivePrompt",
  removeFile: "goat2.memory.removeFile",
  forget: "goat2.memory.forget",
  resetBotMemory: "goat2.memory.resetBotMemory",
} as const;

export const GOAT2_SESSION_METHODS = {
  clearSession: "goat2.thread.clearSession",
} as const;

// serde skips these false/default fields in MemoryStatusSnapshot, even though ts-rs marks them required.
export function decodeGoat2MemoryStatus(status: MemoryStatusSnapshot): MemoryStatusSnapshot {
  return {
    ...status,
    memoryRootPath: status.memoryRootPath ?? "",
    semantic: status.semantic ?? {
      enabled: false, state: "not_downloaded", modelId: MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
      indexedChunks: 0, staleFiles: 0, ramBytes: 0,
    },
    episodicRetention: status.episodicRetention ?? "90d",
    dreamEnabled: status.dreamEnabled ?? false,
    dreamRequireL1Approval: status.dreamRequireL1Approval ?? false,
    dreamPendingSessions: status.dreamPendingSessions ?? 0,
    hasGitDir: status.hasGitDir ?? false,
  };
}
