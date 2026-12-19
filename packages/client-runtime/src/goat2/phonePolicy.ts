import {
  AuthDiagnosticsReadScope,
  AuthFilesystemReadScope,
  AuthFilesystemWriteScope,
  AuthMemoryReadScope,
  AuthMemoryWriteScope,
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthSettingsWriteScope,
  AuthSourceControlWriteScope,
  AuthTerminalOperateScope,
  AuthTerminalReadScope,
  CHANNEL_GATEWAY_WS_METHODS,
  GLOBAL_SKILLS_WS_METHODS,
  ORCHESTRATION_V2_WS_METHODS,
  WS_METHODS,
  type AuthEnvironmentScope,
} from "@goat2/contracts";

/**
 * Exact set of auth scopes mapped to `PhoneFramePolicy::Scope(...)` on the GOAT 2 phone socket
 * (`crates/goat2-host-ws/src/ws/phone.rs:794-1050`). Scopes whose frames are 100% `LocalUiOnly`
 * or unmounted on paired phone sockets (e.g. `providers:manage`, `access:read`, `access:write`,
 * `environment:maintain`, `relay:read`, `relay:write`, `preview:operate`, `memory:sync`) are
 * excluded so phone UI never presents controls the host unconditionally rejects.
 */
export const GOAT2_PHONE_FRAME_POLICY_SCOPES: ReadonlySet<AuthEnvironmentScope> = new Set([
  AuthOrchestrationReadScope,
  AuthOrchestrationOperateScope,
  AuthDiagnosticsReadScope,
  AuthFilesystemReadScope,
  AuthFilesystemWriteScope,
  AuthTerminalReadScope,
  AuthTerminalOperateScope,
  AuthSourceControlWriteScope,
  AuthMemoryReadScope,
  AuthMemoryWriteScope,
  AuthSettingsWriteScope,
]);

// v1 apps/server/src/auth/RpcAuthorization.ts:223-230; these reads use orchestration:read.
export const GOAT2_PHONE_PR_READ_METHOD_SCOPES: ReadonlyMap<string, AuthEnvironmentScope> = new Map([
  [WS_METHODS.pullRequestsFilesViewed, AuthOrchestrationReadScope],
  ["pullRequests.activity", AuthOrchestrationReadScope],
  ["pullRequests.diff", AuthOrchestrationReadScope],
  ["pullRequests.diffFileContents", AuthOrchestrationReadScope],
  ["pullRequests.linkedThreads", AuthOrchestrationReadScope],
  ["pullRequests.reviewerCandidates", AuthOrchestrationReadScope],
  ["pullRequests.labelCandidates", AuthOrchestrationReadScope],
]);

// v1 packages/contracts/src/clientRpcPermissions.ts:138-148.
export const GOAT2_PHONE_PR_WRITE_METHOD_SCOPES: ReadonlyMap<string, AuthEnvironmentScope> = new Map([
  [WS_METHODS.pullRequestsSetFilesViewed, AuthSourceControlWriteScope],
  ["pullRequests.runAction", AuthSourceControlWriteScope],
  ["pullRequests.update", AuthSourceControlWriteScope],
  ["pullRequests.comment", AuthSourceControlWriteScope],
  ["pullRequests.updateComment", AuthSourceControlWriteScope],
  ["pullRequests.submitReview", AuthSourceControlWriteScope],
  ["pullRequests.replyToThread", AuthSourceControlWriteScope],
  ["pullRequests.setThreadResolution", AuthSourceControlWriteScope],
  ["pullRequests.setReaction", AuthSourceControlWriteScope],
  ["pullRequests.requestReviewers", AuthSourceControlWriteScope],
  ["pullRequests.setLabels", AuthSourceControlWriteScope],
  [WS_METHODS.gitPreparePullRequestThread, AuthSourceControlWriteScope],
]);

/** v1 clientRpcPermissions.ts:354-357: a worktree associated with a thread also operates on it. */
export function goat2PhonePrCheckoutScopes(input: { readonly mode: "local" | "worktree"; readonly threadId?: string }): readonly AuthEnvironmentScope[] {
  return input.mode === "worktree" && input.threadId !== undefined
    ? [AuthSourceControlWriteScope, AuthOrchestrationOperateScope]
    : [AuthSourceControlWriteScope];
}

/**
 * Reconciles host-announced `phone_hello.scopes` against the phone socket's frame policy so
 * controls gated purely on local-only scopes stay hidden on paired phones.
 */
export function reconcileGoat2PhoneScopes(
  scopes: ReadonlyArray<AuthEnvironmentScope>,
): ReadonlyArray<AuthEnvironmentScope> {
  return scopes.filter((scope) => GOAT2_PHONE_FRAME_POLICY_SCOPES.has(scope));
}

/**
 * v1 WS RPC methods whose underlying GOAT 2 host frame is `PhoneFramePolicy::LocalUiOnly` or
 * desktop-only (`crates/goat2-host-ws/src/ws/phone.rs:892-1049`), even when the phone holds
 * broader standard scopes such as `settings:write`, `source-control:write`, `memory:write`,
 * or `orchestration:operate`.
 *
 * Note: `CHANNEL_GATEWAY_WS_METHODS.deleteBot` maps to `archive_bot` (`orchestration:operate`)
 * rather than `delete_bot` (`LocalUiOnly`), so member-bot archiving stays enabled.
 */
export const GOAT2_PHONE_LOCAL_ONLY_RPC_METHODS: ReadonlySet<string> = new Set([
  WS_METHODS.serverUpdateSettings,
  WS_METHODS.serverUpsertKeybinding,
  WS_METHODS.serverRemoveKeybinding,
  WS_METHODS.serverUpdateServer,
  WS_METHODS.serverUpdateServerWithProgress,
  WS_METHODS.serverCommitDesktopUpdate,
  WS_METHODS.serverRunStorageCleanup,
  WS_METHODS.serverRespondWorktreeCleanupPreview,
  WS_METHODS.serverGetStorageCleanupReport,
  WS_METHODS.serverCheckOpenCodexUpdate,
  WS_METHODS.serverPlanOpenCodexSync,
  WS_METHODS.serverSyncOpenCodex,
  WS_METHODS.serverSubscribeOpenCodexSync,
  WS_METHODS.previewSessionsFrames,
  WS_METHODS.computerUseResume,
  "goat2.resumeComputerUse",
  WS_METHODS.computerUseRemoveAllowedApp,
  WS_METHODS.providerInstallStart,
  WS_METHODS.providerInstallCancel,
  WS_METHODS.providerInstallRemove,
  WS_METHODS.providerAuthStart,
  WS_METHODS.providerAuthComplete,
  WS_METHODS.providerAuthRespond,
  WS_METHODS.providerAuthCancel,
  WS_METHODS.providerAuthRemoveMethod,
  WS_METHODS.providerAuthLogout,
  WS_METHODS.serverSearchAcpRegistry,
  WS_METHODS.serverPrepareAcpRegistryAgent,
  WS_METHODS.serverUninstallAcpRegistryManagedBinary,
  WS_METHODS.serverAcceptAcpRegistryUrlAuth,
  WS_METHODS.serverListAcpRegistrySessions,
  WS_METHODS.serverSetAcpRegistryProvider,
  WS_METHODS.serverDisableAcpRegistryProvider,
  WS_METHODS.serverLogoutAcpRegistry,
  WS_METHODS.serverUpdateProvider,
  WS_METHODS.memoryRevertResolution,
  WS_METHODS.memoryHubReconcile,
  WS_METHODS.memoryResetReportAttempts,
  WS_METHODS.memoryOwnerSourceReadPolicyGet,
  WS_METHODS.memoryOwnerSourceReadPolicyUpdate,
  WS_METHODS.memoryHubSettingsGet,
  WS_METHODS.memoryHubSettingsUpdate,
  WS_METHODS.memorySuggestionsAccept,
  WS_METHODS.memorySuggestionsDismiss,
  WS_METHODS.memoryImportProvider,
  WS_METHODS.vcsCreateWorktree,
  WS_METHODS.sourceControlCloneRepository,
  WS_METHODS.projectCloneStart,
  WS_METHODS.projectCloneCancel,
  WS_METHODS.projectCloneRetry,
  WS_METHODS.subscribeProjectClones,
  // URL token rotation stays at the desktop; an owner phone rotates a signed routine's signing
  // secret (scheduledTasks.rotateWebhookSecret, W2-B09) and creates, edits and deletes routines.
  WS_METHODS.scheduledTasksRotateWebhookToken,
  // Request history, a test send and a replay are LocalUiOnly on the host, like token rotation.
  WS_METHODS.scheduledTasksListWebhookDeliveries,
  WS_METHODS.scheduledTasksGetWebhookDelivery,
  WS_METHODS.scheduledTasksListAppEventCatalog,
  WS_METHODS.scheduledTasksListAppEventAttempts,
  WS_METHODS.scheduledTasksTestAppEvent,
  WS_METHODS.scheduledTasksTestWebhook,
  WS_METHODS.scheduledTasksReplayWebhookDelivery,
  GLOBAL_SKILLS_WS_METHODS.globalRemove,
  WS_METHODS.sshHostPrepare,
  WS_METHODS.sshHostTrust,
  WS_METHODS.sshHostForget,
]);

/**
 * `orchestrationV2.dispatchCommand` command types whose GOAT 2 host frame is
 * `PhoneFramePolicy::LocalUiOnly` or unsupported on paired Pen sockets.
 */
export const GOAT2_PHONE_LOCAL_ONLY_ORCHESTRATION_COMMAND_TYPES: ReadonlySet<string> = new Set([
  "checkpoint.rollback",
  "thread.pull-request.link",
  "thread.pull-request.unlink",
  "thread.promote",
]);

/**
 * Channel methods a GOAT 2 host does not serve at all: it has no channel ledger, so no task views
 * (Pin, Mark done) and no task snoozes. A paired phone hides the controls that would send them.
 */
export const GOAT2_PHONE_UNSERVED_CHANNEL_METHODS: ReadonlySet<string> = new Set([
  CHANNEL_GATEWAY_WS_METHODS.updateTaskView,
  CHANNEL_GATEWAY_WS_METHODS.snoozeBotTask,
  CHANNEL_GATEWAY_WS_METHODS.unsnoozeBotTask,
]);

/**
 * GOAT Bot input tied to a ledger task or question. A GOAT 2 host takes plain messages to a bot
 * (`send_input` on its session thread) and has no tasks or questions to tie them to.
 */
export function isTaskScopedChannelInput(input: unknown): boolean {
  if (typeof input !== "object" || input === null) return false;
  const fields = input as { readonly taskId?: unknown; readonly questionId?: unknown; readonly intent?: unknown };
  return (
    fields.taskId !== undefined ||
    fields.questionId !== undefined ||
    (fields.intent !== undefined && fields.intent !== "message")
  );
}

export function isGoat2PhoneLocalOnlyRpcMethod(method: string, input?: unknown): boolean {
  // Model picker stars are the one host setting a phone saves through server.updateSettings (#6330).
  if (method === WS_METHODS.serverUpdateSettings && goat2ModelFavoriteChanges(input) !== null) {
    return false;
  }
  if (GOAT2_PHONE_LOCAL_ONLY_RPC_METHODS.has(method)) {
    return true;
  }
  if (GOAT2_PHONE_UNSERVED_CHANNEL_METHODS.has(method)) {
    return true;
  }
  if (method === CHANNEL_GATEWAY_WS_METHODS.ingest && isTaskScopedChannelInput(input)) {
    return true;
  }
  if (
    method === ORCHESTRATION_V2_WS_METHODS.dispatchCommand &&
    typeof input === "object" &&
    input !== null &&
    "type" in input &&
    typeof input.type === "string"
  ) {
    return GOAT2_PHONE_LOCAL_ONLY_ORCHESTRATION_COMMAND_TYPES.has(input.type);
  }
  return false;
}

export interface Goat2ModelFavoriteChange {
  readonly provider: string;
  readonly model: string;
  readonly favorite: boolean;
}

/**
 * The stars and unstars of a v1 `server.updateSettings` input that changes nothing but model favorites,
 * or null for any other input (goat-si/goat#6330). A GOAT 2 host takes them as
 * `update_settings.setModelFavorites`, a phone-safe field under `settings:write`
 * (`crates/goat2-host-ws/src/ws/phone_policy.rs`). `migrateModelPreferences.favorites` may come with
 * them: the host's list is the record, so there is nothing to migrate and it is left out.
 */
export function goat2ModelFavoriteChanges(input: unknown): ReadonlyArray<Goat2ModelFavoriteChange> | null {
  if (typeof input !== "object" || input === null) return null;
  const { patch, ...rest } = input as { readonly patch?: unknown };
  if (Object.values(rest).some((value) => value !== undefined)) return null;
  if (typeof patch !== "object" || patch === null) return null;
  let changes: ReadonlyArray<Goat2ModelFavoriteChange> = [];
  let favoritesOnly = false;
  for (const [key, value] of Object.entries(patch)) {
    if (value === undefined) continue;
    if (key === "migrateModelPreferences") {
      if (typeof value !== "object" || value === null) return null;
      const migrate = value as Record<string, unknown>;
      if (Object.entries(migrate).some(([field, entry]) => field !== "favorites" && entry !== undefined))
        return null;
      favoritesOnly = true;
      continue;
    }
    if (key !== "setModelFavorites" || !Array.isArray(value)) return null;
    const parsed: Goat2ModelFavoriteChange[] = [];
    for (const entry of value as ReadonlyArray<unknown>) {
      if (typeof entry !== "object" || entry === null) return null;
      const { provider, model, favorite } = entry as Record<string, unknown>;
      if (typeof provider !== "string" || typeof model !== "string" || typeof favorite !== "boolean")
        return null;
      parsed.push({ provider, model, favorite });
    }
    changes = parsed;
    favoritesOnly = true;
  }
  return favoritesOnly ? changes : null;
}
