import {
  type AuthClientPresentationMetadata,
  type DesktopPenMembersState,
  type DesktopSshEnvironmentBootstrap,
  type DesktopSshPreparationProgress,
  type DesktopSshAttemptContext,
  type DesktopSshEnvironmentTarget,
  EnvironmentId,
  type ExecutionEnvironmentDescriptor,
} from "@goat2/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import type * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import type * as Socket from "effect/socket/Socket";
import type { Goat2PenConnectionTarget } from "../connection/model.ts";

import type { ConnectionAttemptError } from "../connection/model.ts";
import type { AuthorizedRemoteEnvironment } from "../authorization/service.ts";
import type { VerifiedSshEndpoint } from "../environment/descriptor.ts";
import type { SshPairingGrant } from "../connection/catalog.ts";

export interface Goat2PenSocketOpenOptions {
  /**
   * The socket races a resumed socket for the same machine. The platform must not evict the
   * resumed socket for it: one of the two closes when the race ends.
   */
  readonly replacement?: true;
  /**
   * The upgrade probe's dial (connectedLease): before it dials, the platform gives the machine's
   * direct candidates their head start again, so a relay that won an earlier dial does not win this
   * one by default.
   */
  readonly preferDirect?: true;
}

/** The path a Pen socket's session took: a direct session, or one a relay carries. */
export type Goat2PenPath = "direct" | "relay";

/** A Pen socket; a platform that can tell which path the session took answers penPath. */
export type Goat2PenSocketLike = Socket.WebSocketLike & {
  /** The open session's path, or null while unknown, after close, or on a platform that cannot tell. */
  readonly penPath?: () => Promise<Goat2PenPath | null>;
};

export class Goat2PenSocket extends Context.Service<Goat2PenSocket, {
  readonly open: (
    target: Goat2PenConnectionTarget,
    options?: Goat2PenSocketOpenOptions,
  ) => Goat2PenSocketLike;
  /**
   * Emits when the platform finds a new direct candidate for the machine (LAN discovery resolved
   * it); a lease on a relay then runs its upgrade probe soon. Absent where there is no discovery.
   */
  readonly directCandidates?: (nodeId: string) => Stream.Stream<void>;
}>()("@goat/client-runtime/platform/capabilities/Goat2PenSocket") {}

export interface PreparedSshEnvironment {
  readonly bootstrap: DesktopSshEnvironmentBootstrap;
  readonly bearerToken: string;
  readonly verifiedEndpoint?: VerifiedSshEndpoint;
  readonly authorization?: AuthorizedRemoteEnvironment;
  readonly sshPairingGrant?: SshPairingGrant;
}

export interface ProvisionedSshEnvironment extends PreparedSshEnvironment {
  readonly environmentId: EnvironmentId;
  readonly label: string;
}

/** Stable for one signed-in session, including same-account token refreshes. */
export interface CloudSessionIdentity {
  readonly accountId: string;
}

export class CloudSession extends Context.Service<
  CloudSession,
  {
    readonly identity: Effect.Effect<Option.Option<CloudSessionIdentity>>;
    readonly clerkToken: Effect.Effect<string, ConnectionAttemptError>;
  }
>()("@goat/client-runtime/platform/capabilities/CloudSession") {}

export class RelayDeviceIdentity extends Context.Service<
  RelayDeviceIdentity,
  {
    readonly deviceId: Effect.Effect<Option.Option<string>, ConnectionAttemptError>;
  }
>()("@goat/client-runtime/platform/capabilities/RelayDeviceIdentity") {}

/**
 * A random id this client keeps across launches. Environments it connects to
 * record its hash, so two environments opened from one device share an owner
 * in analytics even when nobody is signed in.
 */
export class AnalyticsDevice extends Context.Reference<{
  readonly id: Effect.Effect<Option.Option<string>>;
}>("@goat/client-runtime/platform/capabilities/AnalyticsDevice", {
  defaultValue: () => ({ id: Effect.succeedNone }),
}) {}

export type PenMembersInput = { readonly kind: "disabled" } | DesktopPenMembersState;
export class PenMembersGateway extends Context.Reference<{
  readonly desktop: Stream.Stream<DesktopPenMembersState>;
  readonly enabled: Stream.Stream<boolean>;
}>("@goat/client-runtime/platform/capabilities/PenMembersGateway", {
  defaultValue: () => ({ desktop: Stream.never, enabled: Stream.succeed(false) }),
}) {}

export class ClientPresentation extends Context.Service<
  ClientPresentation,
  {
    readonly metadata: AuthClientPresentationMetadata;
  }
>()("@goat/client-runtime/platform/capabilities/ClientPresentation") {}

export class PrimaryEnvironmentAuth extends Context.Service<
  PrimaryEnvironmentAuth,
  {
    readonly bearerToken: Effect.Effect<Option.Option<string>, ConnectionAttemptError>;
    /**
     * One read of the session at httpBaseUrl, for a primary signed in by this page's cookie: true
     * only when that server's decoded answer says this browser is not signed in. Absent where the
     * primary signs in by bearer.
     */
    readonly sessionEnded?: (httpBaseUrl: string) => Effect.Effect<boolean>;
  }
>()("@goat/client-runtime/platform/capabilities/PrimaryEnvironmentAuth") {}

export class SshEnvironmentGateway extends Context.Service<
  SshEnvironmentGateway,
  {
    /**
     * With `expectedEnvironmentId`, a server that is a different machine fails
     * before its one-time pairing credential is spent.
     */
    readonly provision: (
      target: DesktopSshEnvironmentTarget,
      expectedEnvironmentId?: EnvironmentId,
      options?: {
        readonly keyOnly?: boolean;
        readonly installation?: "existing-only";
        readonly penNodeId?: string;
        readonly connectionId?: string;
        readonly onPreparationProgress?: (
          progress: DesktopSshPreparationProgress,
        ) => Effect.Effect<void>;
      },
    ) => Effect.Effect<ProvisionedSshEnvironment, ConnectionAttemptError>;
    /**
     * Starts or reuses the remote server for a saved connection. Returns
     * `bearerToken`, the token this client saved from an earlier pairing, while
     * the host still accepts it with the standard scopes, and pairs again only
     * when it does not, so a reconnect adds no session on the host.
     */
    readonly prepare: (input: {
      readonly connectionId: string;
      readonly installation?: "existing-only";
      readonly penNodeId?: string;
      readonly expectedEnvironmentId: EnvironmentId;
      readonly target: DesktopSshEnvironmentTarget;
      readonly bearerToken?: string;
      readonly onHostAnswered?: Effect.Effect<void>;
      readonly onPreparationProgress?: (
        progress: DesktopSshPreparationProgress,
      ) => Effect.Effect<void>;
      readonly attemptContext?: DesktopSshAttemptContext;
      /** Runs beside saved-session validation; its result is used only if that session is accepted. */
      readonly authorize?: (
        prepared: PreparedSshEnvironment,
        onEndpointVerified: (descriptor: ExecutionEnvironmentDescriptor) => Effect.Effect<void>,
      ) => Effect.Effect<AuthorizedRemoteEnvironment, ConnectionAttemptError>;
    }) => Effect.Effect<PreparedSshEnvironment, ConnectionAttemptError>;
    readonly disconnect: (
      target: DesktopSshEnvironmentTarget,
    ) => Effect.Effect<void, ConnectionAttemptError>;
  }
>()("@goat/client-runtime/platform/capabilities/SshEnvironmentGateway") {}

export class PrimaryConnectionEndpoint extends Context.Service<
  PrimaryConnectionEndpoint,
  {
    readonly endpoint: Effect.Effect<
      {
        readonly httpBaseUrl: string;
        readonly bearerToken: Option.Option<string>;
      },
      ConnectionAttemptError
    >;
  }
>()("@goat/client-runtime/platform/capabilities/PrimaryConnectionEndpoint") {}
