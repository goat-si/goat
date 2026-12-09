// HostClient: owns the transport, the folded state (store.ts) and the outbox; React reads it via HostProvider.
// Its layer chain is the shared host client core (@goat2/client hostClient/); ./client/ keeps the browser platform,
// the localStorage cache and the re-exports. This file is the public entry point and re-exports the public API.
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
