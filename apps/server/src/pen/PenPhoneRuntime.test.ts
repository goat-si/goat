// @effect-diagnostics nodeBuiltinImport:off -- tests speak the Pen v1.3 local delivery protocol over loopback sockets.
import * as NodeCrypto from "node:crypto";

import * as NodeCryptoLayer from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import { decodePairQr, pairingCode } from "@goat/pen-protocol/client/pairing";
import { encodeKey32 } from "@goat/pen-protocol/service";
import * as Clock from "effect/Clock";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as TestClock from "effect/testing/TestClock";

import * as PenEnablement from "./PenEnablement.ts";
import { http, member, prove, response } from "./penDaemon.testkit.ts";
import {
  callMain,
  phoneHarness,
  proveClient,
  provePairing,
  readyView,
  SELF_ID,
  SERVER_NOISE_PUB,
} from "./penPhoneRuntime.testkit.ts";

it.layer(Layer.mergeAll(NodeServices.layer, NodeCryptoLayer.layer))(
  "PenPhoneRuntime v1.3 phone target",
  (it) => {
    it.effect(
      "enrolls a phone client, issues a bound pen-client session, enforces route isolation, and keeps member links closed",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          expect(PenEnablement.PEN_TARGET_ENABLED).toBe(false);
          expect(yield* h.phone.endpoint).toBeUndefined();

          // Ready snapshot without valid relays does not fabricate relays or register.
          yield* h.pushView(readyView(1, []));
          yield* Queue.take(h.stateChanges);
          expect(yield* h.phone.endpoint).toBeUndefined();
          expect(h.registrations).toHaveLength(0);

          // Valid relays start registration and advertise only normalized wss relays.
          yield* h.pushView(
            readyView(2, [
              { url: "https://relay-a.example.com:443/", uplink: "up" },
              { url: "http://insecure.invalid", uplink: "up" },
            ]),
          );
          yield* Queue.take(h.stateChanges);
          expect(h.registrations).toHaveLength(1);
          const reg = h.registrations[0]!;
          expect(reg.clientSyncs).toEqual([{ gen: 1, clients: [] }]);
          expect(yield* h.phone.endpoint).toEqual({
            nodeId: SELF_ID,
            serverNoisePub: SERVER_NOISE_PUB,
            relays: ["wss://relay-a.example.com"],
          });

          // Relay update refreshes endpoint without restarting registration.
          yield* h.pushView(
            readyView(3, [
              { url: "https://relay-a.example.com:443/", uplink: "up" },
              { url: "https://relay-b.example.com/", uplink: "up" },
            ]),
          );
          yield* Queue.take(h.stateChanges);
          expect(h.registrations).toHaveLength(1);
          expect(yield* h.phone.endpoint).toEqual({
            nodeId: SELF_ID,
            serverNoisePub: SERVER_NOISE_PUB,
            relays: ["wss://relay-a.example.com", "wss://relay-b.example.com"],
          });

          // Main listener enrollment requires authentication and orchestration:read.
          const phoneNoisePub = encodeKey32(NodeCrypto.randomBytes(32));
          expect(
            (yield* callMain(
              h.mainPort,
              "POST",
              "/api/pen/clients/enroll",
              { "content-type": "application/json" },
              JSON.stringify({ noisePub: phoneNoisePub, label: "iPhone 16" }),
            )).status,
          ).toBe(401);

          const mainSession = yield* h.auth.issueSession({
            scopes: ["orchestration:read"],
          });
          const enrollRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${mainSession.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: phoneNoisePub, label: "iPhone 16" }),
          );
          expect(enrollRes.status).toBe(200);
          const enrolled = JSON.parse(enrollRes.body) as {
            deviceId: string;
            nodeId: string;
            serverNoisePub: string;
            relays: Array<string>;
          };
          expect(enrolled.deviceId).toMatch(/^[a-z2-7]{26}$/u);
          expect(enrolled.nodeId).toBe(SELF_ID);
          expect(enrolled.serverNoisePub).toBe(SERVER_NOISE_PUB);
          expect(enrolled.relays).toEqual([
            "wss://relay-a.example.com",
            "wss://relay-b.example.com",
          ]);
          expect(reg.clientSyncs).toHaveLength(2);
          expect(reg.clientSyncs[1]).toEqual({
            gen: 2,
            clients: [{ id: enrolled.deviceId, noisePub: phoneNoisePub }],
          });

          // Re-enrolling same noisePub reuses the exact same deviceId.
          const enrollAgain = yield* h.phone.enrollClient({
            noisePub: phoneNoisePub,
            label: "iPhone 16 Pro",
            scopes: ["orchestration:read"],
            principalKind: "person",
          });
          expect(enrollAgain.deviceId).toBe(enrolled.deviceId);

          // Invalid noisePub fails with 400.
          const badEnroll = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/clients/enroll",
            {
              authorization: `Bearer ${mainSession.token}`,
              "content-type": "application/json",
            },
            JSON.stringify({ noisePub: "not-a-valid-key" }),
          );
          expect(badEnroll.status).toBe(400);

          // Member delivery identity is refused by the phone listener at handshake.
          const memberConn = yield* prove(reg.port, member("a"), {
            key: reg.key,
            self: SELF_ID,
            after: http("GET", "/.well-known/goat/environment"),
          });
          yield* Deferred.await(memberConn.closed);
          expect(memberConn.received()).toBe("");

          // Proven phone client calls POST /api/pen/client/session to get a bound bearer token.
          const client = { id: enrolled.deviceId, noisePub: phoneNoisePub };
          const sessionRes = yield* proveClient(
            reg.port,
            reg.key,
            client,
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(sessionRes.status).toBe(200);
          const issued = JSON.parse(sessionRes.body) as {
            token: string;
            expiresAt: string;
            scopes: Array<string>;
            environmentId: string;
            label: string;
          };
          expect(issued.environmentId).toBe("pen-phone-env");
          expect(issued.scopes).toEqual(["orchestration:read"]);

          const bearer = { authorization: `Bearer ${issued.token}` };
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              client,
              http("GET", "/api/auth/session", bearer),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(200);
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              client,
              http("GET", "/api/projects", bearer),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(200);
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              client,
              http("GET", "/ws?orchestrationProtocol=2&frameParts=1", {
                ...bearer,
                connection: "Upgrade",
                upgrade: "websocket",
                "sec-websocket-key": "dGhlIHNhbXBsZSBub25jZQ==",
                "sec-websocket-version": "13",
              }),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(200);

          // Off-table routes (/mcp, /api/pen/pair) are 404.
          expect(
            (yield* proveClient(reg.port, reg.key, client, http("POST", "/mcp", bearer)).pipe(
              Effect.flatMap(response),
            )).status,
          ).toBe(404);
          expect(
            (yield* proveClient(reg.port, reg.key, client, http("POST", "/api/pen/pair")).pipe(
              Effect.flatMap(response),
            )).status,
          ).toBe(404);

          // Wrong client identity cannot use the token (401).
          const otherClient = {
            id: member("z"),
            noisePub: encodeKey32(NodeCrypto.randomBytes(32)),
          };
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              otherClient,
              http("GET", "/api/projects", bearer),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(401);

          // Bound phone token cannot be used on the main listener.
          expect(
            (yield* callMain(
              h.mainPort,
              "POST",
              "/api/pen/clients/enroll",
              { ...bearer, "content-type": "application/json" },
              JSON.stringify({ noisePub: otherClient.noisePub }),
            )).status,
          ).toBe(401);

          // Unenrolled client cannot mint a session (403).
          expect(
            (yield* proveClient(
              reg.port,
              reg.key,
              otherClient,
              http("POST", "/api/pen/client/session"),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(403);

          // Registration loss tears down endpoint, then retries after 5 s while membership stays ready.
          yield* Deferred.succeed(reg.lost, undefined);
          yield* Queue.take(h.stateChanges);
          expect(yield* h.phone.endpoint).toBeUndefined();
          yield* TestClock.adjust("5 seconds");
          yield* Queue.take(h.stateChanges);
          expect(h.registrations).toHaveLength(2);
          expect(yield* h.phone.endpoint).toEqual({
            nodeId: SELF_ID,
            serverNoisePub: SERVER_NOISE_PUB,
            relays: ["wss://relay-a.example.com", "wss://relay-b.example.com"],
          });
        }).pipe(Effect.scoped),
    );

    it.effect(
      "runs the full QR pairing lifecycle: invite -> submit -> 204 poll -> SAS approve -> 200 & decline -> 409",
      () =>
        Effect.gen(function* () {
          const h = yield* phoneHarness();
          yield* h.pushView(readyView(1));
          yield* Queue.take(h.stateChanges);
          const reg = h.registrations[0]!;

          const person = yield* h.auth.issueSession({
            scopes: ["orchestration:read"],
          });
          const personHeaders = {
            authorization: `Bearer ${person.token}`,
            "content-type": "application/json",
          };

          const inviteRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/pair/invite",
            personHeaders,
          );
          expect(inviteRes.status).toBe(200);
          const minted = JSON.parse(inviteRes.body) as {
            inviteId: string;
            pairUrl: string;
            expiresAtSeconds: number;
            nodeId: string;
            serverNoisePub: string;
            relays: Array<string>;
          };
          expect(reg.invites).toHaveLength(1);
          expect(reg.invites[0]!.id).toBe(minted.inviteId);

          const nowSec = Math.floor((yield* Clock.currentTimeMillis) / 1000);
          const decodedQr = decodePairQr(minted.pairUrl, {
            compiledRelays: ["wss://relay-a.example.com"],
            nowSeconds: nowSec,
          });
          expect(decodedQr.nodeId).toBe(SELF_ID);

          const phoneNoisePub = encodeKey32(NodeCrypto.randomBytes(32));
          const sasBytes = NodeCrypto.randomBytes(32);
          const sasBase64 = encodeKey32(sasBytes);
          const expectedCode = pairingCode(sasBytes);
          const pairing = {
            invite: minted.inviteId,
            noisePub: phoneNoisePub,
            sas: sasBase64,
          };

          expect(
            (yield* provePairing(
              reg.port,
              reg.key,
              pairing,
              http("GET", "/.well-known/goat/environment"),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(404);
          expect(
            (yield* provePairing(
              reg.port,
              reg.key,
              pairing,
              http("POST", "/api/pen/client/session"),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(404);

          const submitRes = yield* provePairing(
            reg.port,
            reg.key,
            pairing,
            http(
              "POST",
              "/api/pen/pair",
              { "content-type": "application/json" },
              JSON.stringify({ name: "Jun's iPhone", platform: "ios", appVersion: "1.0.0" }),
            ),
          ).pipe(Effect.flatMap(response));
          expect(submitRes.status).toBe(202);

          const pollTimeoutFiber = yield* provePairing(
            reg.port,
            reg.key,
            pairing,
            http("GET", "/api/pen/pair/result"),
          ).pipe(Effect.flatMap(response), Effect.forkChild);
          yield* Queue.take(h.pairResultArmed);
          yield* TestClock.adjust("25 seconds");
          const timedOutPoll = yield* Fiber.join(pollTimeoutFiber);
          expect(timedOutPoll.status).toBe(204);

          const wrongCode = expectedCode === "000000" ? "111111" : "000000";
          const badApprove = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/pair/approve",
            personHeaders,
            JSON.stringify({ inviteId: minted.inviteId, sas: wrongCode }),
          );
          expect(badApprove.status).toBe(409);

          const pollApproveFiber = yield* provePairing(
            reg.port,
            reg.key,
            pairing,
            http("GET", "/api/pen/pair/result"),
          ).pipe(Effect.flatMap(response), Effect.forkChild);
          yield* Queue.take(h.pairResultArmed);

          const approveRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/pair/approve",
            personHeaders,
            JSON.stringify({ inviteId: minted.inviteId, sas: expectedCode }),
          );
          expect(approveRes.status).toBe(200);
          const approved = JSON.parse(approveRes.body) as {
            deviceId: string;
            environmentId: string;
            label: string;
          };
          expect(approved.deviceId).toMatch(/^[a-z2-7]{26}$/u);
          expect(approved.environmentId).toBe("pen-phone-env");
          expect(reg.cancelled).toContain(minted.inviteId);

          const pollResult = yield* Fiber.join(pollApproveFiber);
          expect(pollResult.status).toBe(200);
          expect(JSON.parse(pollResult.body)).toEqual(approved);

          const sessionRes = yield* proveClient(
            reg.port,
            reg.key,
            { id: approved.deviceId, noisePub: phoneNoisePub },
            http("POST", "/api/pen/client/session"),
          ).pipe(Effect.flatMap(response));
          expect(sessionRes.status).toBe(200);

          const secondInvite = yield* h.phone.mintPairInvite();
          const secondPairing = {
            invite: secondInvite.inviteId,
            noisePub: encodeKey32(NodeCrypto.randomBytes(32)),
            sas: encodeKey32(NodeCrypto.randomBytes(32)),
          };
          expect(
            (yield* provePairing(
              reg.port,
              reg.key,
              secondPairing,
              http("POST", "/api/pen/pair", { "content-type": "application/json" }, "{}"),
            ).pipe(Effect.flatMap(response))).status,
          ).toBe(202);
          const pollDeclineFiber = yield* provePairing(
            reg.port,
            reg.key,
            secondPairing,
            http("GET", "/api/pen/pair/result"),
          ).pipe(Effect.flatMap(response), Effect.forkChild);
          yield* Queue.take(h.pairResultArmed);
          const declineRes = yield* callMain(
            h.mainPort,
            "POST",
            "/api/pen/pair/decline",
            personHeaders,
            JSON.stringify({ inviteId: secondInvite.inviteId }),
          );
          expect(declineRes.status).toBe(200);
          const declinedPoll = yield* Fiber.join(pollDeclineFiber);
          expect(declinedPoll.status).toBe(409);
          expect(JSON.parse(declinedPoll.body)).toEqual({ reason: "Pairing was declined." });
        }).pipe(Effect.scoped),
    );

    it.effect("does not register in dev mode unless GOAT_DEV_PEN_PHONE=on", () =>
      Effect.gen(function* () {
        const h = yield* phoneHarness({ devUrl: new URL("http://127.0.0.1:5173") });
        yield* h.pushView(readyView(1));
        expect(h.registrations).toHaveLength(0);
        expect(yield* h.phone.endpoint).toBeUndefined();
      }).pipe(Effect.scoped),
    );
  },
);
