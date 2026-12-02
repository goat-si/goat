import { AuthEnvironmentScope, AuthOrchestrationReadScope, AuthSessionId } from "@goat/contracts";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";
import { type HttpClientError, HttpClientRequest, type HttpClientResponse } from "effect/http";

import type * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import type * as SessionStore from "../auth/SessionStore.ts";
import { PEN_ENROLL_PROXIED_HEADER } from "../pen/PenHttp.ts";

export const PEN_ENROLLMENTS_SECRET_NAME = "hub-proxy-pen-enrollments-v1";
const MAX_TRACKED_PEN_ENROLLMENTS_PER_SESSION = 64;
const REVOKE_BACKOFF_SECONDS = [2, 4, 8, 16, 30, 60] as const;
const MAX_CONCURRENT_REVOKES = 4;

const PersistedPenEnrollment = Schema.Struct({
  hubSessionId: AuthSessionId,
  nodeId: Schema.String,
  deviceId: Schema.String,
  scopes: Schema.Array(AuthEnvironmentScope),
  pendingRevoke: Schema.optionalKey(Schema.Boolean),
});
type PersistedPenEnrollment = typeof PersistedPenEnrollment.Type;
const PersistedPenEnrollments = Schema.Array(PersistedPenEnrollment);
const decodePersistedEnrollments = Schema.decodeUnknownEffect(
  Schema.fromJsonString(PersistedPenEnrollments),
);
const encodePersistedEnrollments = Schema.encodeEffect(
  Schema.fromJsonString(PersistedPenEnrollments),
);

export interface PenEnrollmentUpstream {
  readonly httpBaseUrl: string;
  readonly token: string;
}

export interface PenEnrollmentTrackerDeps<OpenError> {
  readonly secrets: ServerSecretStore.ServerSecretStore["Service"];
  readonly sessionStore: Option.Option<SessionStore.SessionStore["Service"]>;
  readonly layerScope: Scope.Scope;
  readonly upstreamTimeout: Duration.Input;
  readonly peekForScopes: (
    nodeId: string,
    scopes: ReadonlyArray<AuthEnvironmentScope>,
  ) => Effect.Effect<Option.Option<PenEnrollmentUpstream>>;
  readonly peek: (
    nodeId: string,
    requiredScope?: AuthEnvironmentScope,
  ) => Effect.Effect<Option.Option<PenEnrollmentUpstream>>;
  readonly open: (
    nodeId: string,
    scopes: ReadonlyArray<AuthEnvironmentScope>,
  ) => Effect.Effect<PenEnrollmentUpstream, OpenError>;
  readonly invalidate: (
    nodeId: string,
    token: string,
    unauthorized?: boolean,
  ) => Effect.Effect<void>;
  readonly sendScoped: (
    request: HttpClientRequest.HttpClientRequest,
  ) => Effect.Effect<
    HttpClientResponse.HttpClientResponse,
    HttpClientError.HttpClientError,
    Scope.Scope
  >;
}

interface TrackedRecord {
  readonly hubSessionId: AuthSessionId;
  readonly nodeId: string;
  readonly deviceId: string;
  readonly scopes: ReadonlyArray<AuthEnvironmentScope>;
  pendingRevoke: boolean;
  /** Outgoing credential captured in memory during node unenroll/re-enroll; never persisted. */
  overrideUpstream?: PenEnrollmentUpstream | undefined;
}

type RevokeAttemptOutcome = "done" | "retry";

const recordKey = (nodeId: string, deviceId: string) => `${nodeId}\u0000${deviceId}`;

const classifyOpenError = (error: unknown): "permanent" | "transient" => {
  const reason =
    typeof error === "object" && error !== null && "reason" in error
      ? (error as { readonly reason?: unknown }).reason
      : undefined;
  if (reason === "not_found" || reason === "enrollment_required" || reason === "refused") {
    return "permanent";
  }
  return "transient";
};

/**
 * Durably tracks phone Pen enrollments performed through HubProxy so revoking (or expiring)
 * the enrolling Hub session, or unenrolling/cleaning up the node, reliably deletes the
 * enrolled device on each node across Hub restarts and transient node outages.
 */
export const makePenEnrollmentTracker = Effect.fn("HubProxySessions.makePenEnrollmentTracker")(
  function* <OpenError>(deps: PenEnrollmentTrackerDeps<OpenError>) {
    const records = new Map<string, TrackedRecord>();
    const sessionWatchers = new Map<AuthSessionId, Fiber.Fiber<void>>();
    const revokeFibers = new Map<string, Fiber.Fiber<void>>();
    const persistLock = yield* Semaphore.make(1);
    const revokeConcurrency = yield* Semaphore.make(MAX_CONCURRENT_REVOKES);

    const hasActiveRecordsForSession = (hubSessionId: AuthSessionId) => {
      for (const record of records.values()) {
        if (!record.pendingRevoke && record.hubSessionId === hubSessionId) {
          return true;
        }
      }
      return false;
    };

    const persist = persistLock.withPermits(1)(
      Effect.suspend(() => {
        const snapshot: Array<PersistedPenEnrollment> = [];
        for (const record of records.values()) {
          snapshot.push({
            hubSessionId: record.hubSessionId,
            nodeId: record.nodeId,
            deviceId: record.deviceId,
            scopes: [...record.scopes],
            ...(record.pendingRevoke ? { pendingRevoke: true } : {}),
          });
        }
        if (snapshot.length === 0) {
          return deps.secrets
            .remove(PEN_ENROLLMENTS_SECRET_NAME)
            .pipe(
              Effect.catch((error) =>
                Effect.logWarning("Failed to clear persisted Pen enrollments.", { error }),
              ),
            );
        }
        return encodePersistedEnrollments(snapshot).pipe(
          Effect.flatMap((json) =>
            deps.secrets.set(PEN_ENROLLMENTS_SECRET_NAME, new TextEncoder().encode(json)),
          ),
          Effect.catch((error) =>
            Effect.logWarning("Failed to persist Pen enrollments.", { error }),
          ),
        );
      }),
    );

    const classifyHttpStatus = (
      record: TrackedRecord,
      status: number,
    ): Effect.Effect<RevokeAttemptOutcome> => {
      if (status === 200 || status === 204 || status === 404) {
        return Effect.succeed("done");
      }
      if (status === 403) {
        return Effect.logWarning(
          "Node refused Pen client revocation with 403; dropping tracked record because upstream session rotated or lacks ownership.",
          { nodeId: record.nodeId, deviceId: record.deviceId },
        ).pipe(Effect.as("done"));
      }
      if (status === 408 || status === 429 || status >= 500) {
        return Effect.succeed("retry");
      }
      if (status >= 400 && status < 500) {
        return Effect.logWarning(
          "Node rejected Pen client revocation with client error; dropping tracked record.",
          { nodeId: record.nodeId, deviceId: record.deviceId, status },
        ).pipe(Effect.as("done"));
      }
      return Effect.succeed("retry");
    };

    const resolveUpstream = Effect.fn("HubProxySessions.resolvePenRevokeUpstream")(function* (
      record: TrackedRecord,
      requestedScopes: ReadonlyArray<AuthEnvironmentScope>,
      skipCache: boolean,
    ) {
      if (!skipCache && record.overrideUpstream !== undefined) {
        return {
          ok: true as const,
          upstream: record.overrideUpstream,
          fromOverride: true,
        };
      }
      if (!skipCache) {
        const exact = yield* deps.peekForScopes(record.nodeId, requestedScopes);
        const cached = Option.isSome(exact)
          ? exact
          : yield* deps.peek(record.nodeId, AuthOrchestrationReadScope);
        if (Option.isSome(cached)) {
          return { ok: true as const, upstream: cached.value, fromOverride: false };
        }
      }
      const opened = yield* Effect.result(deps.open(record.nodeId, requestedScopes));
      if (opened._tag === "Success") {
        return { ok: true as const, upstream: opened.success, fromOverride: false };
      }
      if (classifyOpenError(opened.failure) === "permanent") {
        yield* Effect.logWarning(
          "Dropping pending Pen client revocation because node cannot be reached permanently.",
          {
            nodeId: record.nodeId,
            deviceId: record.deviceId,
            error: opened.failure,
          },
        );
        return { ok: false as const, outcome: "done" as const };
      }
      return { ok: false as const, outcome: "retry" as const };
    });

    const attemptRevokeOnce = Effect.fn("HubProxySessions.revokePenClientOnNode")(function* (
      record: TrackedRecord,
    ) {
      const requestedScopes =
        record.scopes.length > 0 ? record.scopes : [AuthOrchestrationReadScope];
      const sendDelete = (upstream: PenEnrollmentUpstream) =>
        deps
          .sendScoped(
            HttpClientRequest.delete(
              new URL(
                `api/pen/clients/${encodeURIComponent(record.deviceId)}`,
                upstream.httpBaseUrl,
              ).toString(),
            ).pipe(
              HttpClientRequest.setHeaders({
                authorization: `Bearer ${upstream.token}`,
                [PEN_ENROLL_PROXIED_HEADER]: "1",
              }),
            ),
          )
          .pipe(
            Effect.flatMap((response) => response.text.pipe(Effect.as(response.status))),
            Effect.scoped,
            Effect.timeout(deps.upstreamTimeout),
            Effect.result,
          );

      const resolved = yield* resolveUpstream(record, requestedScopes, false);
      if (!resolved.ok) return resolved.outcome;

      const first = yield* sendDelete(resolved.upstream);
      if (first._tag === "Failure") {
        return "retry" as const;
      }
      if (first.success !== 401) {
        return yield* classifyHttpStatus(record, first.success);
      }

      if (resolved.fromOverride) {
        record.overrideUpstream = undefined;
      } else {
        yield* deps.invalidate(record.nodeId, resolved.upstream.token);
      }
      const refreshed = yield* resolveUpstream(record, requestedScopes, true);
      if (!refreshed.ok) return refreshed.outcome;

      const second = yield* sendDelete(refreshed.upstream);
      if (second._tag === "Failure") {
        return "retry" as const;
      }
      if (second.success === 401) {
        yield* deps.invalidate(record.nodeId, refreshed.upstream.token);
        return "retry" as const;
      }
      return yield* classifyHttpStatus(record, second.success);
    });

    const startRevokeLoop = Effect.fn("HubProxySessions.startPenRevokeLoop")(function* (
      record: TrackedRecord,
    ) {
      const key = recordKey(record.nodeId, record.deviceId);
      if (records.get(key) !== record || !record.pendingRevoke) return;
      if (revokeFibers.has(key)) return;

      let fiber: Fiber.Fiber<void> | undefined;
      let loopDone = false;
      fiber = yield* Effect.gen(function* () {
        let attempt = 0;
        while (true) {
          if (records.get(key) !== record || !record.pendingRevoke) {
            return;
          }
          const outcome: RevokeAttemptOutcome = yield* revokeConcurrency.withPermits(1)(
            attemptRevokeOnce(record),
          );
          if (outcome === "done") {
            if (records.get(key) === record && record.pendingRevoke) {
              records.delete(key);
              yield* persist;
            }
            return;
          }
          const delaySeconds =
            REVOKE_BACKOFF_SECONDS[Math.min(attempt, REVOKE_BACKOFF_SECONDS.length - 1)] ?? 60;
          attempt += 1;
          yield* Effect.sleep(Duration.seconds(delaySeconds));
        }
      }).pipe(
        Effect.ensuring(
          Effect.sync(() => {
            loopDone = true;
            if (fiber !== undefined && revokeFibers.get(key) === fiber) {
              revokeFibers.delete(key);
            }
          }),
        ),
        Effect.forkIn(deps.layerScope, { startImmediately: true }),
      );
      if (!loopDone && records.get(key) === record && record.pendingRevoke) {
        revokeFibers.set(key, fiber);
      }
    });

    const ensureSessionWatcher = Effect.fn("HubProxySessions.ensurePenSessionWatcher")(function* (
      hubSessionId: AuthSessionId,
    ) {
      if (Option.isNone(deps.sessionStore)) return;
      if (sessionWatchers.has(hubSessionId)) return;
      if (!hasActiveRecordsForSession(hubSessionId)) return;

      const store = deps.sessionStore.value;
      let watcherDone = false;
      const watcher = yield* Effect.gen(function* () {
        yield* store.awaitInvalidation(hubSessionId).pipe(Effect.ignore);
        watcherDone = true;
        sessionWatchers.delete(hubSessionId);
        const affected: Array<TrackedRecord> = [];
        for (const record of records.values()) {
          if (record.hubSessionId === hubSessionId && !record.pendingRevoke) {
            record.pendingRevoke = true;
            affected.push(record);
          }
        }
        if (affected.length === 0) return;
        yield* persist;
        for (const record of affected) {
          yield* startRevokeLoop(record);
        }
      }).pipe(Effect.forkIn(deps.layerScope, { startImmediately: true }));
      if (!watcherDone && hasActiveRecordsForSession(hubSessionId)) {
        sessionWatchers.set(hubSessionId, watcher);
      }
    });

    const cleanupNode = Effect.fn("HubProxySessions.cleanupTrackedPenEnrollmentsForNode")(
      function* (nodeId: string, overrideUpstream?: PenEnrollmentUpstream) {
        const affected: Array<TrackedRecord> = [];
        const affectedSessions = new Set<AuthSessionId>();
        let mutated = false;
        for (const record of records.values()) {
          if (record.nodeId !== nodeId) continue;
          if (overrideUpstream !== undefined) {
            record.overrideUpstream = overrideUpstream;
          }
          if (!record.pendingRevoke) {
            record.pendingRevoke = true;
            mutated = true;
            affectedSessions.add(record.hubSessionId);
            affected.push(record);
          } else if (!revokeFibers.has(recordKey(record.nodeId, record.deviceId))) {
            affected.push(record);
          }
        }
        if (!mutated && affected.length === 0) return;

        for (const hubSessionId of affectedSessions) {
          if (!hasActiveRecordsForSession(hubSessionId)) {
            const watcher = sessionWatchers.get(hubSessionId);
            if (watcher !== undefined) {
              sessionWatchers.delete(hubSessionId);
              yield* Fiber.interrupt(watcher);
            }
          }
        }

        if (mutated) {
          yield* persist;
        }

        for (const record of affected) {
          yield* startRevokeLoop(record);
        }
      },
    );

    const track = Effect.fn("HubProxySessions.trackPenEnrollment")(function* (input: {
      readonly hubSessionId: AuthSessionId;
      readonly nodeId: string;
      readonly deviceId: string;
      readonly scopes?: ReadonlyArray<AuthEnvironmentScope>;
    }) {
      if (Option.isNone(deps.sessionStore)) return;
      const key = recordKey(input.nodeId, input.deviceId);
      const scopes =
        input.scopes !== undefined && input.scopes.length > 0
          ? [...input.scopes]
          : [AuthOrchestrationReadScope];

      let previousOwnerSessionId: AuthSessionId | undefined;
      const existing = records.get(key);
      if (existing !== undefined) {
        if (existing.pendingRevoke) {
          const runningRevoke = revokeFibers.get(key);
          if (runningRevoke !== undefined) {
            revokeFibers.delete(key);
            yield* Fiber.interrupt(runningRevoke);
          }
        } else if (existing.hubSessionId !== input.hubSessionId) {
          previousOwnerSessionId = existing.hubSessionId;
        }
      }

      const alreadyActiveForSameSession =
        existing !== undefined &&
        !existing.pendingRevoke &&
        existing.hubSessionId === input.hubSessionId;

      const evicted: Array<TrackedRecord> = [];
      if (!alreadyActiveForSameSession) {
        const activeForSession: Array<TrackedRecord> = [];
        for (const record of records.values()) {
          if (!record.pendingRevoke && record.hubSessionId === input.hubSessionId) {
            activeForSession.push(record);
          }
        }
        const overflow = activeForSession.length - (MAX_TRACKED_PEN_ENROLLMENTS_PER_SESSION - 1);
        for (let i = 0; i < overflow; i += 1) {
          const oldest = activeForSession[i];
          if (oldest !== undefined) {
            oldest.pendingRevoke = true;
            evicted.push(oldest);
          }
        }
      }

      records.delete(key);
      records.set(key, {
        hubSessionId: input.hubSessionId,
        nodeId: input.nodeId,
        deviceId: input.deviceId,
        scopes,
        pendingRevoke: false,
      });

      if (
        previousOwnerSessionId !== undefined &&
        !hasActiveRecordsForSession(previousOwnerSessionId)
      ) {
        const otherWatcher = sessionWatchers.get(previousOwnerSessionId);
        if (otherWatcher !== undefined) {
          sessionWatchers.delete(previousOwnerSessionId);
          yield* Fiber.interrupt(otherWatcher);
        }
      }

      yield* persist;

      for (const record of evicted) {
        yield* startRevokeLoop(record);
      }

      yield* ensureSessionWatcher(input.hubSessionId);
    });

    // Startup replay: reload persisted records, resume pending revocations, and re-arm session watchers.
    if (Option.isSome(deps.sessionStore)) {
      const stored = yield* deps.secrets.get(PEN_ENROLLMENTS_SECRET_NAME).pipe(
        Effect.catch((error) =>
          Effect.logWarning("Failed to read persisted Pen enrollments on startup.", {
            error,
          }).pipe(Effect.as(Option.none<Uint8Array>())),
        ),
      );
      if (Option.isSome(stored)) {
        const decoded = yield* decodePersistedEnrollments(
          new TextDecoder().decode(stored.value),
        ).pipe(
          Effect.asSome,
          Effect.catch((error) =>
            Effect.logWarning("Failed to decode persisted Pen enrollments on startup.", {
              error,
            }).pipe(Effect.as(Option.none<ReadonlyArray<PersistedPenEnrollment>>())),
          ),
        );
        if (Option.isSome(decoded)) {
          const pendingOnStartup: Array<TrackedRecord> = [];
          const activeSessionsOnStartup = new Set<AuthSessionId>();
          for (const item of decoded.value) {
            const key = recordKey(item.nodeId, item.deviceId);
            const record: TrackedRecord = {
              hubSessionId: item.hubSessionId,
              nodeId: item.nodeId,
              deviceId: item.deviceId,
              scopes: item.scopes.length > 0 ? [...item.scopes] : [AuthOrchestrationReadScope],
              pendingRevoke: item.pendingRevoke === true,
            };
            records.set(key, record);
          }
          for (const record of records.values()) {
            if (record.pendingRevoke) {
              pendingOnStartup.push(record);
            } else {
              activeSessionsOnStartup.add(record.hubSessionId);
            }
          }
          for (const record of pendingOnStartup) {
            yield* startRevokeLoop(record);
          }
          for (const hubSessionId of activeSessionsOnStartup) {
            yield* ensureSessionWatcher(hubSessionId);
          }
        }
      }
    }

    return { track, cleanupNode };
  },
);
