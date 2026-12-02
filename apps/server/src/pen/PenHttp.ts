import {
  AuthOrchestrationReadScope,
  AuthSettingsWriteScope,
  AuthStandardClientScopes,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";

import {
  connectionOf,
  type PenClientConnection,
  type PenConnection,
} from "../auth/connectionContext.ts";
import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import { MCP_CLIENT_SUBJECT } from "../auth/mcpClientSubject.ts";
import { PEN_CLIENT_SUBJECT } from "../auth/sessionBinding.ts";
import * as SessionStore from "../auth/SessionStore.ts";
import { canResolveHumanStep, sessionResolver } from "../handoffs/HumanStepAuthority.ts";
import { PenEnablement } from "./PenEnablement.ts";
import { type PenPhoneError, PenPhoneRuntime } from "./PenPhoneRuntime.ts";
import {
  admitPenClientRequest,
  admitPenPairingRequest,
  admitPenRequest,
  bearerOf,
  type PenClientRouteGrant,
  type PenRouteGrant,
} from "./penRoutes.ts";
import { PEN_SESSION_LIMITS, PenSessions } from "./PenSessions.ts";

const empty = (status: number) =>
  HttpServerResponse.empty({ status, headers: { connection: "close" } });

const noStoreJson = (body: unknown, status = 200) =>
  HttpServerResponse.jsonUnsafe(body, { status, headers: { "cache-control": "no-store" } });

const isUpgrade = (headers: HttpServerRequest.HttpServerRequest["headers"]) =>
  typeof headers["upgrade"] === "string" && headers["upgrade"].toLowerCase() === "websocket";

const grantAdmits = (grant: PenRouteGrant, session: SessionStore.VerifiedSession) => {
  if (session.penBinding === undefined) return false;
  if (grant.scope !== undefined && !session.scopes.includes(grant.scope)) return false;
  return grant.credential === "agent"
    ? session.subject === MCP_CLIENT_SUBJECT && session.principalKind === "outside_client"
    : grant.credential === "proxy" && session.principalKind === "proxied_person";
};

/** Optional narrowing headers sent by HubProxy when forwarding phone enrollment. Can only narrow, never widen. */
export const PEN_ENROLL_SCOPES_HEADER = "x-goat-pen-enroll-scopes";
export const PEN_ENROLL_PROXIED_HEADER = "x-goat-pen-enroll-proxied";

const clientGrantAdmits = (grant: PenClientRouteGrant, session: SessionStore.VerifiedSession) => {
  if (session.penBinding === undefined) return false;
  if (session.subject !== PEN_CLIENT_SUBJECT) return false;
  if (session.principalKind !== "person" && session.principalKind !== "proxied_person")
    return false;
  if (grant.scope !== undefined && !session.scopes.includes(grant.scope)) return false;
  return grant.credential === "client";
};

/** The received header lines of a Node request; a request without them cannot carry a duplicate. */
const rawHeadersOf = (request: HttpServerRequest.HttpServerRequest): ReadonlyArray<string> => {
  const source: unknown = request.source;
  const raw =
    typeof source === "object" && source !== null
      ? (source as { readonly rawHeaders?: unknown }).rawHeaders
      : undefined;
  return Array.isArray(raw)
    ? raw.filter((value): value is string => typeof value === "string")
    : [];
};

const admitPen = Effect.fn("PenHttp.admitPen")(function* (
  sessions: SessionStore.SessionStore["Service"],
  request: HttpServerRequest.HttpServerRequest,
  connection: PenConnection,
) {
  const admission = admitPenRequest({
    method: request.method,
    url: request.url,
    upgrade: isUpgrade(request.headers),
    headers: request.headers,
    rawHeaders: rawHeadersOf(request),
  });
  if (admission.kind === "refuse") return Option.some(empty(admission.status));
  if (admission.grants.every((grant) => grant.credential === "none")) return Option.none();
  const session = yield* sessions
    .verify(bearerOf(request.headers["authorization"]) ?? "", connection)
    .pipe(Effect.option);
  if (Option.isNone(session)) return Option.some(empty(401));
  return admission.grants.some((grant) => grantAdmits(grant, session.value))
    ? Option.none()
    : Option.some(empty(404));
});

const admitPenClient = Effect.fn("PenHttp.admitPenClient")(function* (
  sessions: SessionStore.SessionStore["Service"],
  request: HttpServerRequest.HttpServerRequest,
  connection: PenClientConnection,
) {
  const admission = admitPenClientRequest({
    method: request.method,
    url: request.url,
    upgrade: isUpgrade(request.headers),
    headers: request.headers,
    rawHeaders: rawHeadersOf(request),
  });
  if (admission.kind === "refuse") return Option.some(empty(admission.status));
  if (admission.grants.every((grant) => grant.credential === "none")) return Option.none();
  const session = yield* sessions
    .verify(bearerOf(request.headers["authorization"]) ?? "", connection)
    .pipe(Effect.option);
  if (Option.isNone(session)) return Option.some(empty(401));
  return admission.grants.some((grant) => clientGrantAdmits(grant, session.value))
    ? Option.none()
    : Option.some(empty(404));
});

const admitPenPairing = (request: HttpServerRequest.HttpServerRequest) => {
  const admission = admitPenPairingRequest({
    method: request.method,
    url: request.url,
    upgrade: isUpgrade(request.headers),
    headers: request.headers,
    rawHeaders: rawHeadersOf(request),
  });
  return admission.kind === "refuse" ? Option.some(empty(admission.status)) : Option.none();
};

/**
 * The credential half of the Pen route table (mesh link design §5), before routing for every
 * request. A request the main listener accepted passes untouched. One with no connection context,
 * or a member Pen request while the build keeps Pen closed, is 404. A Pen request needs a table
 * row and, on a credentialed row, a live session of that row's kind bound to this connection.
 */
export const layerPenRouteGate = Layer.unwrap(
  Effect.gen(function* () {
    const enablement = yield* PenEnablement;
    const sessions = yield* SessionStore.SessionStore;
    return HttpRouter.middleware(
      (httpEffect) =>
        Effect.gen(function* () {
          const request = yield* HttpServerRequest.HttpServerRequest;
          const connection = connectionOf(request);
          if (connection?.kind === "main") return yield* httpEffect;
          if (connection === undefined) return empty(404);
          if (connection.kind === "pen") {
            if (!enablement.enabled) return empty(404);
            const refused = yield* admitPen(sessions, request, connection);
            return Option.isSome(refused) ? refused.value : yield* httpEffect;
          }
          if (connection.kind === "pen-client") {
            const refused = yield* admitPenClient(sessions, request, connection);
            return Option.isSome(refused) ? refused.value : yield* httpEffect;
          }
          const refused = admitPenPairing(request);
          return Option.isSome(refused) ? refused.value : yield* httpEffect;
        }),
      { global: true },
    );
  }),
);

const readBody = (request: HttpServerRequest.HttpServerRequest) =>
  request.stream.pipe(
    Stream.runFoldEffect(
      () => new Uint8Array(0),
      (bytes, chunk) =>
        bytes.length + chunk.length > PEN_SESSION_LIMITS.bodyBytes
          ? Effect.fail("too-large" as const)
          : Effect.succeed(Buffer.concat([bytes, chunk])),
    ),
    Effect.map((bytes) => new TextDecoder("utf-8", { fatal: true }).decode(bytes)),
  );

const readBoundedBody = Effect.fn("PenHttp.readBoundedBody")(function* (
  request: HttpServerRequest.HttpServerRequest,
) {
  const declared = Number(request.headers["content-length"] ?? 0);
  if (!(declared <= PEN_SESSION_LIMITS.bodyBytes)) return Option.none<string>();
  return yield* readBody(request).pipe(Effect.option);
});

const phoneErrorResponse = (error: PenPhoneError) => {
  switch (error.code) {
    case "invalid_request":
      return noStoreJson({ code: error.code, message: error.message }, 400);
    case "forbidden":
      return noStoreJson({ code: error.code, message: error.message }, 403);
    case "not_found":
      return noStoreJson({ code: error.code, message: error.message }, 404);
    case "conflict":
    case "clients_full":
      return noStoreJson({ code: error.code, message: error.message }, 409);
    case "unavailable":
      return noStoreJson({ code: error.code, message: error.message }, 503);
  }
};

const EnrollBody = Schema.Struct({
  noisePub: Schema.String,
  label: Schema.optionalKey(Schema.String),
  replacesDeviceId: Schema.optionalKey(Schema.String),
});
const decodeEnrollBody = Schema.decodeUnknownEffect(Schema.fromJsonString(EnrollBody));

const ApprovePairBody = Schema.Struct({
  inviteId: Schema.String,
  sas: Schema.String,
});
const decodeApprovePairBody = Schema.decodeUnknownEffect(Schema.fromJsonString(ApprovePairBody));

const DeclinePairBody = Schema.Struct({
  inviteId: Schema.String,
});
const decodeDeclinePairBody = Schema.decodeUnknownEffect(Schema.fromJsonString(DeclinePairBody));

const SubmitPairBody = Schema.Struct({
  name: Schema.optionalKey(Schema.String),
  label: Schema.optionalKey(Schema.String),
  platform: Schema.optionalKey(Schema.String),
  appVersion: Schema.optionalKey(Schema.String),
});
const decodeSubmitPairBody = Schema.decodeUnknownEffect(Schema.fromJsonString(SubmitPairBody));

const authenticateMainRequest = Effect.fn("PenHttp.authenticateMainRequest")(function* (
  auth: EnvironmentAuth.EnvironmentAuth["Service"],
  request: HttpServerRequest.HttpServerRequest,
) {
  return yield* auth.authenticateHttpRequest(request).pipe(
    Effect.map((session) => ({ ok: true as const, session })),
    Effect.catch((error) => {
      if (EnvironmentAuth.isServerAuthCredentialError(error)) {
        return Effect.succeed({
          ok: false as const,
          response: noStoreJson(
            {
              code: "auth_invalid",
              reason: EnvironmentAuth.serverAuthCredentialReason(error),
            },
            401,
          ),
        });
      }
      return Effect.succeed({
        ok: false as const,
        response: noStoreJson({ code: "internal_error", message: "Authentication failed." }, 500),
      });
    }),
  );
});

/** POST /api/pen/session: a member session issued for the connection's proven member. */
export const layerPenSessionRoute = Layer.unwrap(
  Effect.gen(function* () {
    const penSessions = yield* PenSessions;
    return HttpRouter.add(
      "POST",
      "/api/pen/session",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        const connection = connectionOf(request);
        if (connection?.kind !== "pen") return empty(404);
        const body = yield* readBoundedBody(request);
        if (Option.isNone(body)) return empty(413);
        return yield* penSessions.issue(connection, body.value).pipe(
          Effect.map((issued) =>
            HttpServerResponse.jsonUnsafe(
              {
                token: issued.token,
                expiresAt: DateTime.formatIso(issued.expiresAt),
                scopes: issued.scopes,
                kind: issued.kind,
              },
              { headers: { "cache-control": "no-store" } },
            ),
          ),
          Effect.catchTags({
            PenSessionRefusal: (refusal) =>
              Effect.succeed(
                HttpServerResponse.jsonUnsafe(
                  { code: refusal.code, message: refusal.message },
                  {
                    status: refusal.code === "refused" ? 400 : 503,
                    headers: {
                      "cache-control": "no-store",
                      ...(refusal.code === "overloaded" ? { "retry-after": "5" } : {}),
                    },
                  },
                ),
              ),
          }),
        );
      }),
    );
  }),
);

/** Pen v1.3 phone client enrollment, session issuance, and QR pairing routes. */
export const layerPenPhoneRoutes = Layer.unwrap(
  Effect.gen(function* () {
    const phone = yield* PenPhoneRuntime;
    const auth = yield* EnvironmentAuth.EnvironmentAuth;

    const enrollRoute = HttpRouter.add(
      "POST",
      "/api/pen/clients/enroll",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        if (connectionOf(request)?.kind !== "main") return empty(404);
        const authed = yield* authenticateMainRequest(auth, request);
        if (!authed.ok) return authed.response;
        if (
          authed.session.principalKind !== "person" &&
          authed.session.principalKind !== "proxied_person"
        ) {
          return noStoreJson(
            {
              code: "forbidden",
              message: "Only a person or proxied_person session can enroll a phone client.",
            },
            403,
          );
        }
        if (!authed.session.scopes.includes(AuthOrchestrationReadScope)) {
          return noStoreJson(
            { code: "insufficient_scope", requiredScope: AuthOrchestrationReadScope },
            403,
          );
        }
        const standardScopes = authed.session.scopes.filter((scope) =>
          (AuthStandardClientScopes as ReadonlyArray<string>).includes(scope),
        );
        const narrowHeader = request.headers[PEN_ENROLL_SCOPES_HEADER];
        const narrowed =
          typeof narrowHeader === "string"
            ? new Set(
                narrowHeader
                  .split(/\s+/u)
                  .map((scope) => scope.trim())
                  .filter((scope) => scope.length > 0),
              )
            : undefined;
        const grantedScopes =
          narrowed === undefined
            ? standardScopes
            : standardScopes.filter((scope) => narrowed.has(scope));
        if (grantedScopes.length === 0 || !grantedScopes.includes(AuthOrchestrationReadScope)) {
          return noStoreJson(
            { code: "insufficient_scope", requiredScope: AuthOrchestrationReadScope },
            403,
          );
        }
        const isProxied =
          authed.session.principalKind === "proxied_person" ||
          authed.session.subject === "hub-proxy" ||
          request.headers[PEN_ENROLL_PROXIED_HEADER] === "1";
        const principalKind = isProxied ? ("proxied_person" as const) : ("person" as const);
        const canReplace =
          principalKind === "person" && authed.session.scopes.includes(AuthSettingsWriteScope);
        const raw = yield* readBoundedBody(request);
        if (Option.isNone(raw)) return empty(413);
        const parsed = yield* decodeEnrollBody(raw.value).pipe(Effect.option);
        if (Option.isNone(parsed)) {
          return noStoreJson(
            { code: "invalid_request", message: "Invalid enrollment request body." },
            400,
          );
        }
        if (parsed.value.replacesDeviceId !== undefined && !canReplace) {
          return noStoreJson(
            {
              code: "forbidden",
              message:
                "Replacing an enrolled phone client requires a person session with settings:write.",
            },
            403,
          );
        }
        return yield* phone
          .enrollClient({
            ...parsed.value,
            scopes: grantedScopes,
            principalKind,
            enrolledBySessionId: authed.session.sessionId,
            canReplace,
          })
          .pipe(
            Effect.map((result) => noStoreJson(result)),
            Effect.catchTags({
              PenPhoneError: (error) => Effect.succeed(phoneErrorResponse(error)),
            }),
          );
      }),
    );

    const listClientsRoute = HttpRouter.add(
      "GET",
      "/api/pen/clients",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        if (connectionOf(request)?.kind !== "main") return empty(404);
        const authed = yield* authenticateMainRequest(auth, request);
        if (!authed.ok) return authed.response;
        if (!canResolveHumanStep(sessionResolver(authed.session), "person_only")) {
          return noStoreJson(
            { code: "forbidden", message: "Only a person session can list phone clients." },
            403,
          );
        }
        const clients = yield* phone.listClients();
        return noStoreJson({ clients });
      }),
    );

    const revokeClientRoute = HttpRouter.add(
      "DELETE",
      "/api/pen/clients/:deviceId",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        if (connectionOf(request)?.kind !== "main") return empty(404);
        const authed = yield* authenticateMainRequest(auth, request);
        if (!authed.ok) return authed.response;
        const isDirectAdmin =
          canResolveHumanStep(sessionResolver(authed.session), "person_only") &&
          authed.session.subject !== "hub-proxy" &&
          request.headers[PEN_ENROLL_PROXIED_HEADER] !== "1" &&
          authed.session.scopes.includes(AuthSettingsWriteScope);
        const isAllowedSelfRevoker =
          authed.session.principalKind === "person" ||
          authed.session.principalKind === "proxied_person" ||
          authed.session.subject === "hub-proxy";
        if (!isDirectAdmin && !isAllowedSelfRevoker) {
          return noStoreJson(
            {
              code: "forbidden",
              message: "Only a person or hub-proxy session can revoke phone clients.",
            },
            403,
          );
        }
        const params = yield* HttpRouter.params;
        const deviceId = params.deviceId?.trim() ?? "";
        if (deviceId.length === 0) {
          return noStoreJson({ code: "not_found", message: "Phone client not found." }, 404);
        }
        return yield* phone
          .revokeClientForCaller(deviceId, {
            canRevokeAny: isDirectAdmin,
            sessionId: authed.session.sessionId,
          })
          .pipe(
            Effect.map((revoked) =>
              revoked
                ? noStoreJson({ revoked: true }, 200)
                : noStoreJson({ code: "not_found", message: "Phone client not found." }, 404),
            ),
            Effect.catchTags({
              PenPhoneError: (error) => Effect.succeed(phoneErrorResponse(error)),
            }),
          );
      }),
    );

    const pairInviteRoute = HttpRouter.add(
      "POST",
      "/api/pen/pair/invite",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        if (connectionOf(request)?.kind !== "main") return empty(404);
        const authed = yield* authenticateMainRequest(auth, request);
        if (!authed.ok) return authed.response;
        if (!canResolveHumanStep(sessionResolver(authed.session), "person_only")) {
          return noStoreJson(
            { code: "forbidden", message: "Only a person session can mint a pairing invite." },
            403,
          );
        }
        return yield* phone.mintPairInvite().pipe(
          Effect.map((result) => noStoreJson(result)),
          Effect.catchTags({ PenPhoneError: (error) => Effect.succeed(phoneErrorResponse(error)) }),
        );
      }),
    );

    const pairApproveRoute = HttpRouter.add(
      "POST",
      "/api/pen/pair/approve",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        if (connectionOf(request)?.kind !== "main") return empty(404);
        const authed = yield* authenticateMainRequest(auth, request);
        if (!authed.ok) return authed.response;
        if (!canResolveHumanStep(sessionResolver(authed.session), "person_only")) {
          return noStoreJson(
            { code: "forbidden", message: "Only a person session can approve pairing." },
            403,
          );
        }
        const raw = yield* readBoundedBody(request);
        if (Option.isNone(raw)) return empty(413);
        const parsed = yield* decodeApprovePairBody(raw.value).pipe(Effect.option);
        if (Option.isNone(parsed)) {
          return noStoreJson(
            { code: "invalid_request", message: "Invalid pair approval body." },
            400,
          );
        }
        const grantedScopes = authed.session.scopes.filter((scope) =>
          (AuthStandardClientScopes as ReadonlyArray<string>).includes(scope),
        );
        return yield* phone
          .approvePair({
            ...parsed.value,
            scopes: grantedScopes,
            canReplace: authed.session.scopes.includes(AuthSettingsWriteScope),
          })
          .pipe(
            Effect.map((result) => noStoreJson(result)),
            Effect.catchTags({
              PenPhoneError: (error) => Effect.succeed(phoneErrorResponse(error)),
            }),
          );
      }),
    );

    const pairDeclineRoute = HttpRouter.add(
      "POST",
      "/api/pen/pair/decline",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        if (connectionOf(request)?.kind !== "main") return empty(404);
        const authed = yield* authenticateMainRequest(auth, request);
        if (!authed.ok) return authed.response;
        if (!canResolveHumanStep(sessionResolver(authed.session), "person_only")) {
          return noStoreJson(
            { code: "forbidden", message: "Only a person session can decline pairing." },
            403,
          );
        }
        const raw = yield* readBoundedBody(request);
        if (Option.isNone(raw)) return empty(413);
        const parsed = yield* decodeDeclinePairBody(raw.value).pipe(Effect.option);
        if (Option.isNone(parsed)) {
          return noStoreJson(
            { code: "invalid_request", message: "Invalid pair decline body." },
            400,
          );
        }
        return yield* phone.declinePair(parsed.value).pipe(
          Effect.map((result) => noStoreJson(result)),
          Effect.catchTags({ PenPhoneError: (error) => Effect.succeed(phoneErrorResponse(error)) }),
        );
      }),
    );

    const clientSessionRoute = HttpRouter.add(
      "POST",
      "/api/pen/client/session",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        const connection = connectionOf(request);
        if (connection?.kind !== "pen-client") return empty(404);
        return yield* phone.issueClientSession(connection).pipe(
          Effect.map((issued) => noStoreJson(issued)),
          Effect.catchTags({
            PenPhoneError: (error) =>
              Effect.succeed(
                error.code === "forbidden"
                  ? HttpServerResponse.jsonUnsafe(
                      { code: error.code, message: error.message },
                      {
                        status: 403,
                        headers: { "cache-control": "no-store", connection: "close" },
                      },
                    )
                  : phoneErrorResponse(error),
              ),
          }),
        );
      }),
    );

    const pairSubmitRoute = HttpRouter.add(
      "POST",
      "/api/pen/pair",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        const connection = connectionOf(request);
        if (connection?.kind !== "pen-pairing") return empty(404);
        const raw = yield* readBoundedBody(request);
        if (Option.isNone(raw)) return empty(413);
        const parsed =
          raw.value.trim().length === 0
            ? Option.some({} as typeof SubmitPairBody.Type)
            : yield* decodeSubmitPairBody(raw.value).pipe(Effect.option);
        if (Option.isNone(parsed)) {
          return noStoreJson({ reason: "Invalid pairing request body." }, 409);
        }
        const outcome = yield* phone.submitPair(connection, {
          label: parsed.value.name ?? parsed.value.label ?? "Mobile",
        });
        return outcome.status === 202
          ? HttpServerResponse.empty({ status: 202, headers: { "cache-control": "no-store" } })
          : noStoreJson({ reason: outcome.reason }, 409);
      }),
    );

    const pairResultRoute = HttpRouter.add(
      "GET",
      "/api/pen/pair/result",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        const connection = connectionOf(request);
        if (connection?.kind !== "pen-pairing") return empty(404);
        const outcome = yield* phone.awaitPairResult(connection);
        if (outcome.status === 204) {
          return HttpServerResponse.empty({
            status: 204,
            headers: { "cache-control": "no-store" },
          });
        }
        if (outcome.status === 200) {
          return noStoreJson(
            {
              deviceId: outcome.deviceId,
              environmentId: outcome.environmentId,
              label: outcome.label,
            },
            200,
          );
        }
        return noStoreJson({ reason: outcome.reason }, 409);
      }),
    );

    return Layer.mergeAll(
      enrollRoute,
      listClientsRoute,
      revokeClientRoute,
      pairInviteRoute,
      pairApproveRoute,
      pairDeclineRoute,
      clientSessionRoute,
      pairSubmitRoute,
      pairResultRoute,
    );
  }),
);
