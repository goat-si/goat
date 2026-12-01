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
export * from "./pullRequestRoutingPermissions.ts";
export * from "./hostFreeze.ts";
export * as Connection from "./layer.ts";
export * from "./model.ts";
export * as ConnectionOnboarding from "./onboarding.ts";
export * from "./presentation.ts";
export { formatConnectionDiagnostic } from "./diagnostic.ts";
export * from "./pairingDiagnostics.ts";
export * as ProfileStore from "./profileStore.ts";
export * from "./routes.ts";
export { sshPreparationFailure } from "./sshFailure.ts";
export { withSshConnectionTiming } from "./sshTiming.ts";
export { type RouteCheck } from "./driver.ts";
export * as EnvironmentRegistry from "./registry.ts";
// Flat so consumers' inferred types can name them.
export { EnvironmentNotRegisteredError, PlatformEnvironmentRemovalError } from "./registry.ts";
export * as EnvironmentSupervisor from "./supervisor.ts";
export * as Wakeups from "./wakeups.ts";

export { orchestrationProtocolCompatibilityError } from "./compatibility.ts";
// Flat so consumers' inferred command types can name it.
export { OutdatedHostUpdateError } from "./outdatedHostUpdate.ts";

export * from "./desktopLocal.ts";
export * from "./environmentLoopbackUrl.ts";
export { handleConnectionCatalogOperation } from "./catalogHost.ts";

export * as HubProxyAuth from "./hubProxyAuthSource.ts";
export type { HubProxyAuthorization } from "./hubProxyAuthSource.ts";
export * from "./hubProxyDiscovery.ts";

export * as PenDiscovery from "./penDiscovery.ts";
export type { PenMemberState, PenMemberStatus } from "./penDiscovery.ts";
export * as PenMembership from "./penMembership.ts";
export * from "./penTransport.ts";
export {
  enrollEnvironmentOverPen,
  penAutoEnrollAttemptKey,
  penEndpointMatchesEntry,
  watchPenAutoEnroll,
} from "./penAutoEnroll.ts";
