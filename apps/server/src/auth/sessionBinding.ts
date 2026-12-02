import type { AuthSessionId, SessionPrincipalKind } from "@goat/contracts";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";

import type { AuthSessionPenBinding } from "../persistence/AuthSessions.ts";
import type { ConnectionContext } from "./connectionContext.ts";
import { MCP_CLIENT_SUBJECT } from "./mcpClientSubject.ts";
import { SessionBindingRefusedError, SessionCredentialIssueError } from "./sessionStoreErrors.ts";

/** Subject of a member proxy session (mesh link design §5); never a person. */
export const PEN_PROXY_SUBJECT = "pen-proxy";
/** Subject of a Pen v1.3 paired phone client session; bound to a phone client key. */
export const PEN_CLIENT_SUBJECT = "pen-client";
/** Prefix distinguishing a phone client id stored in pen_sign_pub from a member Ed25519 key. */
export const PEN_CLIENT_SIGN_PUB_PREFIX = "client:";
export const PEN_SESSION_MAX_TTL = Duration.hours(12);

/** The kind a new session gets when its issuer does not name one. */
export const defaultPrincipalKind = (subject: string): SessionPrincipalKind =>
  subject === MCP_CLIENT_SUBJECT ? "outside_client" : "person";

/** Why a requested session shape is refused, or undefined when it is valid. */
const issueShapeRefusal = (
  subject: string,
  kind: SessionPrincipalKind,
  binding: AuthSessionPenBinding | undefined,
): string | undefined => {
  if (subject === PEN_CLIENT_SUBJECT) {
    if (kind !== "person" && kind !== "proxied_person")
      return "A pen-client session is a person or proxied_person session.";
    if (binding === undefined || !binding.signPub.startsWith(PEN_CLIENT_SIGN_PUB_PREFIX))
      return "A pen-client session needs a Pen client binding.";
    return undefined;
  }
  if ((subject === PEN_PROXY_SUBJECT) !== (kind === "proxied_person"))
    return "Only pen-proxy sessions are proxied_person.";
  if (kind === "proxied_person" && binding === undefined)
    return "A proxied_person session needs a Pen binding.";
  if (binding !== undefined && binding.signPub.startsWith(PEN_CLIENT_SIGN_PUB_PREFIX))
    return "Only pen-client sessions hold a Pen client binding.";
  if (binding !== undefined && kind === "person") return "A person session has no Pen binding.";
  if (binding !== undefined && kind === "outside_client" && subject !== MCP_CLIENT_SUBJECT)
    return "A Pen-bound outside_client session is an mcp-client session.";
  return undefined;
};

type IssueInput =
  | {
      readonly principalKind?: SessionPrincipalKind;
      readonly penBinding?: AuthSessionPenBinding;
      readonly ttl?: Duration.Duration;
    }
  | undefined;

/** The kind a new session is issued as; an invalid shape is refused. */
export const issuePrincipalKind = (
  subject: string,
  input: IssueInput,
  sessionId: AuthSessionId,
) => {
  const kind = input?.principalKind ?? defaultPrincipalKind(subject);
  const refusal = issueShapeRefusal(subject, kind, input?.penBinding);
  return refusal === undefined
    ? Effect.succeed(kind)
    : Effect.fail(new SessionCredentialIssueError({ sessionId, cause: refusal }));
};

/** The requested lifetime, which a Pen-bound session holds for at most PEN_SESSION_MAX_TTL. */
export const issueTtlMs = (input: IssueInput, fallback: Duration.Duration) => {
  const requested = Duration.toMillis(input?.ttl ?? fallback);
  return input?.penBinding === undefined
    ? requested
    : Math.min(requested, Duration.toMillis(PEN_SESSION_MAX_TTL));
};

/** The reusable dev credential is a person's own and never Pen-bound. */
export const refuseBoundDevCredential = (session: {
  readonly sessionId: AuthSessionId;
  readonly penBinding?: AuthSessionPenBinding;
}) =>
  session.penBinding === undefined
    ? Effect.void
    : Effect.fail(
        new SessionBindingRefusedError({ sessionId: session.sessionId, reason: "wrong_listener" }),
      );

/**
 * The one binding check every verifier ends in (mesh link design §6). A Pen-bound session passes
 * only on a live Pen connection whose proven peer matches every binding field; an unbound session
 * passes only on the main listener. Anything else, including a missing context, fails.
 */
export const admitBinding = (
  session: { readonly sessionId: string; readonly penBinding?: AuthSessionPenBinding },
  connection: ConnectionContext | undefined,
): Effect.Effect<void, SessionBindingRefusedError> => {
  const reason = bindingRefusal(session.penBinding, connection);
  return reason === undefined
    ? Effect.void
    : Effect.fail(new SessionBindingRefusedError({ sessionId: session.sessionId, reason }));
};

const bindingRefusal = (
  binding: AuthSessionPenBinding | undefined,
  connection: ConnectionContext | undefined,
): SessionBindingRefusedError["reason"] | undefined => {
  if (connection === undefined) return "no_connection";
  if (binding === undefined) return connection.kind === "main" ? undefined : "wrong_listener";
  if (binding.signPub.startsWith(PEN_CLIENT_SIGN_PUB_PREFIX)) {
    if (connection.kind !== "pen-client") return "wrong_listener";
    if (!connection.alive()) return "connection_closed";
    const client = connection.client;
    return client.meshId === binding.meshId &&
      client.self === binding.nodeId &&
      `${PEN_CLIENT_SIGN_PUB_PREFIX}${client.clientId}` === binding.signPub &&
      client.noisePub === binding.noisePub
      ? undefined
      : "peer_mismatch";
  }
  if (connection.kind !== "pen") return "wrong_listener";
  if (!connection.alive()) return "connection_closed";
  const peer = connection.peer;
  return peer.meshId === binding.meshId &&
    peer.nodeId === binding.nodeId &&
    peer.signPub === binding.signPub &&
    peer.noisePub === binding.noisePub
    ? undefined
    : "peer_mismatch";
};
