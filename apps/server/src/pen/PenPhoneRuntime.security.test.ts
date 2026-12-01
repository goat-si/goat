// @effect-diagnostics nodeBuiltinImport:off -- tests generate Pen keys and speak loopback delivery.
import * as NodeCrypto from "node:crypto";

import * as NodeCryptoLayer from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import { AuthStandardClientScopes } from "@goat/contracts";
import { base32 } from "@goat/pen-protocol/identity";
import { encodeKey32 } from "@goat/pen-protocol/service";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";

import { penClientConnection } from "../auth/connectionContext.testkit.ts";
import { dial, http, response } from "./penDaemon.testkit.ts";
import type { PlatformProbe } from "./penPlatformGate.ts";
import type * as PenPhoneRuntime from "./PenPhoneRuntime.ts";
import {
  callMain,
  MESH_ID,
  phoneHarness,
  proveClient,
  readyView,
  safeProbeFor,
  SELF_ID,
  SERVER_NOISE_PUB,
} from "./penPhoneRuntime.testkit.ts";

it.layer(Layer.mergeAll(NodeServices.layer, NodeCryptoLayer.layer))(
  "PenPhoneRuntime security, platform gate, revocation, and endpoint updates",
  (it) => {
    it.effect(
      "enforces privilege boundaries on enroll, refuses outside_client and unauthorized replacesDeviceId, caps at 8 clients (409 clients_full), and decodes legacy records safely",
      () =>
        Effect.gen(function* () {
          const legacyKey = encodeKey32(NodeCrypto.randomBytes(32));
          const legacyId = base32(
            NodeCrypto.createHash("sha256")
              .update(Buffer.from(legacyKey, "base64url"))
              .digest()
              .subarray(0, 16),
          );
          const legacyJson = JSON.stringify([
            {
              id: legacyId,
              noisePub: legacyKey,
              label: "Legacy Phone",
              createdAt: "2026-01-01T00:00:00.000Z",
            },
          ]);
          const h = yield* phoneHarness({ initialClientsJson: legacyJson });
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          // Legacy record defaults to ["orchestration:read"] + "proxied_person" (never escalates).
          const legacySessionRes = yield* proveClient(
            reg.port,
            reg.key,
            { id: legacyId, noisePub: legacyKey },
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(legacySessionRes.status).toBe(200);
          const legacyIssued = JSON.parse(legacySessionRes.body) as {
            token: string;
            scopes: Array<string>;
          };
          expect(legacyIssued.scopes).toEqual(["orchestration:read"]);
          const legacyVerified = yield* h.sessionStore.verify(
            legacyIssued.token,
            penClientConnection({
              meshId: MESH_ID,
              self: SELF_ID,
              clientId: legacyId,
              noisePub: legacyKey,
            }).context,
          );
          expect(legacyVerified.principalKind).toBe("proxied_person");

          // outside_client session is refused 403 on POST /api/pen/clients/enroll.
          const outsideSession = yield* h.sessionStore.issue({
            subject: "agent-thread-token",
            method: "bearer-access-token",
            scopes: ["orchestration:read", "settings:write"],
            principalKind: "outside_client",
          });
          const outsideKey = encodeKey32(NodeCrypto.randomBytes(32));
          const outsideRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${outsideSession.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: outsideKey, label: "Agent" }),
          );
          expect(outsideRes.status).toBe(403);

          // Read-only caller gets ONLY ["orchestration:read"] and cannot use replacesDeviceId.
          const readOnly = yield* h.auth.issueSession({ scopes: ["orchestration:read"] });
          const roKey = encodeKey32(NodeCrypto.randomBytes(32));
          const roReplaceRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${readOnly.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({
              noisePub: roKey,
              label: "RO Phone",
              replacesDeviceId: legacyId,
            }),
          );
          expect(roReplaceRes.status).toBe(403);

          const roEnrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${readOnly.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: roKey, label: "RO Phone" }),
          );
          expect(roEnrollRes.status).toBe(200);
          const roEnrolled = JSON.parse(roEnrollRes.body) as { deviceId: string };
          const roClientSession = yield* proveClient(
            reg.port,
            reg.key,
            { id: roEnrolled.deviceId, noisePub: roKey },
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(roClientSession.status).toBe(200);
          const roIssued = JSON.parse(roClientSession.body) as { scopes: Array<string> };
          expect(roIssued.scopes).toEqual(["orchestration:read"]);
          expect(roIssued.scopes).not.toContain("terminal:operate");
          expect(roIssued.scopes).not.toContain("filesystem:write");
          expect(roIssued.scopes).not.toContain("settings:write");

          // Full-scope person enrolls a higher-privileged phone; read-only caller cannot overwrite it.
          const adminSession = yield* h.auth.issueSession({
            scopes: [...AuthStandardClientScopes],
          });
          const adminKey = encodeKey32(NodeCrypto.randomBytes(32));
          const adminEnrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${adminSession.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: adminKey, label: "Admin Phone" }),
          );
          expect(adminEnrollRes.status).toBe(200);
          const overwriteAttempt = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${readOnly.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: adminKey, label: "Hijacked" }),
          );
          expect(overwriteAttempt.status).toBe(403);

          // Fill up to 8 total clients (currently 3: legacyId, roEnrolled, adminKey).
          for (let i = 0; i < 5; i += 1) {
            const extraKey = encodeKey32(NodeCrypto.randomBytes(32));
            const res = yield* callMain(
              h.mainPort,
              "POST",
              "/api/pen/clients/enroll",
              {
                authorization: `Bearer ${adminSession.token}`,
                "content-type": "application/json",
              },
              JSON.stringify({ noisePub: extraKey, label: `Phone ${i}` }),
            );
            expect(res.status).toBe(200);
          }
          expect(yield* h.phone.listClients()).toHaveLength(8);

          // 9th distinct key is refused with 409 (clients_full) without evicting existing phones.
          const ninthKey = encodeKey32(NodeCrypto.randomBytes(32));
          const ninthRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${adminSession.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: ninthKey, label: "9th Phone" }),
          );
          expect(ninthRes.status).toBe(409);
          expect(JSON.parse(ninthRes.body)).toMatchObject({ code: "clients_full" });
          expect(yield* h.phone.listClients()).toHaveLength(8);
          expect((yield* h.phone.listClients()).some((c) => c.id === legacyId)).toBe(true);

          // Person with settings:write CAN replace one of the 8 slots via replacesDeviceId.
          const replaceRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${adminSession.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({
              noisePub: ninthKey,
              label: "9th Phone Replaced",
              replacesDeviceId: legacyId,
            }),
          );
          expect(replaceRes.status).toBe(200);
          const clientsAfterReplace = yield* h.phone.listClients();
          expect(clientsAfterReplace).toHaveLength(8);
          expect(clientsAfterReplace.some((c) => c.id === legacyId)).toBe(false);
          expect(clientsAfterReplace.some((c) => c.noisePub === ninthKey)).toBe(true);
        }).pipe(Effect.scoped),
    );

    it.effect(
      "refuses to start when checkPenPlatform fails (Windows or world-writable paths) and tears down on unsafe accept",
      () =>
        Effect.gen(function* () {
          const winProbe: PlatformProbe = {
            ...safeProbeFor(),
            platform: "win32",
          };
          const winHarness = yield* phoneHarness({ probe: winProbe });
          yield* winHarness.pushView(readyView(1));
          yield* Queue.take(winHarness.stateChanges);
          expect(winHarness.registrations).toHaveLength(0);
          expect(yield* winHarness.phone.endpoint).toBeUndefined();

          const unsafeProbe = safeProbeFor({ safe: false });
          const unsafeHarness = yield* phoneHarness({ probe: unsafeProbe });
          yield* unsafeHarness.pushView(readyView(1));
          yield* Queue.take(unsafeHarness.stateChanges);
          expect(unsafeHarness.registrations).toHaveLength(0);
          expect(yield* unsafeHarness.phone.endpoint).toBeUndefined();

          const mutableState = { safe: true };
          const liveHarness = yield* phoneHarness({ probe: safeProbeFor(mutableState) });
          yield* liveHarness.pushView(readyView(1));
          yield* Queue.take(liveHarness.stateChanges);
          expect(liveHarness.registrations).toHaveLength(1);
          const reg = liveHarness.registrations[0]!;
          expect(yield* liveHarness.phone.endpoint).toBeDefined();

          mutableState.safe = false;
          const refusedConn = yield* dial(reg.port);
          yield* Deferred.await(refusedConn.closed);
          yield* Queue.take(liveHarness.stateChanges);
          expect(yield* liveHarness.phone.endpoint).toBeUndefined();
        }).pipe(Effect.scoped),
    );

    it.effect(
      "lists and revokes phone clients, syncing daemon clients, revoking live bearer sessions, and closing open sockets",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          const readOnly = yield* h.auth.issueSession({ scopes: ["orchestration:read"] });
          const admin = yield* h.auth.issueSession({ scopes: [...AuthStandardClientScopes] });
          const outside = yield* h.sessionStore.issue({
            subject: "agent-token",
            method: "bearer-access-token",
            scopes: [...AuthStandardClientScopes],
            principalKind: "outside_client",
          });

          const phoneKey = encodeKey32(NodeCrypto.randomBytes(32));
          const enrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${admin.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: phoneKey, label: "Pixel 9" }),
          );
          expect(enrollRes.status).toBe(200);
          const enrolled = JSON.parse(enrollRes.body) as { deviceId: string };

          expect(
            (yield* callMain(h.mainPort, "GET", "/api/pen/clients", {
              authorization: `Bearer ${outside.token}`,
            })).status,
          ).toBe(403);
          const listRes = yield* callMain(h.mainPort, "GET", "/api/pen/clients", {
            authorization: `Bearer ${readOnly.token}`,
          });
          expect(listRes.status).toBe(200);
          const listed = JSON.parse(listRes.body) as {
            clients: Array<PenPhoneRuntime.PenPhoneClientSummary>;
          };
          expect(listed.clients).toHaveLength(1);
          expect(listed.clients[0]).toMatchObject({
            id: enrolled.deviceId,
            noisePub: phoneKey,
            label: "Pixel 9",
            principalKind: "person",
          });

          const client = { id: enrolled.deviceId, noisePub: phoneKey };
          const sessionRes = yield* proveClient(
            reg.port,
            reg.key,
            client,
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(sessionRes.status).toBe(200);
          const issued = JSON.parse(sessionRes.body) as { token: string };

          const liveKeepAlive = yield* proveClient(
            reg.port,
            reg.key,
            client,
            http("GET", "/api/projects", {
              authorization: `Bearer ${issued.token}`,
              connection: "keep-alive",
            }),
          );
          const firstLine = yield* liveKeepAlive.line();
          expect(firstLine).toContain("200");
          expect(yield* Deferred.isDone(liveKeepAlive.closed)).toBe(false);

          expect(
            (yield* callMain(h.mainPort, "DELETE", `/api/pen/clients/${enrolled.deviceId}`, {
              authorization: `Bearer ${readOnly.token}`,
            })).status,
          ).toBe(403);
          expect(
            (yield* callMain(h.mainPort, "DELETE", "/api/pen/clients/nonexistent", {
              authorization: `Bearer ${admin.token}`,
            })).status,
          ).toBe(404);

          const revokeRes = yield* callMain(
            h.mainPort,
            "DELETE",
            `/api/pen/clients/${enrolled.deviceId}`,
            { authorization: `Bearer ${admin.token}` },
          );
          expect(revokeRes.status).toBe(200);
          expect(JSON.parse(revokeRes.body)).toEqual({ revoked: true });

          yield* Deferred.await(liveKeepAlive.closed);
          expect(reg.clientSyncs.at(-1)?.clients).toEqual([]);
          expect(yield* h.phone.listClients()).toEqual([]);
          const verifyAfterRevoke = yield* Effect.exit(
            h.sessionStore.verify(
              issued.token,
              penClientConnection({
                meshId: MESH_ID,
                self: SELF_ID,
                clientId: enrolled.deviceId,
                noisePub: phoneKey,
              }).context,
            ),
          );
          expect(Exit.isFailure(verifyAfterRevoke)).toBe(true);
        }).pipe(Effect.scoped),
    );

    it.effect(
      "emits endpoint updates on changes stream as Pen comes online, changes relays, and tears down",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          const observed = yield* Queue.unbounded<unknown>();
          yield* h.phone.changes.pipe(
            Stream.runForEach((endpoint) => Queue.offer(observed, endpoint).pipe(Effect.asVoid)),
            Effect.forkScoped,
          );
          expect(yield* Queue.take(observed)).toBeUndefined();

          yield* h.pushView(readyView(1, [{ url: "https://relay-1.example.com/", uplink: "up" }]));
          yield* Queue.take(h.stateChanges);
          expect(yield* Queue.take(observed)).toEqual({
            nodeId: SELF_ID,
            serverNoisePub: SERVER_NOISE_PUB,
            relays: ["wss://relay-1.example.com"],
          });

          yield* h.pushView(readyView(2, [{ url: "https://relay-2.example.com/", uplink: "up" }]));
          yield* Queue.take(h.stateChanges);
          expect(yield* Queue.take(observed)).toEqual({
            nodeId: SELF_ID,
            serverNoisePub: SERVER_NOISE_PUB,
            relays: ["wss://relay-2.example.com"],
          });

          yield* h.pushView({ kind: "unavailable", reason: "stale" });
          yield* Queue.take(h.stateChanges);
          expect(yield* Queue.take(observed)).toBeUndefined();
        }).pipe(Effect.scoped),
    );
  },
);
