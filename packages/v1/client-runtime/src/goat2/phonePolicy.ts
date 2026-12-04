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
  WS_METHODS,
  type AuthEnvironmentScope,
} from "@goat/contracts";

/**
 * Exact set of auth scopes mapped to `PhoneFramePolicy::Scope(...)` on the GOAT 2 phone socket
 * (`crates/goat2-host/src/ws/phone.rs:842-970`). Scopes whose frames are 100% `LocalUiOnly` or
 * unmounted on paired phone sockets (e.g. `providers:manage`, `access:read`, `access:write`,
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
  ["pullRequests.activity", AuthOrchestrationReadScope],
  ["pullRequests.diff", AuthOrchestrationReadScope],
  ["pullRequests.diffFileContents", AuthOrchestrationReadScope],
  ["pullRequests.linkedThreads", AuthOrchestrationReadScope],
]);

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
 * v1 WS RPC methods whose underlying GOAT 2 host frame is `PhoneFramePolicy::LocalUiOnly`
 * (`crates/goat2-host/src/ws/phone.rs:971-1049`), even when the phone holds broader standard scopes
 * such as `settings:write`, `source-control:write`, or `orchestration:operate`.
 */
export const GOAT2_PHONE_LOCAL_ONLY_RPC_METHODS: ReadonlySet<string> = new Set([
  WS_METHODS.serverUpdateSettings,
  WS_METHODS.serverUpdateServer,
  WS_METHODS.serverUpdateServerWithProgress,
  WS_METHODS.serverCommitDesktopUpdate,
  WS_METHODS.computerUseResume,
  WS_METHODS.computerUseRemoveAllowedApp,
  WS_METHODS.vcsCreateRef,
  WS_METHODS.vcsSwitchRef,
  WS_METHODS.sourceControlCloneRepository,
  WS_METHODS.projectCloneStart,
  WS_METHODS.projectCloneCancel,
  WS_METHODS.projectCloneRetry,
  WS_METHODS.subscribeProjectClones,
  WS_METHODS.scheduledTasksUpsert,
  WS_METHODS.scheduledTasksDelete,
  CHANNEL_GATEWAY_WS_METHODS.deleteBot,
  GLOBAL_SKILLS_WS_METHODS.globalRemove,
  WS_METHODS.sshHostPrepare,
  WS_METHODS.sshHostTrust,
  WS_METHODS.sshHostForget,
]);

export function isGoat2PhoneLocalOnlyRpcMethod(method: string): boolean {
  return GOAT2_PHONE_LOCAL_ONLY_RPC_METHODS.has(method);
}
