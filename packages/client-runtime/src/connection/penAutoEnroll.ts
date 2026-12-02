import type { EnvironmentId, ServerConfig, ServerPenClientEndpoint } from "@goat/contracts";
import { toBase64Url } from "@goat/pen-protocol/client/bytes";
import { generateX25519 } from "@goat/pen-protocol/client/crypto";
import { normalizeRelayOrigin } from "@goat/pen-protocol/client/pairing";
import type { Random } from "@goat/pen-protocol/client/runtime";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { HttpClient, HttpClientRequest } from "effect/http";

import { environmentEndpointUrl } from "../environment/endpoint.ts";
import * as ClientCapabilities from "../platform/capabilities.ts";
import { ManagedRelayDpopSigner } from "../relay/managedRelay.ts";
import { buildEnvironmentAuthHeaders } from "../state/environmentHttpAuth.ts";
import {
  PenConnectionCredential,
  PenConnectionProfile,
  PenConnectionRegistration,
  type ConnectionCatalogEntry,
} from "./catalog.ts";
import { ConnectionCredentialStore } from "./credentialStore.ts";
import { PenConnectionTarget, penClientConnectionId, type PreparedConnection } from "./model.ts";
import { PenTransportRegistry, defaultPenRandom } from "./penTransport.ts";
import { EnvironmentRegistry } from "./registry.ts";
import { connectionRoutes } from "./routes.ts";
import { EnvironmentSupervisor } from "./supervisor.ts";

const EnrollResponseSchema = Schema.Struct({
  deviceId: Schema.String,
});
const decodeEnrollResponse = Schema.decodeUnknownEffect(EnrollResponseSchema);

const LOOPBACK_WS_RELAY = /^ws:\/\/(?:127\.0\.0\.1|localhost|\[::1\])(?::[0-9]{1,5})?$/iu;

function normalizeEndpointRelays(relays: ReadonlyArray<string>): ReadonlyArray<string> {
  const out: Array<string> = [];
  for (const relay of relays) {
    const trimmed = relay.trim().replace(/\/+$/u, "");
    const normalized =
      normalizeRelayOrigin(trimmed) ?? (LOOPBACK_WS_RELAY.test(trimmed) ? trimmed : null);
    if (normalized !== null && !out.includes(normalized)) {
      out.push(normalized);
    }
  }
  return out;
}

export function penEndpointMatchesEntry(
  entry: ConnectionCatalogEntry,
  endpoint: ServerPenClientEndpoint,
): boolean {
  const connectionId = penClientConnectionId(endpoint.nodeId);
  const normalizedRelays = normalizeEndpointRelays(endpoint.relays);
  return connectionRoutes(entry).some((route) => {
    if (route.target._tag !== "PenConnectionTarget" || route.target.connectionId !== connectionId) {
      return false;
    }
    const profile = Option.getOrNull(route.profile);
    return (
      profile?._tag === "PenConnectionProfile" &&
      profile.nodeId === endpoint.nodeId &&
      profile.serverNoisePub === endpoint.serverNoisePub &&
      profile.relays.length === normalizedRelays.length &&
      profile.relays.every((relay, index) => relay === normalizedRelays[index])
    );
  });
}

export function penAutoEnrollAttemptKey(
  environmentId: EnvironmentId,
  endpoint: ServerPenClientEndpoint,
): string {
  return JSON.stringify([
    environmentId,
    endpoint.nodeId,
    endpoint.serverNoisePub,
    normalizeEndpointRelays(endpoint.relays),
  ]);
}

export const enrollEnvironmentOverPen = Effect.fn("PenAutoEnroll.enrollEnvironment")(
  function* (input: {
    readonly environmentId: EnvironmentId;
    readonly entry: ConnectionCatalogEntry;
    readonly prepared: PreparedConnection;
    readonly endpoint: ServerPenClientEndpoint;
    readonly random?: Random;
    readonly forceReenroll?: boolean;
  }) {
    const registry = yield* EnvironmentRegistry;
    const credentials = yield* ConnectionCredentialStore;
    const httpClient = yield* HttpClient.HttpClient;
    const presentation = yield* ClientCapabilities.ClientPresentation;
    const signer = yield* Effect.serviceOption(ManagedRelayDpopSigner);
    const penTransport = yield* Effect.serviceOption(PenTransportRegistry);

    const normalizedRelays = normalizeEndpointRelays(input.endpoint.relays);
    if (normalizedRelays.length === 0) return false;
    if (!input.forceReenroll && penEndpointMatchesEntry(input.entry, input.endpoint)) return false;

    const connectionId = penClientConnectionId(input.endpoint.nodeId);
    const existingCredential = yield* credentials
      .get(connectionId)
      .pipe(Effect.orElseSucceed(() => Option.none()));

    let clientSecretKey: string;
    let clientPublicKey: string;
    if (
      Option.isSome(existingCredential) &&
      existingCredential.value._tag === "PenConnectionCredential"
    ) {
      clientSecretKey = existingCredential.value.clientSecretKey;
      clientPublicKey = existingCredential.value.clientPublicKey;
    } else {
      const keypair = generateX25519(input.random ?? defaultPenRandom);
      clientSecretKey = toBase64Url(keypair.privateKey);
      clientPublicKey = toBase64Url(keypair.publicKey);
    }

    const enrollUrl = environmentEndpointUrl(input.prepared.httpBaseUrl, "/api/pen/clients/enroll");
    const authHeaders = yield* buildEnvironmentAuthHeaders(
      input.prepared.httpAuthorization,
      "POST",
      enrollUrl,
      signer,
    );
    const clientLabel = presentation.metadata?.label ?? "GOAT Mobile";
    const request = HttpClientRequest.post(enrollUrl).pipe(
      HttpClientRequest.setHeaders({
        ...authHeaders,
        "content-type": "application/json",
      }),
      HttpClientRequest.bodyJsonUnsafe({
        noisePub: clientPublicKey,
        label: clientLabel,
      }),
    );

    const response = yield* httpClient.execute(request);
    if (response.status !== 200) {
      return false;
    }
    const decoded = yield* response.json.pipe(Effect.flatMap(decodeEnrollResponse));
    const label = input.entry.target.label;

    const registration = new PenConnectionRegistration({
      target: new PenConnectionTarget({
        environmentId: input.environmentId,
        label,
        connectionId,
      }),
      profile: new PenConnectionProfile({
        connectionId,
        environmentId: input.environmentId,
        label,
        nodeId: input.endpoint.nodeId,
        serverNoisePub: input.endpoint.serverNoisePub,
        relays: [...normalizedRelays],
        deviceId: decoded.deviceId,
      }),
      credential: new PenConnectionCredential({
        clientSecretKey,
        clientPublicKey,
        deviceId: decoded.deviceId,
      }),
    });

    // `registry.register` closes the active supervisor scope before updating `entries`, which
    // triggers `watchPenAutoEnroll`'s `switchMap` to cancel the active config stream. Keep the
    // registration commit uninterruptible so it cannot cancel itself mid-commit, and clear any
    // prior auth refusal before `entries` updates and the new supervisor starts.
    return yield* Effect.uninterruptible(
      Effect.sync(() => {
        if (Option.isSome(penTransport)) {
          penTransport.value.clearAuthRefused(input.endpoint.nodeId);
        }
      }).pipe(Effect.andThen(registry.register(registration))),
    );
  },
);

const PEN_AUTO_ENROLL_RETRY_COOLDOWN_MS = 60_000;

export const watchPenAutoEnroll = Effect.gen(function* () {
  const registry = yield* EnvironmentRegistry;
  const penTransport = yield* Effect.serviceOption(PenTransportRegistry);
  const watchers = new Map<EnvironmentId, Fiber.Fiber<void>>();
  const succeeded = new Set<string>();
  const retryAfterMs = new Map<string, number>();

  const handleConfig = Effect.fn("PenAutoEnroll.handleConfig")(function* (
    environmentId: EnvironmentId,
    prepared: PreparedConnection,
    refusedRouteIds: ReadonlyArray<string>,
    config: ServerConfig,
  ) {
    const endpoint = config.penClientEndpoint;
    if (endpoint === undefined) return;
    const entries = yield* SubscriptionRef.get(registry.entries);
    const entry = entries.get(environmentId);
    if (entry === undefined || !entry.enabled) return;
    const penRouteId = penClientConnectionId(endpoint.nodeId);
    const penRefused =
      prepared.target._tag !== "PenConnectionTarget" &&
      (refusedRouteIds.includes(penRouteId) ||
        (Option.isSome(penTransport) && penTransport.value.isAuthRefused(endpoint.nodeId)));
    if (!penRefused && penEndpointMatchesEntry(entry, endpoint)) return;
    const key = penAutoEnrollAttemptKey(environmentId, endpoint);
    if (penRefused) {
      succeeded.delete(key);
    } else if (succeeded.has(key)) {
      return;
    }
    const now = yield* Clock.currentTimeMillis;
    const retryAfter = retryAfterMs.get(key);
    if (retryAfter !== undefined && now < retryAfter) return;
    const enrolled = yield* enrollEnvironmentOverPen({
      environmentId,
      entry,
      prepared,
      endpoint,
      forceReenroll: penRefused,
    }).pipe(
      Effect.catch((error) =>
        Effect.logDebug("Pen client auto-enrollment skipped.", {
          environmentId,
          nodeId: endpoint.nodeId,
          error,
        }).pipe(Effect.as(false)),
      ),
    );
    if (enrolled) {
      succeeded.add(key);
      if (penRefused) {
        retryAfterMs.set(key, (yield* Clock.currentTimeMillis) + PEN_AUTO_ENROLL_RETRY_COOLDOWN_MS);
      } else {
        retryAfterMs.delete(key);
      }
    } else {
      retryAfterMs.set(key, (yield* Clock.currentTimeMillis) + PEN_AUTO_ENROLL_RETRY_COOLDOWN_MS);
    }
  });

  const watchEnvironment = (environmentId: EnvironmentId) =>
    registry
      .followStream(
        environmentId,
        Stream.unwrap(
          Effect.gen(function* () {
            const supervisor = yield* EnvironmentSupervisor;
            return Stream.merge(
              SubscriptionRef.changes(supervisor.session),
              SubscriptionRef.changes(supervisor.state),
            ).pipe(
              Stream.mapEffect(() =>
                Effect.gen(function* () {
                  const state = yield* SubscriptionRef.get(supervisor.state);
                  if (state.phase !== "connected") return Option.none();
                  const session = yield* SubscriptionRef.get(supervisor.session);
                  return Option.map(session, (value) => ({
                    session: value,
                    refusedRouteIds: state.refusedRouteIds,
                  }));
                }),
              ),
              Stream.changesWith((left, right) => {
                const l = Option.getOrNull(left);
                const r = Option.getOrNull(right);
                return (
                  l === r ||
                  (l !== null &&
                    r !== null &&
                    l.session === r.session &&
                    l.refusedRouteIds === r.refusedRouteIds)
                );
              }),
              Stream.switchMap((current) => {
                if (Option.isNone(current)) return Stream.empty;
                const { session, refusedRouteIds } = current.value;
                return Stream.unwrap(
                  Effect.gen(function* () {
                    const prepared = yield* SubscriptionRef.get(supervisor.prepared);
                    if (Option.isNone(prepared)) return Stream.empty;
                    return Stream.fromEffect(session.initialConfig).pipe(
                      Stream.merge(
                        session.subscribeServerConfig().pipe(
                          Stream.filter((event) => event.type === "snapshot"),
                          Stream.map((event) => event.config),
                          Stream.catch(() => Stream.empty),
                        ),
                      ),
                      Stream.changesWith((left, right) => left === right),
                      Stream.mapEffect((config) =>
                        handleConfig(environmentId, prepared.value, refusedRouteIds, config),
                      ),
                      Stream.catch(() => Stream.empty),
                    );
                  }),
                );
              }),
            );
          }),
        ),
      )
      .pipe(Stream.runDrain);

  const syncWatchers = Effect.fn("PenAutoEnroll.syncWatchers")(function* (
    entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>,
  ) {
    for (const [environmentId, watcher] of watchers) {
      if (entries.get(environmentId)?.enabled === true) continue;
      yield* Fiber.interrupt(watcher);
      watchers.delete(environmentId);
    }
    for (const [environmentId, entry] of entries) {
      if (!entry.enabled || watchers.has(environmentId)) continue;
      watchers.set(environmentId, yield* watchEnvironment(environmentId).pipe(Effect.forkScoped));
    }
  });

  yield* syncWatchers(yield* SubscriptionRef.get(registry.entries));
  yield* SubscriptionRef.changes(registry.entries).pipe(Stream.runForEach(syncWatchers));
});
