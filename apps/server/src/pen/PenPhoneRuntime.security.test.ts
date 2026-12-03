// @effect-diagnostics nodeBuiltinImport:off -- tests generate Pen keys and speak loopback delivery.
import * as NodeCrypto from "node:crypto";

import * as NodeCryptoLayer from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import { AuthStandardClientScopes } from "@goat/contracts";
import { pairingCode } from "@goat/pen-protocol/client/pairing";
import { base32 } from "@goat/pen-protocol/identity";
import { encodeKey32 } from "@goat/pen-protocol/service";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";

import { penClientConnection } from "../auth/connectionContext.testkit.ts";
import { dial, http, response } from "./penDaemon.testkit.ts";
import type { PlatformProbe } from "./penPlatformGate.ts";
import type * as PenPhoneRuntime from "./PenPhoneRuntime.ts";
import {
  callMain,
  MESH_ID,
  phoneHarness,
  proveClient,
  provePairing,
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

    it.effect(
      "revoking the enrolling session immediately unenrolls the Pen phone client, syncs daemon clients, closes live sockets, and refuses future sessions",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          const enrolling = yield* h.auth.issueSession({ scopes: [...AuthStandardClientScopes] });
          const phoneKey = encodeKey32(NodeCrypto.randomBytes(32));
          const enrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${enrolling.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: phoneKey, label: "Hub Phone" }),
          );
          expect(enrollRes.status).toBe(200);
          yield* Queue.take(h.clientsChanges);
          const enrolled = JSON.parse(enrollRes.body) as { deviceId: string };
          expect((yield* h.phone.listClients())[0]?.enrolledBySessionId).toBe(enrolling.sessionId);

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
          expect(yield* liveKeepAlive.line()).toContain("200");
          expect(yield* Deferred.isDone(liveKeepAlive.closed)).toBe(false);

          // Revoking the enrolling bearer token immediately unenrolls the phone and closes its socket.
          expect(yield* h.sessionStore.revoke(enrolling.sessionId)).toBe(true);
          yield* Queue.take(h.clientsChanges);
          yield* Deferred.await(liveKeepAlive.closed);
          expect(yield* h.phone.listClients()).toEqual([]);
          expect(reg.clientSyncs.at(-1)?.clients).toEqual([]);

          const reIssue = yield* proveClient(
            reg.port,
            reg.key,
            client,
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(reIssue.status).toBe(403);
        }).pipe(Effect.scoped),
    );

    it.effect(
      "revoking a pen-client session immediately unenrolls that phone client so it cannot mint a fresh session",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          const enrolling = yield* h.auth.issueSession({ scopes: [...AuthStandardClientScopes] });
          const phoneKey = encodeKey32(NodeCrypto.randomBytes(32));
          const enrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${enrolling.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: phoneKey, label: "Revoked Phone" }),
          );
          expect(enrollRes.status).toBe(200);
          yield* Queue.take(h.clientsChanges);
          const enrolled = JSON.parse(enrollRes.body) as { deviceId: string };

          const client = { id: enrolled.deviceId, noisePub: phoneKey };
          const sessionRes = yield* proveClient(
            reg.port,
            reg.key,
            client,
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(sessionRes.status).toBe(200);
          const issued = JSON.parse(sessionRes.body) as { token: string };
          const verified = yield* h.sessionStore.verify(
            issued.token,
            penClientConnection({
              meshId: MESH_ID,
              self: SELF_ID,
              clientId: enrolled.deviceId,
              noisePub: phoneKey,
            }).context,
          );

          // Revoking the pen-client session in Settings -> Access unenrolls the phone client itself.
          expect(yield* h.sessionStore.revoke(verified.sessionId)).toBe(true);
          yield* Queue.take(h.clientsChanges);
          expect(yield* h.phone.listClients()).toEqual([]);
          expect(reg.clientSyncs.at(-1)?.clients).toEqual([]);

          const reIssue = yield* proveClient(
            reg.port,
            reg.key,
            client,
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(reIssue.status).toBe(403);
        }).pipe(Effect.scoped),
    );

    it.effect(
      "revokeAllExcept ('Revoke others') immediately unenrolls other enrolled and standalone QR-paired phone clients",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          const keepSession = yield* h.auth.issueSession({
            scopes: [...AuthStandardClientScopes],
          });
          const otherSession = yield* h.auth.issueSession({
            scopes: [...AuthStandardClientScopes],
          });

          // Phone 1: enrolled via otherSession.
          const enrolledKey = encodeKey32(NodeCrypto.randomBytes(32));
          const enrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${otherSession.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: enrolledKey, label: "Other Enrolled Phone" }),
          );
          expect(enrollRes.status).toBe(200);
          yield* Queue.take(h.clientsChanges);
          const otherPhone = JSON.parse(enrollRes.body) as { deviceId: string };

          // Phone 2: standalone QR-paired (enrolledBySessionId === null).
          const invite = yield* h.phone.mintPairInvite();
          const qrKey = encodeKey32(NodeCrypto.randomBytes(32));
          const sasBytes = NodeCrypto.randomBytes(32);
          const sas = encodeKey32(sasBytes);
          const submitRes = yield* provePairing(
            reg.port,
            reg.key,
            { invite: invite.inviteId, noisePub: qrKey, sas },
            http(
              "POST",
              "/api/pen/pair",
              { "content-type": "application/json" },
              JSON.stringify({ name: "QR Phone" }),
            ),
          ).pipe(Effect.flatMap(response));
          expect(submitRes.status).toBe(202);
          const approved = yield* h.phone.approvePair({
            inviteId: invite.inviteId,
            sas: pairingCode(sasBytes),
            scopes: ["orchestration:read"],
          });
          yield* Queue.take(h.clientsChanges);
          expect(yield* h.phone.listClients()).toHaveLength(2);
          expect(
            (yield* h.phone.listClients()).find((c) => c.id === approved.deviceId)
              ?.enrolledBySessionId,
          ).toBeNull();

          // Calling revokeAllExcept(keepSession.sessionId) unenrolls both phones.
          yield* h.sessionStore.revokeAllExcept(keepSession.sessionId);
          yield* Queue.take(h.clientsChanges);
          yield* Queue.take(h.clientsChanges);
          expect(yield* h.phone.listClients()).toEqual([]);
          expect(reg.clientSyncs.at(-1)?.clients).toEqual([]);

          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              { id: otherPhone.deviceId, noisePub: enrolledKey },
              http("POST", "/api/pen/client/session"),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(403);
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              { id: approved.deviceId, noisePub: qrKey },
              http("POST", "/api/pen/client/session"),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(403);
        }).pipe(Effect.scoped),
    );

    it.effect(
      "issueClientSession unenrolls and refuses a phone whose enrolling session has expired",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          const shortSession = yield* h.sessionStore.issue({
            subject: "browser",
            method: "bearer-access-token",
            scopes: ["orchestration:read"],
            ttl: Duration.minutes(5),
          });
          const phoneKey = encodeKey32(NodeCrypto.randomBytes(32));
          const enrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${shortSession.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: phoneKey, label: "Short-lived Phone" }),
          );
          expect(enrollRes.status).toBe(200);
          yield* Queue.take(h.clientsChanges);
          const enrolled = JSON.parse(enrollRes.body) as { deviceId: string };

          // Expire the enrolling session without revoking it.
          yield* TestClock.adjust("6 minutes");

          const refused = yield* proveClient(
            reg.port,
            reg.key,
            { id: enrolled.deviceId, noisePub: phoneKey },
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(refused.status).toBe(403);
          expect(yield* h.phone.listClients()).toEqual([]);
          expect(reg.clientSyncs.at(-1)?.clients).toEqual([]);
        }).pipe(Effect.scoped),
    );

    it.effect(
      "does not retry when Pen registration was replaced by another server (exit code 3), and caps non-replacement retries with exponential backoff",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          expect(h.registrations).toHaveLength(1);

          // Replacement (exit code 3): tears down and stays off without flapping.
          yield* h.registrations[0]!.markReplaced();
          yield* Queue.take(h.stateChanges);
          expect(yield* h.phone.endpoint).toBeUndefined();
          yield* TestClock.adjust("5 minutes");
          expect(h.registrations).toHaveLength(1);
          expect(yield* h.phone.endpoint).toBeUndefined();

          // A fresh membership view resets retry state and registers again.
          yield* h.pushView(readyView(2));
          yield* Queue.take(h.stateChanges);
          expect(h.registrations).toHaveLength(2);

          // Non-replacement loss retries with 5s, 10s, 20s backoff and stops after 3 retries.
          yield* Deferred.succeed(h.registrations[1]!.lost, undefined);
          yield* Queue.take(h.stateChanges);
          yield* TestClock.adjust("5 seconds");
          yield* Queue.take(h.stateChanges);
          expect(h.registrations).toHaveLength(3);

          yield* Deferred.succeed(h.registrations[2]!.lost, undefined);
          yield* Queue.take(h.stateChanges);
          yield* TestClock.adjust("9 seconds");
          expect(h.registrations).toHaveLength(3);
          yield* TestClock.adjust("1 second");
          yield* Queue.take(h.stateChanges);
          expect(h.registrations).toHaveLength(4);

          yield* Deferred.succeed(h.registrations[3]!.lost, undefined);
          yield* Queue.take(h.stateChanges);
          yield* TestClock.adjust("19 seconds");
          expect(h.registrations).toHaveLength(4);
          yield* TestClock.adjust("1 second");
          yield* Queue.take(h.stateChanges);
          expect(h.registrations).toHaveLength(5);

          // 4th consecutive loss does not schedule another retry until membership changes.
          yield* Deferred.succeed(h.registrations[4]!.lost, undefined);
          yield* Queue.take(h.stateChanges);
          yield* TestClock.adjust("5 minutes");
          expect(h.registrations).toHaveLength(5);
        }).pipe(Effect.scoped),
    );

    it.effect(
      "recovers via retry when revocation client sync fails and comes back online without the revoked client",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          const admin = yield* h.auth.issueSession({ scopes: [...AuthStandardClientScopes] });
          const phoneKey = encodeKey32(NodeCrypto.randomBytes(32));
          const enrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${admin.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: phoneKey, label: "Flaky Sync Phone" }),
          );
          expect(enrollRes.status).toBe(200);
          yield* Queue.take(h.clientsChanges);
          const enrolled = JSON.parse(enrollRes.body) as { deviceId: string };

          reg.failNextSetClients = true;
          expect(yield* h.phone.revokeClient(enrolled.deviceId)).toBe(true);
          yield* Queue.take(h.stateChanges);
          expect(yield* h.phone.endpoint).toBeUndefined();

          // Scheduled retry brings Pen back online with the revoked client excluded.
          yield* TestClock.adjust("5 seconds");
          yield* Queue.take(h.stateChanges);
          expect(h.registrations).toHaveLength(2);
          expect(yield* h.phone.endpoint).toBeDefined();
          expect(h.registrations[1]!.clientSyncs[0]).toEqual({ gen: 1, clients: [] });
        }).pipe(Effect.scoped),
    );

    it.effect(
      "QR pairing ignores replacesDeviceId in POST /api/pen/pair and never evicts an existing phone",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          const admin = yield* h.auth.issueSession({ scopes: [...AuthStandardClientScopes] });
          const existingKey = encodeKey32(NodeCrypto.randomBytes(32));
          const enrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${admin.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: existingKey, label: "Existing Phone" }),
          );
          expect(enrollRes.status).toBe(200);
          const existing = JSON.parse(enrollRes.body) as { deviceId: string };

          const invite = yield* h.phone.mintPairInvite();
          const newKey = encodeKey32(NodeCrypto.randomBytes(32));
          const sasBytes = NodeCrypto.randomBytes(32);
          const sas = encodeKey32(sasBytes);
          const submitRes = yield* provePairing(
            reg.port,
            reg.key,
            { invite: invite.inviteId, noisePub: newKey, sas },
            http(
              "POST",
              "/api/pen/pair",
              { "content-type": "application/json" },
              JSON.stringify({ name: "Sneaky Phone", replacesDeviceId: existing.deviceId }),
            ),
          ).pipe(Effect.flatMap(response));
          expect(submitRes.status).toBe(202);

          const approveRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/pair/approve",
            {
              authorization: `Bearer ${admin.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ inviteId: invite.inviteId, sas: pairingCode(sasBytes) }),
          );
          expect(approveRes.status).toBe(200);

          const clients = yield* h.phone.listClients();
          expect(clients).toHaveLength(2);
          expect(clients.some((c) => c.id === existing.deviceId)).toBe(true);
        }).pipe(Effect.scoped),
    );

    it.effect(
      "rolls back persisted client store when daemon setClients fails during enrollClient",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          const admin = yield* h.auth.issueSession({ scopes: [...AuthStandardClientScopes] });
          const phoneKey = encodeKey32(NodeCrypto.randomBytes(32));
          reg.failNextSetClients = true;
          const res = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${admin.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: phoneKey, label: "Rollback Phone" }),
          );
          expect(res.status).toBe(503);
          expect(yield* h.phone.listClients()).toEqual([]);
        }).pipe(Effect.scoped),
    );
  },
);
