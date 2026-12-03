import { expect, it } from "@effect/vitest";
import { AuthOrchestrationReadScope, AuthSessionId } from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as TestClock from "effect/testing/TestClock";
import type { HttpClientRequest, HttpClientResponse } from "effect/http";

import type * as SessionStore from "../auth/SessionStore.ts";
import { PEN_ENROLL_PROXIED_HEADER } from "../pen/PenHttp.ts";
import { HubProxyError } from "./HubProxySessions.ts";
import {
  makePenEnrollmentTracker,
  PEN_ENROLLMENTS_SECRET_NAME,
  type PenEnrollmentUpstream,
} from "./penEnrollmentTracker.ts";
import { makeSecrets } from "./testFixtures.ts";

interface DeleteAttempt {
  readonly url: string;
  readonly authorization: string | undefined;
  readonly proxied: string | undefined;
}

const fakeResponse = (status: number): HttpClientResponse.HttpClientResponse =>
  ({
    status,
    text: Effect.succeed(""),
  }) as unknown as HttpClientResponse.HttpClientResponse;

const readPersisted = (values: Map<string, Uint8Array>) => {
  const raw = values.get(PEN_ENROLLMENTS_SECRET_NAME);
  if (raw === undefined) return undefined;
  return JSON.parse(new TextDecoder().decode(raw)) as Array<{
    hubSessionId: string;
    nodeId: string;
    deviceId: string;
    scopes: Array<string>;
    pendingRevoke?: boolean;
  }>;
};

const makeMockSessionStore = (latches: Map<AuthSessionId, Deferred.Deferred<void>>) =>
  ({
    awaitInvalidation: (sessionId: AuthSessionId) => {
      const latch = latches.get(sessionId);
      return latch === undefined ? Effect.void : Deferred.await(latch);
    },
  }) as unknown as SessionStore.SessionStore["Service"];

it.effect(
  "retries transient DELETE failures with 2s -> 4s backoff and removes the persisted record only after confirmation",
  () =>
    Effect.gen(function* () {
      const layerScope = yield* Effect.scope;
      const secrets = makeSecrets();
      const secretRemoved = yield* Queue.unbounded<void>();
      const trackedSecrets = {
        ...secrets.service,
        remove: (name: string) =>
          secrets.service
            .remove(name)
            .pipe(
              Effect.tap(() =>
                name === PEN_ENROLLMENTS_SECRET_NAME
                  ? Queue.offer(secretRemoved, undefined)
                  : Effect.void,
              ),
            ),
      };

      const hubSessionId = AuthSessionId.make("hub-sess-retry");
      const sessionLatch = yield* Deferred.make<void>();
      const sessionStore = makeMockSessionStore(new Map([[hubSessionId, sessionLatch]]));
      const deleteAttempts = yield* Queue.unbounded<DeleteAttempt>();
      const statuses = [503, 503, 200];

      const upstream: PenEnrollmentUpstream = {
        httpBaseUrl: "http://node-1.local/",
        token: "node-token-1",
      };

      const tracker = yield* makePenEnrollmentTracker<HubProxyError>({
        secrets: trackedSecrets,
        sessionStore: Option.some(sessionStore),
        layerScope,
        upstreamTimeout: Duration.seconds(20),
        peekForScopes: () => Effect.succeedSome(upstream),
        peek: () => Effect.succeedSome(upstream),
        open: () => Effect.succeed(upstream),
        invalidate: () => Effect.void,
        sendScoped: (request: HttpClientRequest.HttpClientRequest) =>
          Effect.gen(function* () {
            const status = statuses.shift() ?? 200;
            yield* Queue.offer(deleteAttempts, {
              url: request.url,
              authorization: request.headers.authorization,
              proxied: request.headers[PEN_ENROLL_PROXIED_HEADER],
            });
            return fakeResponse(status);
          }),
      });

      yield* tracker.track({
        hubSessionId,
        nodeId: "node-1",
        deviceId: "dev-retry-1",
        scopes: [AuthOrchestrationReadScope],
      });

      expect(readPersisted(secrets.values)).toEqual([
        {
          hubSessionId,
          nodeId: "node-1",
          deviceId: "dev-retry-1",
          scopes: [AuthOrchestrationReadScope],
        },
      ]);

      // Invalidate Hub session -> first DELETE fails with 503, record stays persisted as pendingRevoke.
      yield* Deferred.succeed(sessionLatch, undefined);
      const first = yield* Queue.take(deleteAttempts);
      expect(first).toEqual({
        url: "http://node-1.local/api/pen/clients/dev-retry-1",
        authorization: "Bearer node-token-1",
        proxied: "1",
      });
      expect(readPersisted(secrets.values)).toEqual([
        {
          hubSessionId,
          nodeId: "node-1",
          deviceId: "dev-retry-1",
          scopes: [AuthOrchestrationReadScope],
          pendingRevoke: true,
        },
      ]);

      // 1s is still within the initial 2s backoff.
      yield* TestClock.adjust("1 second");
      expect(yield* Queue.size(deleteAttempts)).toBe(0);

      // At 2s, second attempt runs and returns 503; record remains persisted.
      yield* TestClock.adjust("1 second");
      expect((yield* Queue.take(deleteAttempts)).url).toBe(
        "http://node-1.local/api/pen/clients/dev-retry-1",
      );
      expect(readPersisted(secrets.values)).toHaveLength(1);

      // 3s is still within the 4s backoff.
      yield* TestClock.adjust("3 seconds");
      expect(yield* Queue.size(deleteAttempts)).toBe(0);

      // At 4s, third attempt runs and returns 200 -> record is removed from ServerSecretStore.
      yield* TestClock.adjust("1 second");
      expect((yield* Queue.take(deleteAttempts)).url).toBe(
        "http://node-1.local/api/pen/clients/dev-retry-1",
      );
      yield* Queue.take(secretRemoved);
      expect(readPersisted(secrets.values)).toBeUndefined();
    }).pipe(Effect.scoped),
);

it.effect("replays pendingRevoke records and sessions revoked during downtime on startup", () =>
  Effect.gen(function* () {
    const layerScope = yield* Effect.scope;
    const secrets = makeSecrets();
    const secretRemoved = yield* Queue.unbounded<void>();
    const trackedSecrets = {
      ...secrets.service,
      remove: (name: string) =>
        secrets.service
          .remove(name)
          .pipe(
            Effect.tap(() =>
              name === PEN_ENROLLMENTS_SECRET_NAME
                ? Queue.offer(secretRemoved, undefined)
                : Effect.void,
            ),
          ),
    };

    const pendingSession = AuthSessionId.make("hub-sess-pending");
    const downtimeRevokedSession = AuthSessionId.make("hub-sess-downtime-revoked");

    // Pre-populate persisted state from before a Hub crash/restart.
    yield* secrets.service.set(
      PEN_ENROLLMENTS_SECRET_NAME,
      new TextEncoder().encode(
        JSON.stringify([
          {
            hubSessionId: pendingSession,
            nodeId: "node-1",
            deviceId: "dev-pending",
            scopes: [AuthOrchestrationReadScope],
            pendingRevoke: true,
          },
          {
            hubSessionId: downtimeRevokedSession,
            nodeId: "node-1",
            deviceId: "dev-downtime",
            scopes: [AuthOrchestrationReadScope],
          },
        ]),
      ),
    );

    // Neither session is in latches -> awaitInvalidation resolves immediately (revoked/missing during downtime).
    const sessionStore = makeMockSessionStore(new Map());
    const deleteAttempts = yield* Queue.unbounded<DeleteAttempt>();
    const upstream: PenEnrollmentUpstream = {
      httpBaseUrl: "http://node-1.local/",
      token: "node-token-restart",
    };

    yield* makePenEnrollmentTracker<HubProxyError>({
      secrets: trackedSecrets,
      sessionStore: Option.some(sessionStore),
      layerScope,
      upstreamTimeout: Duration.seconds(20),
      peekForScopes: () => Effect.succeedNone,
      peek: () => Effect.succeedNone,
      open: () => Effect.succeed(upstream),
      invalidate: () => Effect.void,
      sendScoped: (request: HttpClientRequest.HttpClientRequest) =>
        Queue.offer(deleteAttempts, {
          url: request.url,
          authorization: request.headers.authorization,
          proxied: request.headers[PEN_ENROLL_PROXIED_HEADER],
        }).pipe(Effect.as(fakeResponse(200))),
    });

    const first = yield* Queue.take(deleteAttempts);
    const second = yield* Queue.take(deleteAttempts);
    expect([first.url, second.url].sort()).toEqual([
      "http://node-1.local/api/pen/clients/dev-downtime",
      "http://node-1.local/api/pen/clients/dev-pending",
    ]);
    yield* Queue.take(secretRemoved);
    expect(readPersisted(secrets.values)).toBeUndefined();
  }).pipe(Effect.scoped),
);

it.effect(
  "evicting the oldest enrollment at the 64-per-session cap triggers durable DELETE instead of dropping silently",
  () =>
    Effect.gen(function* () {
      const layerScope = yield* Effect.scope;
      const secrets = makeSecrets();
      const hubSessionId = AuthSessionId.make("hub-sess-cap");
      const sessionLatch = yield* Deferred.make<void>();
      const sessionStore = makeMockSessionStore(new Map([[hubSessionId, sessionLatch]]));
      const deleteAttempts = yield* Queue.unbounded<DeleteAttempt>();
      const evictedCleared = yield* Deferred.make<void>();
      const trackedSecrets = {
        ...secrets.service,
        set: (name: string, value: Uint8Array) =>
          secrets.service.set(name, value).pipe(
            Effect.tap(() => {
              if (name !== PEN_ENROLLMENTS_SECRET_NAME) return Effect.void;
              const list = readPersisted(secrets.values);
              if (
                list !== undefined &&
                list.length === 64 &&
                list.some((item) => item.deviceId === "dev-64") &&
                !list.some((item) => item.deviceId === "dev-0")
              ) {
                return Deferred.succeed(evictedCleared, undefined).pipe(Effect.asVoid);
              }
              return Effect.void;
            }),
          ),
      };

      const upstream: PenEnrollmentUpstream = {
        httpBaseUrl: "http://node-cap.local/",
        token: "node-token-cap",
      };

      const tracker = yield* makePenEnrollmentTracker<HubProxyError>({
        secrets: trackedSecrets,
        sessionStore: Option.some(sessionStore),
        layerScope,
        upstreamTimeout: Duration.seconds(20),
        peekForScopes: () => Effect.succeedSome(upstream),
        peek: () => Effect.succeedSome(upstream),
        open: () => Effect.succeed(upstream),
        invalidate: () => Effect.void,
        sendScoped: (request: HttpClientRequest.HttpClientRequest) =>
          Queue.offer(deleteAttempts, {
            url: request.url,
            authorization: request.headers.authorization,
            proxied: request.headers[PEN_ENROLL_PROXIED_HEADER],
          }).pipe(Effect.as(fakeResponse(200))),
      });

      for (let i = 0; i < 64; i += 1) {
        yield* tracker.track({
          hubSessionId,
          nodeId: "node-cap",
          deviceId: `dev-${i}`,
          scopes: [AuthOrchestrationReadScope],
        });
      }
      expect(yield* Queue.size(deleteAttempts)).toBe(0);

      // 65th enrollment evicts dev-0 and sends DELETE for it.
      yield* tracker.track({
        hubSessionId,
        nodeId: "node-cap",
        deviceId: "dev-64",
        scopes: [AuthOrchestrationReadScope],
      });

      const evictedDelete = yield* Queue.take(deleteAttempts);
      expect(evictedDelete.url).toBe("http://node-cap.local/api/pen/clients/dev-0");
      yield* Deferred.await(evictedCleared);
      const persisted = readPersisted(secrets.values);
      expect(persisted).toHaveLength(64);
      expect(persisted?.some((item) => item.deviceId === "dev-0")).toBe(false);
      expect(persisted?.some((item) => item.deviceId === "dev-64")).toBe(true);
    }).pipe(Effect.scoped),
);

it.effect(
  "cleanupNode sends DELETE using outgoing upstream and drops permanently on 403 or not_found",
  () =>
    Effect.gen(function* () {
      const layerScope = yield* Effect.scope;
      const secrets = makeSecrets();
      const secretRemoved = yield* Queue.unbounded<void>();
      const trackedSecrets = {
        ...secrets.service,
        remove: (name: string) =>
          secrets.service
            .remove(name)
            .pipe(
              Effect.tap(() =>
                name === PEN_ENROLLMENTS_SECRET_NAME
                  ? Queue.offer(secretRemoved, undefined)
                  : Effect.void,
              ),
            ),
      };

      const hubSessionId = AuthSessionId.make("hub-sess-cleanup");
      const sessionLatch = yield* Deferred.make<void>();
      const sessionStore = makeMockSessionStore(new Map([[hubSessionId, sessionLatch]]));
      const deleteAttempts = yield* Queue.unbounded<DeleteAttempt>();

      const tracker = yield* makePenEnrollmentTracker<HubProxyError>({
        secrets: trackedSecrets,
        sessionStore: Option.some(sessionStore),
        layerScope,
        upstreamTimeout: Duration.seconds(20),
        peekForScopes: () => Effect.succeedNone,
        peek: () => Effect.succeedNone,
        open: (nodeId) =>
          Effect.fail(
            new HubProxyError({
              reason: nodeId === "node-gone" ? "not_found" : "enrollment_required",
              message: "unavailable",
            }),
          ),
        invalidate: () => Effect.void,
        sendScoped: (request: HttpClientRequest.HttpClientRequest) =>
          Queue.offer(deleteAttempts, {
            url: request.url,
            authorization: request.headers.authorization,
            proxied: request.headers[PEN_ENROLL_PROXIED_HEADER],
          }).pipe(Effect.as(fakeResponse(request.url.endsWith("/dev-403") ? 403 : 200))),
      });

      yield* tracker.track({
        hubSessionId,
        nodeId: "node-unenroll",
        deviceId: "dev-403",
        scopes: [AuthOrchestrationReadScope],
      });
      yield* tracker.track({
        hubSessionId,
        nodeId: "node-gone",
        deviceId: "dev-gone",
        scopes: [AuthOrchestrationReadScope],
      });

      // Unenroll passes the outgoing credential even after secrets.remove; 403 logs & drops cleanly.
      yield* tracker.cleanupNode("node-unenroll", {
        httpBaseUrl: "http://node-unenroll.local/",
        token: "outgoing-linked-token",
      });
      const attempt = yield* Queue.take(deleteAttempts);
      expect(attempt).toEqual({
        url: "http://node-unenroll.local/api/pen/clients/dev-403",
        authorization: "Bearer outgoing-linked-token",
        proxied: "1",
      });

      // Cleanup of a permanently removed node drops cleanly on open -> not_found.
      yield* tracker.cleanupNode("node-gone");
      yield* Queue.take(secretRemoved);
      expect(readPersisted(secrets.values)).toBeUndefined();
    }).pipe(Effect.scoped),
);
