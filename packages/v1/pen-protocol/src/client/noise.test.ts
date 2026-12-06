// @effect-diagnostics nodeBuiltinImport:off - node:crypto is the independent reference for the rekey schedule.
import * as NodeCrypto from "node:crypto";
import * as NodeFs from "node:fs";
import { describe, expect, it } from "vite-plus/test";
import vector from "../../vectors/session.json" with { type: "json" };
import { fromHex, toHex } from "./bytes.ts";
import { x25519PublicKey } from "./crypto.ts";
import { PenError } from "./errors.ts";
import {
  cipherStateAt,
  DEFAULT_NOISE_PROTO,
  encodePayloadLine,
  GOAT2_DEV_NOISE_PROTO,
  GOAT2_NOISE_PROTO,
  Kind,
  MAX_PLAINTEXT,
  prologue,
  REKEY_INTERVAL,
  startInitiator,
} from "./noise.ts";
import { respond } from "./testing/noiseResponder.ts";
import { HTTP1_LIMITS } from "./http1.ts";
import { joinInviteId, joinPsk, LEGACY_PAIR_LINK_SCHEMES, PAIR_LINK_SCHEMES } from "./pairing.ts";
import { FETCH_LIMITS } from "./penFetch.ts";
import { PEN_WEBSOCKET_LIMITS } from "./penWebSocket.ts";
import { RACE_LIMITS } from "./race.ts";
import { RELAY_LIMITS } from "./relayClient.ts";
import { STREAM_LIMITS } from "./stream.ts";
import { TUNNEL_LIMITS } from "./tunnelClient.ts";
import { Opcode, WEBSOCKET_LIMITS } from "./websocket.ts";

const fixedRandom = (hex: string) => () => fromHex(hex);
const localStatic = (privHex: string) => {
  const privateKey = fromHex(privHex);
  return { privateKey, publicKey: x25519PublicKey(privateKey) };
};
const responderKey = localStatic(vector.responder.noisePriv);
const initiatorKey = localStatic(vector.initiator.noisePriv);
const payload = (text: string) => JSON.parse(text.trimEnd()) as Record<string, unknown>;
const utf8 = (text: string) => new TextEncoder().encode(text);

const cases = [
  { name: "IK (kind 0x01)", data: vector.ik, psk: undefined },
  { name: "IKpsk2 (kind 0x03)", data: vector.ikpsk2, psk: fromHex(vector.ikpsk2.psk) },
] as const;

function initiate(data: (typeof cases)[number]["data"], psk: Uint8Array | undefined) {
  return startInitiator({
    kind: data.kind as 1 | 3,
    nodeId: vector.responder.nodeId,
    remoteStatic: responderKey.publicKey,
    localStatic: initiatorKey,
    payload: payload(data.payload1),
    ...(psk ? { psk } : {}),
    random: fixedRandom(data.initiatorEphemeralPriv),
  });
}

describe("Noise initiator against vectors/session.json (CONTRACT Sessions, Record layer)", () => {
  it("the exported kinds, opcodes, schemes and limits are frozen, so an importer cannot change what the client accepts", () => {
    const exported = {
      Kind,
      Opcode,
      PAIR_LINK_SCHEMES,
      LEGACY_PAIR_LINK_SCHEMES,
      HTTP1_LIMITS,
      FETCH_LIMITS,
      PEN_WEBSOCKET_LIMITS,
      RACE_LIMITS,
      RELAY_LIMITS,
      STREAM_LIMITS,
      TUNNEL_LIMITS,
      WEBSOCKET_LIMITS,
    };
    for (const [name, value] of Object.entries(exported))
      expect(Object.isFrozen(value), name).toBe(true);
  });

  it.each(cases)("$name: message 1 equals the Go transcript byte for byte", ({ data, psk }) => {
    expect(toHex(initiate(data, psk).message1)).toBe(data.message1);
  });

  it.each(cases)(
    "$name: the vector's message 2 yields its handshake hash, key confirmation and both records",
    ({ data, psk }) => {
      const keys = initiate(data, psk).readMessage2(fromHex(data.message2));
      expect(toHex(keys.handshakeHash)).toBe(data.handshakeHash);
      expect(toHex(keys.send.seal(new Uint8Array(0)))).toBe(data.keyConfirmation);
      expect(toHex(keys.send.seal(utf8(data.initiatorRecordPlaintext)))).toBe(data.initiatorRecord);
      expect(new TextDecoder().decode(keys.recv.open(fromHex(data.responderRecord)))).toBe(
        data.responderRecordPlaintext,
      );
    },
  );

  it.each(cases)(
    "$name: the testkit responder writes the vector's message 2 from its ephemeral key",
    ({ data, psk }) => {
      const answer = respond({
        kind: data.kind as 1 | 3,
        nodeId: vector.responder.nodeId,
        localStatic: responderKey,
        message1: fromHex(data.message1),
        psk: () => psk,
        random: fixedRandom(data.responderEphemeralPriv),
      });
      expect(toHex(answer.message2)).toBe(data.message2);
      expect(toHex(answer.handshakeHash)).toBe(data.handshakeHash);
      expect(toHex(answer.remoteStatic)).toBe(toHex(initiatorKey.publicKey));
    },
  );

  it("a message 2 with a flipped bit, a truncation or another payload is bad-message-2 (4400) and yields no keys", () => {
    const good = fromHex(vector.ik.message2);
    const flipped = good.slice();
    flipped[40] = (flipped[40] ?? 0) ^ 1;
    const otherPayload = respond({
      kind: 1,
      nodeId: vector.responder.nodeId,
      localStatic: responderKey,
      message1: fromHex(vector.ik.message1),
      psk: () => undefined,
      random: fixedRandom(vector.ik.responderEphemeralPriv),
      payload2: utf8('{"v":2}\n'),
    }).message2;
    for (const bad of [flipped, good.subarray(0, good.length - 1), otherPayload]) {
      const error = (() => {
        try {
          initiate(vector.ik, undefined).readMessage2(bad);
        } catch (cause) {
          return cause;
        }
        return undefined;
      })();
      expect(error).toBeInstanceOf(PenError);
      expect(error).toMatchObject({ code: "bad-message-2", closeCode: 4400 });
    }
  });

  it("a payload line over 256 bytes is refused before message 1 exists (with it, message 1 is at most 353 bytes, under the 4,096-byte first-message cap)", () => {
    expect(() => encodePayloadLine({ v: 1, stream: "x".repeat(250) })).toThrow(
      expect.objectContaining({ code: "payload-too-large" }),
    );
    expect(encodePayloadLine({ v: 1, stream: "x".repeat(236) }).length).toBe(256);
  });

  it("a record carries at most 65,519 plaintext bytes and a tampered record fails with 4400", () => {
    const keys = initiate(vector.ik, undefined).readMessage2(fromHex(vector.ik.message2));
    expect(keys.send.seal(new Uint8Array(MAX_PLAINTEXT)).length).toBe(MAX_PLAINTEXT + 16);
    expect(() => keys.send.seal(new Uint8Array(MAX_PLAINTEXT + 1))).toThrow(
      expect.objectContaining({ code: "record-too-large" }),
    );
    const record = fromHex(vector.ik.responderRecord);
    record[0] = (record[0] ?? 0) ^ 1;
    expect(() => keys.recv.open(record)).toThrow(
      expect.objectContaining({ code: "decrypt-failed", closeCode: 4400 }),
    );
  });

  it("a Random that throws or returns too few bytes refuses message 1", () => {
    for (const random of [
      () => {
        throw new Error("no entropy");
      },
      () => new Uint8Array(31),
    ]) {
      expect(() =>
        startInitiator({
          kind: 1,
          nodeId: vector.responder.nodeId,
          remoteStatic: responderKey.publicKey,
          localStatic: initiatorKey,
          payload: { v: 1, stream: "service", name: "goat" },
          random,
        }),
      ).toThrow(expect.objectContaining({ code: "random-unavailable" }));
    }
  });
});

// Reference: ChaCha20-Poly1305 with the Noise nonce (4 zero bytes, then n as 64-bit little-endian) and
// REKEY = ENCRYPT(k, 2^64 - 1, empty ad, 32 zero bytes)[0..32], computed by node:crypto.
function nodeNonce(n: bigint) {
  const nonce = Buffer.alloc(12);
  nonce.writeBigUInt64LE(n, 4);
  return nonce;
}
function nodeSeal(key: Uint8Array, n: bigint, plaintext: Uint8Array) {
  const cipher = NodeCrypto.createCipheriv("chacha20-poly1305", key, nodeNonce(n), {
    authTagLength: 16,
  });
  cipher.setAAD(Buffer.alloc(0), { plaintextLength: plaintext.length });
  return Buffer.concat([cipher.update(plaintext), cipher.final(), cipher.getAuthTag()]);
}
function nodeRekey(key: Uint8Array) {
  return nodeSeal(key, 2n ** 64n - 1n, new Uint8Array(32)).subarray(0, 32);
}

describe("rekey boundary (CONTRACT Record layer: REKEY every 2^20 messages per direction, n not reset)", () => {
  const key = fromHex("0f".repeat(32));
  const start = REKEY_INTERVAL - 2;
  const plaintexts = [
    utf8("old key, n = 2^20 - 2"),
    utf8("old key, n = 2^20 - 1"),
    utf8("new key, n = 2^20"),
  ];
  const reference = () => {
    const nextKey = nodeRekey(key);
    return [
      nodeSeal(key, BigInt(start), plaintexts[0] ?? new Uint8Array()),
      nodeSeal(key, BigInt(start + 1), plaintexts[1] ?? new Uint8Array()),
      nodeSeal(nextKey, BigInt(start + 2), plaintexts[2] ?? new Uint8Array()),
    ];
  };

  it("sending: the record at n = 2^20 - 1 is the last under the old key and n = 2^20 the first under the new one", () => {
    const state = cipherStateAt(key, start);
    const sealed = plaintexts.map((plaintext) => toHex(state.seal(plaintext)));
    expect(sealed).toEqual(reference().map((record) => toHex(record)));
    expect(state.nonce).toBe(REKEY_INTERVAL + 1);
  });

  it("receiving: the same three records open in order across the boundary", () => {
    const state = cipherStateAt(key, start);
    const opened = reference().map((record) => new TextDecoder().decode(state.open(record)));
    expect(opened).toEqual(plaintexts.map((plaintext) => new TextDecoder().decode(plaintext)));
  });

  it("the key confirmation is the initiator's message 0, so its first rekey follows its message 2^20 - 1", () => {
    const keys = initiate(vector.ik, undefined).readMessage2(fromHex(vector.ik.message2));
    keys.send.seal(new Uint8Array(0));
    expect(keys.send.nonce).toBe(1);
  });

  it("an inbound record over 65,535 bytes is refused before decryption with 4400, even when it authenticates", () => {
    const largest = nodeSeal(key, 0n, new Uint8Array(65_519));
    expect(cipherStateAt(key, 0).open(largest)).toHaveLength(65_519);
    const oversized = nodeSeal(key, 0n, new Uint8Array(65_520));
    expect(oversized.length).toBe(65_536);
    expect(() => cipherStateAt(key, 0).open(oversized)).toThrow(
      expect.objectContaining({ code: "record-too-large", closeCode: 4400 }),
    );
  });

  it("a nonce past 2^53 - 1 is refused instead of wrapping", () => {
    expect(() => cipherStateAt(key, Number.MAX_SAFE_INTEGER).seal(new Uint8Array(1))).toThrow(
      expect.objectContaining({ code: "nonce-exhausted" }),
    );
  });
});

describe('Go↔TS "goat2-pen/1" golden vectors (pen/protocol/vectors/session.json)', () => {
  const goVector = JSON.parse(
    NodeFs.readFileSync(
      new URL("../../../../../pen/protocol/vectors/session.json", import.meta.url),
      "utf8",
    ),
  ) as typeof vector;

  const goResponderKey = localStatic(goVector.responder.noisePriv);
  const goInitiatorKey = localStatic(goVector.initiator.noisePriv);
  const goCases = [
    { name: "IK (kind 0x01, goat2-pen/1)", data: goVector.ik, psk: undefined },
    {
      name: "IKpsk2 (kind 0x03, goat2-pen/1)",
      data: goVector.ikpsk2,
      psk: fromHex(goVector.ikpsk2.psk),
    },
  ] as const;

  it("derives identical inviteId, joinPsk, and prologue for goat2-pen/1 (and preserves pen/1 default)", () => {
    const secret = fromHex(goVector.inviteSecret);
    expect(joinInviteId(secret, GOAT2_NOISE_PROTO)).toBe(goVector.inviteId);
    expect(
      toHex(joinPsk(secret, goVector.responder.nodeId, goResponderKey.publicKey, GOAT2_NOISE_PROTO)),
    ).toBe(goVector.joinPsk);
    expect(toHex(prologue(goVector.responder.nodeId, Kind.Session, GOAT2_NOISE_PROTO))).toBe(
      goVector.ik.prologue,
    );
    expect(toHex(prologue(goVector.responder.nodeId, Kind.Join, GOAT2_NOISE_PROTO))).toBe(
      goVector.ikpsk2.prologue,
    );
    expect(toHex(prologue(vector.responder.nodeId, Kind.Session))).toBe(vector.ik.prologue);
    expect(toHex(prologue(vector.responder.nodeId, Kind.Session, DEFAULT_NOISE_PROTO))).toBe(
      vector.ik.prologue,
    );
  });

  it.each(goCases)(
    "$name: TS initiator and responder match Go flynn/noise transcript byte for byte",
    ({ data, psk }) => {
      const init = startInitiator({
        kind: data.kind as 1 | 3,
        nodeId: goVector.responder.nodeId,
        remoteStatic: goResponderKey.publicKey,
        localStatic: goInitiatorKey,
        payload: payload(data.payload1),
        ...(psk ? { psk } : {}),
        proto: GOAT2_NOISE_PROTO,
        random: fixedRandom(data.initiatorEphemeralPriv),
      });
      expect(toHex(init.message1)).toBe(data.message1);

      const resp = respond({
        kind: data.kind as 1 | 3,
        nodeId: goVector.responder.nodeId,
        localStatic: goResponderKey,
        message1: init.message1,
        psk: () => psk,
        proto: GOAT2_NOISE_PROTO,
        random: fixedRandom(data.responderEphemeralPriv),
      });
      expect(toHex(resp.message2)).toBe(data.message2);
      expect(toHex(resp.handshakeHash)).toBe(data.handshakeHash);

      const keys = init.readMessage2(fromHex(data.message2));
      expect(toHex(keys.handshakeHash)).toBe(data.handshakeHash);
      expect(toHex(keys.send.seal(new Uint8Array(0)))).toBe(data.keyConfirmation);
      expect(toHex(keys.send.seal(utf8(data.initiatorRecordPlaintext)))).toBe(data.initiatorRecord);
      expect(new TextDecoder().decode(keys.recv.open(fromHex(data.responderRecord)))).toBe(
        data.responderRecordPlaintext,
      );
    },
  );

  it("supports goat2-dev-pen/1 and rejects mismatched proto prologues", () => {
    const devPrologue = prologue(goVector.responder.nodeId, Kind.Session, GOAT2_DEV_NOISE_PROTO);
    expect(new TextDecoder().decode(devPrologue.subarray(0, 15))).toBe("goat2-dev-pen/1");

    const devInit = startInitiator({
      kind: Kind.Session,
      nodeId: goVector.responder.nodeId,
      remoteStatic: goResponderKey.publicKey,
      localStatic: goInitiatorKey,
      payload: { v: 1, stream: "service", name: "goat" },
      proto: GOAT2_DEV_NOISE_PROTO,
      random: fixedRandom(goVector.ik.initiatorEphemeralPriv),
    });
    const devResp = respond({
      kind: Kind.Session,
      nodeId: goVector.responder.nodeId,
      localStatic: goResponderKey,
      message1: devInit.message1,
      psk: () => undefined,
      proto: GOAT2_DEV_NOISE_PROTO,
      random: fixedRandom(goVector.ik.responderEphemeralPriv),
    });
    const keys = devInit.readMessage2(devResp.message2);
    expect(toHex(keys.handshakeHash)).toBe(toHex(devResp.handshakeHash));

    // A responder on "goat2-pen" or "pen" MUST NOT decrypt a "goat2-dev-pen" message 1.
    for (const wrongProto of [GOAT2_NOISE_PROTO, DEFAULT_NOISE_PROTO]) {
      expect(() =>
        respond({
          kind: Kind.Session,
          nodeId: goVector.responder.nodeId,
          localStatic: goResponderKey,
          message1: devInit.message1,
          psk: () => undefined,
          proto: wrongProto,
          random: fixedRandom(goVector.ik.responderEphemeralPriv),
        }),
      ).toThrow();
    }
  });
});
