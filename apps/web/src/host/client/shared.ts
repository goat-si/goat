// HostClient shared types, constants and small helpers (re-exported by client.ts); they live in @goat2/client
// (clientSharedTypes.ts, Part 3 Wave 6A) beside the host client core.
export {
  CACHE_LINES, CARD_PUBLISH_HIDDEN_MS, CARD_PUBLISH_MS, CARD_WATCH_INTERVAL_MS, CLOSED_THREADS_KEPT, IDLE_MACHINE_OPEN_STATE,
  INBOX_MAX_RESYNC_ATTEMPTS, INBOX_PARTIAL_STALL_MS, INBOX_RESYNC_BACKOFF, INITIAL_COMPUTER_USE_STATE, MAX_INBOX_ITEMS, MAX_INBOX_PARTS,
  NO_STORAGE_CLEANUP, REMOTE_MACHINE_UNAVAILABLE, THREAD_STREAM_FRAMES, TOOL_OUTPUT_BATCH_MS, WORKSPACE_WATCH_DIRS_MAX, capWatch, newId,
  type AgentCursorFrameEvent, type AppearanceReadAnswer, type AppearanceSettingsPatch, type AppearanceUpdateAnswer,
  type AttachmentUploadUrlAnswer, type BrowserOwnerEvent, type CacheSnapshot, type CacheStorage, type CardChanges, type CommandOptions,
  type ComputerUseStateSnapshot, type FleetFeed, type HostSnapshot, type InboxFeed, type ListRefsAnswer, type LiveViewTargetInput,
  type MachineOpenState, type PreviewFrameSubscribeInput, type PreviewFrameWatch, type ProjectClonesFeed, type ProjectsFeed,
  type ProviderFeedState, type PullRequestWatch, type SearchThreadsAnswer, type StorageCleanupFeed, type TerminalGrid, type TerminalWatch,
  type VcsAnswer, type VcsBranchUpdateEvent, type VcsBranchWatch, type VcsStatusUpdateEvent, type VcsStatusWatch,
  type WorkspaceFileScope, type WorkspaceWatch, type WorkspaceWatchFrame,
} from "@goat2/client";
