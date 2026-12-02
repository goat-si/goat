import type {
  AuthClientMetadata,
  AuthClientSession,
  AuthEnvironmentScope,
  AuthSessionId,
  AuthWebSocketTicketUse,
  ChildSetupPurpose,
  RuntimeMode,
  ServerAuthSessionMethod,
  SessionPrincipalKind,
} from "@goat/contracts";
import type * as DateTime from "effect/DateTime";

import type * as AuthSessions from "../persistence/AuthSessions.ts";

export interface IssuedSession {
  readonly childSetupPurpose?: ChildSetupPurpose;
  readonly sessionId: AuthSessionId;
  readonly token: string;
  readonly method: ServerAuthSessionMethod;
  readonly client: AuthClientMetadata;
  readonly expiresAt: DateTime.DateTime;
  readonly scopes: ReadonlyArray<AuthEnvironmentScope>;
  readonly proofKeyThumbprint?: string;
}

export interface VerifiedSession {
  readonly sessionId: AuthSessionId;
  readonly token: string;
  readonly method: ServerAuthSessionMethod;
  readonly client: AuthClientMetadata;
  readonly expiresAt?: DateTime.DateTime;
  readonly subject: string;
  readonly scopes: ReadonlyArray<AuthEnvironmentScope>;
  readonly connectAccessGeneration?: number;
  readonly proofKeyThumbprint?: string;
  readonly runtimeModeCeiling?: RuntimeMode;
  readonly childSetupPurpose?: ChildSetupPurpose;
  readonly principalKind: SessionPrincipalKind;
  readonly penBinding?: AuthSessions.AuthSessionPenBinding;
}

export interface VerifiedWebSocketTicket extends VerifiedSession {
  readonly audience?: AuthWebSocketTicketUse;
}

export type SessionCredentialChange =
  | {
      readonly type: "clientUpserted";
      readonly clientSession: AuthClientSession;
    }
  | {
      readonly type: "clientRemoved";
      readonly sessionId: AuthSessionId;
    };
