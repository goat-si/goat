// HostClient: owns the transport, the folded state (store.ts) and the outbox; React reads it via HostProvider.
// The implementation lives in ./client/: shared types and helpers, the localStorage cache, and HostClient built as a
// chain of layers (state -> snapshot -> commands -> threads -> workspace -> feeds -> watches -> settings -> forge ->
// connection -> frames -> hostClient). This file is the public entry point and re-exports the public API.
export type { RemoteSettingsFeedState } from "./remoteSettingsFeeds.ts";
export type { ComposerSkillCatalogAnswer, ComputerUseTargetsAnswer } from "./composerCatalogRpc.ts";
export type {
  FleetAppOrServerUpdateItem,
  FleetAppOrServerUpdateStatus,
  FleetRuntimeKind,
  FleetRuntimeUpdateItem,
  FleetRuntimeUpdateStatus,
  FleetUpdateApplyAnswer,
  FleetUpdateApplyInput,
  FleetUpdateApplyItemResult,
  FleetUpdateApplyResult,
  FleetUpdateApplyTarget,
  FleetUpdateCheckAnswer,
  FleetUpdateCheckInput,
  FleetUpdateCheckResult,
  OpenCodexSyncAnswer,
  OpenCodexSyncFailure,
  OpenCodexSyncInput,
  OpenCodexSyncResult,
  SshHostPrepareAnswer,
  SshHostPrepareInput,
  SshHostPrepareResult,
} from "./fleetUpdateRpc.ts";
export type { MachineProjectsFeed, MachineProjectsState } from "./client/remoteProjectsFeed.ts";
export type { AttentionBatch, AttentionWatcher } from "./client/attentionFeed.ts";
export type {
  WorkspaceFileScope,
  ProjectsFeed,
  ProjectClonesFeed,
  FleetFeed,
  InboxFeed,
  MachineOpenState,
  ProviderFeedState,
  StorageCleanupFeed,
  CommandOptions,
  ListRefsAnswer,
  SearchThreadsAnswer,
  AttachmentUploadUrlAnswer,
  AppearanceSettingsPatch,
  AppearanceReadAnswer,
  AppearanceUpdateAnswer,
  AgentCursorFrameEvent,
  BrowserOwnerEvent,
  CacheSnapshot,
  CacheStorage,
  CardChanges,
  ComputerUseStateSnapshot,
  HostSnapshot,
  WorkspaceWatchFrame,
  VcsStatusUpdateEvent,
  VcsBranchUpdateEvent,
  PreviewFrameSubscribeInput,
  LiveViewTargetInput,
} from "./client/shared.ts";
export {
  MAX_INBOX_PARTS,
  MAX_INBOX_ITEMS,
  INBOX_PARTIAL_STALL_MS,
  CARD_WATCH_INTERVAL_MS,
  CARD_PUBLISH_MS,
  CARD_PUBLISH_HIDDEN_MS,
  INITIAL_COMPUTER_USE_STATE,
  newId,
  CLOSED_THREADS_KEPT,
  TOOL_OUTPUT_BATCH_MS,
  WORKSPACE_WATCH_DIRS_MAX,
} from "./client/shared.ts";
export {
  LOCAL_STORAGE_CACHE_DEBOUNCE_MS,
  CACHE_CARDS_MAX,
  CACHE_THREADS_MAX,
  localStorageCache,
} from "./client/cache.ts";
export { HostClient } from "./client/hostClient.ts";
