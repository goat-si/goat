import {
  AuthOrchestrationReadScope,
  type AuthEnvironmentScope,
  type AuthSessionId,
} from "@goat/contracts";
import type * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import type * as Scope from "effect/Scope";
import { type HttpClientError, HttpClientRequest, type HttpClientResponse } from "effect/http";

import type * as SessionStore from "../auth/SessionStore.ts";
import { PEN_ENROLL_PROXIED_HEADER } from "../pen/PenHttp.ts";

const MAX_TRACKED_PEN_ENROLLMENTS_PER_SESSION = 64;

export interface PenEnrollmentUpstream {
  readonly httpBaseUrl: string;
  readonly token: string;
}

export interface PenEnrollmentTrackerDeps<OpenError> {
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

/**
 * Tracks phone Pen enrollments performed through HubProxy so revoking (or expiring)
 * the enrolling Hub session automatically deletes the enrolled device on each node.
 */
export function makePenEnrollmentTracker<OpenError>(deps: PenEnrollmentTrackerDeps<OpenError>) {
  const penEnrollments = new Map<AuthSessionId, Map<string, ReadonlyArray<AuthEnvironmentScope>>>();
  const penSessionWatchers = new Map<AuthSessionId, Fiber.Fiber<void>>();

  const cleanupNode = Effect.fn("HubProxySessions.cleanupTrackedPenEnrollmentsForNode")(function* (
    nodeId: string,
  ) {
    const prefix = `${nodeId}\u0000`;
    for (const [hubSessionId, devices] of penEnrollments) {
      for (const key of devices.keys()) {
        if (key.startsWith(prefix)) {
          devices.delete(key);
        }
      }
      if (devices.size === 0) {
        penEnrollments.delete(hubSessionId);
        const watcher = penSessionWatchers.get(hubSessionId);
        if (watcher !== undefined) {
          penSessionWatchers.delete(hubSessionId);
          yield* Fiber.interrupt(watcher);
        }
      }
    }
  });

  const revokePenClientOnNode = Effect.fn("HubProxySessions.revokePenClientOnNode")(
    function* (nodeId: string, deviceId: string, scopes: ReadonlyArray<AuthEnvironmentScope>) {
      const requestedScopes = scopes.length > 0 ? scopes : [AuthOrchestrationReadScope];
      const sendDelete = (upstream: PenEnrollmentUpstream) =>
        deps
          .sendScoped(
            HttpClientRequest.delete(
              new URL(
                `api/pen/clients/${encodeURIComponent(deviceId)}`,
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
          );

      const exact = yield* deps.peekForScopes(nodeId, requestedScopes);
      const cached = Option.isSome(exact)
        ? exact
        : yield* deps.peek(nodeId, AuthOrchestrationReadScope);
      const upstream = Option.isSome(cached)
        ? cached.value
        : yield* deps.open(nodeId, requestedScopes);
      const status = yield* sendDelete(upstream);
      if (status === 401) {
        yield* deps.invalidate(nodeId, upstream.token);
        const refreshed = yield* deps.open(nodeId, requestedScopes);
        yield* sendDelete(refreshed);
      }
    },
    (effect) => Effect.ignore(effect),
  );

  const track = Effect.fn("HubProxySessions.trackPenEnrollment")(function* (input: {
    readonly hubSessionId: AuthSessionId;
    readonly nodeId: string;
    readonly deviceId: string;
    readonly scopes?: ReadonlyArray<AuthEnvironmentScope>;
  }) {
    if (Option.isNone(deps.sessionStore)) return;
    const key = `${input.nodeId}\u0000${input.deviceId}`;
    const scopes =
      input.scopes !== undefined && input.scopes.length > 0
        ? [...input.scopes]
        : [AuthOrchestrationReadScope];

    // If another hub session previously tracked this exact (nodeId, deviceId), transfer ownership.
    for (const [otherSessionId, devices] of penEnrollments) {
      if (otherSessionId === input.hubSessionId) continue;
      if (devices.delete(key) && devices.size === 0) {
        penEnrollments.delete(otherSessionId);
        const otherWatcher = penSessionWatchers.get(otherSessionId);
        if (otherWatcher !== undefined) {
          penSessionWatchers.delete(otherSessionId);
          yield* Fiber.interrupt(otherWatcher);
        }
      }
    }

    let devices = penEnrollments.get(input.hubSessionId);
    if (devices === undefined) {
      devices = new Map();
      penEnrollments.set(input.hubSessionId, devices);
    }
    if (!devices.has(key) && devices.size >= MAX_TRACKED_PEN_ENROLLMENTS_PER_SESSION) {
      const oldest = devices.keys().next().value;
      if (oldest !== undefined) devices.delete(oldest);
    }
    devices.set(key, scopes);

    if (penSessionWatchers.has(input.hubSessionId)) return;

    const store = deps.sessionStore.value;
    const watcher = yield* Effect.gen(function* () {
      yield* store.awaitInvalidation(input.hubSessionId).pipe(Effect.ignore);
      const tracked = penEnrollments.get(input.hubSessionId);
      penEnrollments.delete(input.hubSessionId);
      penSessionWatchers.delete(input.hubSessionId);
      if (tracked === undefined || tracked.size === 0) return;
      yield* Effect.forEach(
        [...tracked.entries()],
        ([entryKey, entryScopes]) => {
          const sep = entryKey.indexOf("\u0000");
          if (sep < 0) return Effect.void;
          const entryNodeId = entryKey.slice(0, sep);
          const entryDeviceId = entryKey.slice(sep + 1);
          return revokePenClientOnNode(entryNodeId, entryDeviceId, entryScopes);
        },
        { concurrency: 4, discard: true },
      );
    }).pipe(Effect.forkIn(deps.layerScope, { startImmediately: true }));
    if (penEnrollments.has(input.hubSessionId)) {
      penSessionWatchers.set(input.hubSessionId, watcher);
    }
  });

  return { track, cleanupNode };
}
