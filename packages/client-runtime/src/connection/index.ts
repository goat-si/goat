export * from "./catalog.ts";
export * from "./diagnosis.ts";
export * as Connectivity from "./connectivity.ts";
export * as CredentialStore from "./credentialStore.ts";
export {
  ConnectionDriver,
  type ConnectionDriverProgress,
  type EnvironmentConnectionLease,
} from "./driver.ts";
export * from "./errors.ts";
export { setFocusedEstablishmentEnvironment } from "./establishmentGate.ts";
export * from "./hydrationScheduler.ts";
export * from "./viewedEnvironment.ts";
export * from "./pullRequestRoutingPermissions.ts";
export * from "./hostFreeze.ts";
export * as Connection from "./layer.ts";
export * from "./model.ts";
export * as ConnectionOnboarding from "./onboarding.ts";
export * from "./presentation.ts";
export * from "./pairingDiagnostics.ts";
export * as ProfileStore from "./profileStore.ts";
export * from "./routes.ts";
export { sshPreparationFailure } from "./sshFailure.ts";
export { withSshConnectionTiming } from "./sshTiming.ts";
export { type RouteCheck } from "./driver.ts";
export * as EnvironmentRegistry from "./registry.ts";
// Flat so consumers' inferred types can name them.
export {
  EnvironmentNotRegisteredError,
  PlatformEnvironmentRemovalError,
  activeDemandIds,
  type ActiveConnectionDemand,
} from "./registry.ts";
export * as EnvironmentSupervisor from "./supervisor.ts";
export * as Wakeups from "./wakeups.ts";
export { QUIET_RESUME_MS } from "./wakeups.ts";
export {
  RECONNECT_BASE_DELAY_MS,
  RECONNECT_HEALTHY_RESET_MS,
  RECONNECT_MAX_DELAY_MS,
  createReconnectBackoff,
  fullJitterBackoffMs,
  type ReconnectBackoffController,
} from "./reconnectBackoff.ts";
export {
  notifyGoat2ShellIncludeRemotePolicyChanged,
  retireGoat2ShellCursor,
  setDefaultGoat2ShellCursorPersistence,
  setGoat2ShellIncludeRemotePolicy,
  type Goat2ShellCursorPersistence,
  type Goat2ShellIncludeRemotePolicy,
} from "../goat2/shellMethod.ts";
export { goat2BotRosterListWaitMs, setGoat2BotRosterListWaitMs } from "../goat2/botMethods.ts";
export {
  retireGoat2ThreadCursor,
  setDefaultGoat2ThreadCursorPersistence,
  trimDefaultGoat2ThreadCursorStore,
  type Goat2ThreadCursorPersistence,
} from "../goat2/threadMethod.ts";

export { orchestrationProtocolCompatibilityError } from "./compatibility.ts";
// Flat so consumers' inferred command types can name it.
export { OutdatedHostUpdateError } from "./outdatedHostUpdate.ts";

export * from "./desktopLocal.ts";
export * from "./environmentLoopbackUrl.ts";

export * as HubProxyAuth from "./hubProxyAuthSource.ts";
export type { HubProxyAuthorization } from "./hubProxyAuthSource.ts";
export * from "./hubProxyDiscovery.ts";

export * as PenDiscovery from "./penDiscovery.ts";
export type { PenMemberState, PenMemberStatus } from "./penDiscovery.ts";
export * as PenMembership from "./penMembership.ts";

export { flushGoat2PendingPersistence } from "../goat2/shellLive.ts";
