import {
  type DesktopSshPreparationProgress,
  type ExecutionEnvironmentDescriptor,
  type SshHostStatus,
  EnvironmentId,
} from "@goat2/contracts";
import { RelayEnvironmentEndpointFailure } from "@goat2/contracts/relay";
import * as Schema from "effect/Schema";

const ConnectionTargetBase = {
  environmentId: EnvironmentId,
  label: Schema.String,
};

export class PrimaryConnectionTarget extends Schema.TaggedClass<PrimaryConnectionTarget>()(
  "PrimaryConnectionTarget",
  {
    ...ConnectionTargetBase,
    httpBaseUrl: Schema.String,
    wsBaseUrl: Schema.String,
  },
) {}

export class BearerConnectionTarget extends Schema.TaggedClass<BearerConnectionTarget>()(
  "BearerConnectionTarget",
  {
    ...ConnectionTargetBase,
    connectionId: Schema.String,
  },
) {}

export class RelayConnectionTarget extends Schema.TaggedClass<RelayConnectionTarget>()(
  "RelayConnectionTarget",
  {
    ...ConnectionTargetBase,
  },
) {}

export class SshConnectionTarget extends Schema.TaggedClass<SshConnectionTarget>()(
  "SshConnectionTarget",
  {
    ...ConnectionTargetBase,
    connectionId: Schema.String,
  },
) {}

export class HubProxyConnectionTarget extends Schema.TaggedClass<HubProxyConnectionTarget>()(
  "HubProxyConnectionTarget",
  { ...ConnectionTargetBase, connectionId: Schema.String },
) {}

export class Goat2PenConnectionTarget extends Schema.TaggedClass<Goat2PenConnectionTarget>()(
  "Goat2PenConnectionTarget",
  {
    ...ConnectionTargetBase,
    connectionId: Schema.String,
    nodeId: Schema.String,
    noisePub: Schema.String,
    relays: Schema.Array(Schema.String),
    /** A pairing QR v2's direct addresses (CONTRACT v1.7); absent for a machine paired from a v1 QR. */
    direct: Schema.optionalKey(Schema.Array(Schema.String)),
    phoneKeyRef: Schema.String,
  },
) {}

export const hubProxyConnectionId = (hubEnvironmentId: string, nodeId: string): string =>
  `hub:${hubEnvironmentId}:${encodeURIComponent(nodeId)}`;

export const ConnectionTarget = Schema.Union([
  PrimaryConnectionTarget,
  BearerConnectionTarget,
  RelayConnectionTarget,
  SshConnectionTarget,
  HubProxyConnectionTarget,
  Goat2PenConnectionTarget,
]);
export type ConnectionTarget = typeof ConnectionTarget.Type;

export const PersistedConnectionTarget = Schema.Union([
  BearerConnectionTarget,
  RelayConnectionTarget,
  SshConnectionTarget,
  HubProxyConnectionTarget,
  Goat2PenConnectionTarget,
]);
export type PersistedConnectionTarget = typeof PersistedConnectionTarget.Type;

export type ConnectionTargetKind = ConnectionTarget["_tag"];

export type NetworkStatus = "unknown" | "offline" | "online";

export const ConnectionTransientReason = Schema.Literals([
  "network",
  "timeout",
  "transport",
  "endpoint-unavailable",
  "relay-unavailable",
  "remote-unavailable",
  // The host itself could not be reached (asleep, off the network). Expected
  // for laptops, so surfaces show it quietly instead of as a failure.
  "host-unreachable",
  "session-pending",
]);
export type ConnectionTransientReason = typeof ConnectionTransientReason.Type;

export const ConnectionBlockedReason = Schema.Literals([
  "authentication",
  "configuration",
  "permission",
  "unsupported",
]);
export type ConnectionBlockedReason = typeof ConnectionBlockedReason.Type;

/** A part of the path to an environment: this device, GOAT Connect, the host's tunnel, or GOAT on the host. */
export const ConnectionHop = Schema.Literals(["device", "relay", "tunnel", "server"]);
export type ConnectionHop = typeof ConnectionHop.Type;

/** The relay's endpoint failures plus the causes the client can name from other errors. */
export const ConnectionFailureCause = Schema.Literals([
  ...RelayEnvironmentEndpointFailure.literals,
  "clock_skew",
  "not_linked",
  "relay_error",
  "tunnel_pending",
  "tunnel_not_enabled",
]);
export type ConnectionFailureCause = typeof ConnectionFailureCause.Type;

/**
 * Where and why a failure happened, when the code that saw it knows. See
 * `presentConnectionDiagnosis`. `via` names the route when the hop alone does
 * not: GOAT on the host can fail behind the tunnel or on a direct route.
 */
const ConnectionFailureFields = {
  hop: Schema.optionalKey(ConnectionHop),
  via: Schema.optionalKey(Schema.Literals(["relay", "direct"])),
  failureCause: Schema.optionalKey(ConnectionFailureCause),
  httpStatus: Schema.optionalKey(Schema.Number),
};

export class ConnectionTransientError extends Schema.TaggedError<ConnectionTransientError>()(
  "ConnectionTransientError",
  {
    reason: ConnectionTransientReason,
    retryAfterMillis: Schema.optionalKey(Schema.Number),
    detail: Schema.String,
    traceId: Schema.optionalKey(Schema.String),
    sshPreparationTimedOut: Schema.optionalKey(Schema.Boolean),
    ...ConnectionFailureFields,
  },
) {
  override get message(): string {
    return this.detail;
  }
}

export class ConnectionBlockedError extends Schema.TaggedError<ConnectionBlockedError>()(
  "ConnectionBlockedError",
  {
    reason: ConnectionBlockedReason,
    detail: Schema.String,
    traceId: Schema.optionalKey(Schema.String),
    ...ConnectionFailureFields,

    serverUpdateRequired: Schema.optionalKey(Schema.Boolean),
    existingRuntimeRequired: Schema.optionalKey(Schema.Boolean),
    localProxyUnavailable: Schema.optionalKey(Schema.Boolean),
    /** This browser's own server said its cookie session is gone; its hub nodes are unknown. */
    sessionEnded: Schema.optionalKey(Schema.Boolean),
  },
) {
  override get message(): string {
    return this.detail;
  }
}

export class ConnectionAttemptSuperseded extends Schema.TaggedError<ConnectionAttemptSuperseded>()(
  "ConnectionAttemptSuperseded",
  {
    reason: Schema.Literal("superseded"),
    detail: Schema.String,
    traceId: Schema.optionalKey(Schema.String),
  },
) {
  override get message(): string {
    return this.detail;
  }
}

export type ConnectionFailure = ConnectionTransientError | ConnectionBlockedError;
export type ConnectionAttemptError = ConnectionFailure | ConnectionAttemptSuperseded;

export interface ConnectionAttemptIdentity {
  readonly supervisorId: string;
  readonly attemptId: number;
  readonly routeId: string;
}

export interface ConnectionFailureOrigin extends ConnectionAttemptIdentity {
  readonly stage: ConnectionAttemptStage;
  readonly setupTimeout: boolean;
}

export interface ConnectionSshPreparation extends ConnectionAttemptIdentity {
  readonly operationId: string;
  readonly phase: Exclude<DesktopSshPreparationProgress["phase"], null>;
  readonly hostAnswered: boolean;
}

export interface ConnectionSshRuntimeReady extends ConnectionAttemptIdentity {
  readonly operationId: string;
  readonly attachmentId: string;
  readonly runtimeStatus: SshHostStatus;
}

export const DPOP_ACCESS_TOKEN_REFRESH_SKEW_MS = 60_000;

export type PreparedHttpAuthorization =
  | {
      readonly _tag: "Bearer";
      readonly token: string;
    }
  | {
      readonly _tag: "Dpop";
      readonly accessToken: string;
      readonly expiresAtEpochMs: number;
      readonly hubProxyOwner?: {
        readonly environmentId: EnvironmentId;
        readonly nodeId: string;
        readonly httpBaseUrl: string;
        readonly endpointMode: "managed" | "direct";
      };
    };

export interface PreparedConnection {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly httpBaseUrl: string;
  readonly socketUrl: string;
  readonly hubVcsBranchSupported?: boolean;
  readonly httpAuthorization: PreparedHttpAuthorization | null;
  readonly target: ConnectionTarget;
  readonly descriptor?: ExecutionEnvironmentDescriptor;
}

export type SupervisorConnectionPhase =
  | "available"
  | "offline"
  | "connecting"
  | "backoff"
  | "connected"
  | "blocked";

export type ConnectionAttemptStage = "preparing" | "opening" | "synchronizing";

export interface SupervisorConnectionState {
  readonly desired: boolean;
  readonly network: NetworkStatus;
  readonly phase: SupervisorConnectionPhase;
  readonly stage: ConnectionAttemptStage | null;
  readonly attempt: number;
  readonly generation: number;
  readonly lastFailure: ConnectionFailure | null;
  readonly failureOrigin?: ConnectionFailureOrigin;
  readonly sshPreparation?: ConnectionSshPreparation;
  readonly sshRuntimeReady?: ConnectionSshRuntimeReady;
  readonly retryAt: number | null;
  /** While connected: saved routes whose host refused this device's credential on the way. */
  readonly refusedRouteIds: ReadonlyArray<string>;
}

export const NO_REFUSED_ROUTES: ReadonlyArray<string> = Object.freeze([]);

export type ConnectionProjectionPhase = "disconnected" | "synchronizing" | "ready";

export function connectionProjectionPhase(
  state: SupervisorConnectionState,
): ConnectionProjectionPhase {
  switch (state.phase) {
    case "connecting":
      return "synchronizing";
    case "connected":
      return "ready";
    case "available":
    case "offline":
    case "backoff":
    case "blocked":
      return "disconnected";
  }
}

export const AVAILABLE_CONNECTION_STATE: SupervisorConnectionState = Object.freeze({
  desired: false,
  network: "unknown",
  phase: "available",
  stage: null,
  attempt: 0,
  generation: 0,
  lastFailure: null,
  retryAt: null,
  refusedRouteIds: NO_REFUSED_ROUTES,
});
