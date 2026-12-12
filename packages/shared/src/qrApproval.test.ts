import { createHash } from "node:crypto";
import { describe, expect, it } from "vite-plus/test";
import {
  buildMeshJoinApproveV1Transcript,
  buildMeshJoinQrUri,
  buildPhoneBindPairV1Transcript,
  buildPhoneBindSessionV1Transcript,
  buildTempWebGrantV1Transcript,
  buildTempWebQrUri,
  classifyApproveQrPayload,
  computeDevicePubKeyHashBase64Url,
  isAllowedTempWebOrigin,
  isBlockedExternalApprovalDeepLink,
  lp,
  parseMeshJoinQrUri,
  parseTempWebQrUri,
  QR_APPROVE_SCHEME,
  TEMP_WEB_ALLOWED_ORIGINS,
  uint64BE,
  validateTempWebOrigin,
} from "./qrApproval.ts";

const BASE_NOW_SEC = 1_765_497_600;
const BASE_NOW_MS = BASE_NOW_SEC * 1000;

const VALID_CHALLENGE_22 = "abcdefghijklmnopqrstuv";
const VALID_NONCE_22 = "0123456789abcdefghijkl";
const VALID_REQUEST_ID_22 = "req_0123456789abcdef01";
const VALID_SESSION_ID_22 = "sess_0123456789abcdef0";
const VALID_PUBKEY_HASH_43 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef0123456789_";

function makeBytes32(seed: number): Uint8Array {
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i++) {
    out[i] = (seed + i) & 0xff;
  }
  return out;
}

function sha256Hex(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function sha256Base64Url(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("base64url");
}

function refLp(s: string): Buffer {
  const payload = Buffer.from(s, "utf8");
  const len = Buffer.alloc(4);
  len.writeUInt32BE(payload.length, 0);
  return Buffer.concat([len, payload]);
}

function refUint64BE(value: number): Buffer {
  const buf = Buffer.alloc(8);
  buf.writeBigUInt64BE(BigInt(value), 0);
  return buf;
}

describe("qrApproval deep-link Quishing guard (T2)", () => {
  it("blocks all goat2-approve:* and external approval deep-link schemes", () => {
    const blockedUrls = [
      `${QR_APPROVE_SCHEME}mesh/v1?c=${VALID_CHALLENGE_22}`,
      `${QR_APPROVE_SCHEME}web/v1?s=${VALID_SESSION_ID_22}`,
      "GOAT2-APPROVE:mesh/v1?c=abc",
      "  goat2-approve://mesh/v1  ",
      "goat2://approve",
      "goat2://approve?c=abc",
      "goat2://approve/mesh/v1?c=abc",
      "goat2-dev://approve?c=abc",
      "goat2-preview://approve/web",
      "goat2://mesh-join?c=abc",
      "goat2-dev://mesh-join/v1",
      "goat2://web-login?s=abc",
      "goat2-nightly://web-login/v1",
      "goat2:///approve",
      "goat2://expo-host/--/approve",
    ];

    for (const url of blockedUrls) {
      expect(isBlockedExternalApprovalDeepLink(url), url).toBe(true);
    }
  });

  it("allows normal pairing and navigation deep links", () => {
    const allowedUrls = [
      "",
      "   ",
      "goat2://pair?pen=abc",
      "goat2-dev://pair?pairingUrl=https%3A%2F%2Fexample.com",
      "goat2://inbox",
      "goat2://threads/thr_123",
      "goat2://settings/account",
      "https://app.trygoat.ai",
    ];

    for (const url of allowedUrls) {
      expect(isBlockedExternalApprovalDeepLink(url), url).toBe(false);
    }
  });
});

describe("qrApproval Mesh Join QR URI builder & parser (T1, T3)", () => {
  it("builds and parses a valid Scenario 1 QR URI with default 90s TTL", () => {
    const uri = buildMeshJoinQrUri({
      joinChallenge: VALID_CHALLENGE_22,
      newDevicePubKeyHash: VALID_PUBKEY_HASH_43,
      targetMeshId: "m3shid234567abcdefghij2345",
      approverNodeId: "n0deid234567abcdefghij2345",
      requestId: VALID_REQUEST_ID_22,
      nowMs: BASE_NOW_MS,
    });

    expect(uri).toBe(
      `goat2-approve:mesh/v1?c=${VALID_CHALLENGE_22}&p=${VALID_PUBKEY_HASH_43}&m=m3shid234567abcdefghij2345&a=n0deid234567abcdefghij2345&r=${VALID_REQUEST_ID_22}&e=${BASE_NOW_SEC + 90}`,
    );

    const parsed = parseMeshJoinQrUri(uri, BASE_NOW_MS);
    expect(parsed).toEqual({
      ok: true,
      payload: {
        kind: "mesh_join",
        joinChallenge: VALID_CHALLENGE_22,
        newDevicePubKeyHash: VALID_PUBKEY_HASH_43,
        targetMeshId: "m3shid234567abcdefghij2345",
        approverNodeId: "n0deid234567abcdefghij2345",
        requestId: VALID_REQUEST_ID_22,
        expSec: BASE_NOW_SEC + 90,
        raw: uri,
      },
    });
  });

  it("enforces 60..=120s TTL bounds on build and rejects out-of-range TTL", () => {
    const baseInput = {
      joinChallenge: VALID_CHALLENGE_22,
      newDevicePubKeyHash: VALID_PUBKEY_HASH_43,
      targetMeshId: "mesh-1",
      approverNodeId: "node-a",
      requestId: VALID_REQUEST_ID_22,
      nowMs: BASE_NOW_MS,
    };

    expect(() => buildMeshJoinQrUri({ ...baseInput, ttlSec: 60 })).not.toThrow();
    expect(() => buildMeshJoinQrUri({ ...baseInput, ttlSec: 120 })).not.toThrow();
    expect(() => buildMeshJoinQrUri({ ...baseInput, ttlSec: 59 })).toThrow();
    expect(() => buildMeshJoinQrUri({ ...baseInput, ttlSec: 121 })).toThrow();
    expect(() =>
      buildMeshJoinQrUri({ ...baseInput, expSec: BASE_NOW_SEC + 59 }),
    ).toThrow();
    expect(() =>
      buildMeshJoinQrUri({ ...baseInput, expSec: BASE_NOW_SEC + 121 }),
    ).toThrow();
  });

  it("rejects secret or verification digit parameters on both build and parse (T1)", () => {
    const forbiddenKeys = [
      "token",
      "jwt",
      "assertion",
      "secret",
      "psk",
      "roomKey",
      "verifyCode",
      "code",
      "numberMatch",
    ];

    for (const key of forbiddenKeys) {
      const badInput: Parameters<typeof buildMeshJoinQrUri>[0] & Record<string, unknown> = {
        joinChallenge: VALID_CHALLENGE_22,
        newDevicePubKeyHash: VALID_PUBKEY_HASH_43,
        targetMeshId: "mesh-1",
        approverNodeId: "node-a",
        requestId: VALID_REQUEST_ID_22,
        nowMs: BASE_NOW_MS,
        [key]: "123456",
      };
      expect(() => buildMeshJoinQrUri(badInput)).toThrow(/Forbidden/);

      const uriWithSecret =
        `goat2-approve:mesh/v1?c=${VALID_CHALLENGE_22}&p=${VALID_PUBKEY_HASH_43}` +
        `&m=mesh-1&a=node-a&r=${VALID_REQUEST_ID_22}&e=${BASE_NOW_SEC + 90}&${key}=123456`;
      const parsed = parseMeshJoinQrUri(uriWithSecret, BASE_NOW_MS);
      expect(parsed.ok).toBe(false);
      if (!parsed.ok) {
        expect(parsed.kind).toBe("invalid");
        expect(parsed.reason).toContain("Forbidden");
      }
    }
  });

  it("rejects invalid base64url lengths, expired QRs, and TTL > 125s on parse", () => {
    const shortChallenge =
      `goat2-approve:mesh/v1?c=tooshort&p=${VALID_PUBKEY_HASH_43}` +
      `&m=mesh-1&a=node-a&r=${VALID_REQUEST_ID_22}&e=${BASE_NOW_SEC + 90}`;
    expect(parseMeshJoinQrUri(shortChallenge, BASE_NOW_MS)).toMatchObject({
      ok: false,
      kind: "invalid",
    });

    const badPubHash =
      `goat2-approve:mesh/v1?c=${VALID_CHALLENGE_22}&p=short` +
      `&m=mesh-1&a=node-a&r=${VALID_REQUEST_ID_22}&e=${BASE_NOW_SEC + 90}`;
    expect(parseMeshJoinQrUri(badPubHash, BASE_NOW_MS)).toMatchObject({
      ok: false,
      kind: "invalid",
    });

    const shortReq =
      `goat2-approve:mesh/v1?c=${VALID_CHALLENGE_22}&p=${VALID_PUBKEY_HASH_43}` +
      `&m=mesh-1&a=node-a&r=short_11chr&e=${BASE_NOW_SEC + 90}`;
    expect(parseMeshJoinQrUri(shortReq, BASE_NOW_MS)).toMatchObject({
      ok: false,
      kind: "invalid",
    });

    const validUri = buildMeshJoinQrUri({
      joinChallenge: VALID_CHALLENGE_22,
      newDevicePubKeyHash: VALID_PUBKEY_HASH_43,
      targetMeshId: "mesh-1",
      approverNodeId: "node-a",
      requestId: VALID_REQUEST_ID_22,
      nowMs: BASE_NOW_MS,
      ttlSec: 90,
    });

    // Exactly at expiry second => expired
    expect(parseMeshJoinQrUri(validUri, (BASE_NOW_SEC + 90) * 1000)).toMatchObject({
      ok: false,
      kind: "expired",
      expSec: BASE_NOW_SEC + 90,
    });

    // Excess TTL > 125s => invalid
    const excessiveTtlUri =
      `goat2-approve:mesh/v1?c=${VALID_CHALLENGE_22}&p=${VALID_PUBKEY_HASH_43}` +
      `&m=mesh-1&a=node-a&r=${VALID_REQUEST_ID_22}&e=${BASE_NOW_SEC + 126}`;
    expect(parseMeshJoinQrUri(excessiveTtlUri, BASE_NOW_MS)).toMatchObject({
      ok: false,
      kind: "invalid",
    });

    // Within 125s skew allowance => valid
    const skewTtlUri =
      `goat2-approve:mesh/v1?c=${VALID_CHALLENGE_22}&p=${VALID_PUBKEY_HASH_43}` +
      `&m=mesh-1&a=node-a&r=${VALID_REQUEST_ID_22}&e=${BASE_NOW_SEC + 125}`;
    expect(parseMeshJoinQrUri(skewTtlUri, BASE_NOW_MS).ok).toBe(true);
  });

  it("rejects goat2:// scheme, // authority, fragments, and duplicate query parameters", () => {
    const query = `c=${VALID_CHALLENGE_22}&p=${VALID_PUBKEY_HASH_43}&m=mesh-1&a=node-a&r=${VALID_REQUEST_ID_22}&e=${BASE_NOW_SEC + 90}`;
    expect(parseMeshJoinQrUri(`goat2://mesh/v1?${query}`, BASE_NOW_MS).ok).toBe(false);
    expect(parseMeshJoinQrUri(`goat2-approve://mesh/v1?${query}`, BASE_NOW_MS).ok).toBe(false);
    expect(parseMeshJoinQrUri(`goat2-approve:mesh/v1?${query}#frag`, BASE_NOW_MS).ok).toBe(false);
    expect(parseMeshJoinQrUri(`goat2-approve:mesh/v1?${query}&m=mesh-2`, BASE_NOW_MS).ok).toBe(
      false,
    );
  });
});

describe("qrApproval Temp Web Origin allowlist & QR URI (T1, T3)", () => {
  it("accepts only canonical production/nightly HTTPS origins by default", () => {
    for (const origin of TEMP_WEB_ALLOWED_ORIGINS) {
      expect(validateTempWebOrigin(origin)).toEqual({ ok: true, origin });
      expect(isAllowedTempWebOrigin(origin)).toBe(true);
    }

    const rejectedOrigins = [
      "http://app.trygoat.ai",
      "http://nightly.app.trygoat.ai",
      "javascript:alert(1)",
      "data:text/html,hi",
      "https://app.trygoat.ai.evil.com",
      "https://evil-app.trygoat.ai",
      "https://app.trygoat.ai/",
      "https://app.trygoat.ai:443",
      "https://app.trygoat.ai/login",
      "https://app.trygoat.ai?next=/",
      "https://app.trygoat.ai#hash",
      "https://user@app.trygoat.ai",
      "https://user:pass@app.trygoat.ai",
      "http://localhost:5173",
      "http://127.0.0.1:4173",
    ];

    for (const origin of rejectedOrigins) {
      expect(validateTempWebOrigin(origin).ok, origin).toBe(false);
      expect(isAllowedTempWebOrigin(origin), origin).toBe(false);
    }
  });

  it("allows explicit loopback origins only when allowLoopbackForTests is true", () => {
    expect(
      validateTempWebOrigin("http://127.0.0.1:4173", { allowLoopbackForTests: true }),
    ).toEqual({
      ok: true,
      origin: "http://127.0.0.1:4173",
    });
    expect(
      validateTempWebOrigin("http://localhost:5173", { allowLoopbackForTests: true }),
    ).toEqual({
      ok: true,
      origin: "http://localhost:5173",
    });
    expect(
      validateTempWebOrigin("http://[::1]:5173", { allowLoopbackForTests: true }),
    ).toEqual({
      ok: true,
      origin: "http://[::1]:5173",
    });
    expect(
      validateTempWebOrigin("http://127.0.0.1:5173/path", { allowLoopbackForTests: true }).ok,
    ).toBe(false);
    expect(
      validateTempWebOrigin("http://127.0.0.1:99999", { allowLoopbackForTests: true }).ok,
    ).toBe(false);
    expect(
      validateTempWebOrigin("https://app.trygoat.ai.evil.com", { allowLoopbackForTests: true }).ok,
    ).toBe(false);
  });

  it("builds and parses a valid Scenario 2 QR URI with 60s default TTL", () => {
    const uri = buildTempWebQrUri({
      qrSessionId: VALID_SESSION_ID_22,
      nonce: VALID_NONCE_22,
      webPubKeyHash: VALID_PUBKEY_HASH_43,
      origin: "https://app.trygoat.ai",
      nowMs: BASE_NOW_MS,
    });

    expect(uri).toBe(
      `goat2-approve:web/v1?s=${VALID_SESSION_ID_22}&n=${VALID_NONCE_22}&p=${VALID_PUBKEY_HASH_43}&o=https%3A%2F%2Fapp.trygoat.ai&e=${BASE_NOW_SEC + 60}`,
    );

    const parsed = parseTempWebQrUri(uri, BASE_NOW_MS);
    expect(parsed).toEqual({
      ok: true,
      payload: {
        kind: "temp_web",
        qrSessionId: VALID_SESSION_ID_22,
        nonce: VALID_NONCE_22,
        webPubKeyHash: VALID_PUBKEY_HASH_43,
        origin: "https://app.trygoat.ai",
        expSec: BASE_NOW_SEC + 60,
        raw: uri,
      },
    });
  });

  it("enforces 1..=60s build TTL, <=65s parse TTL, and rejects forbidden params or spoofed origins", () => {
    const baseInput = {
      qrSessionId: VALID_SESSION_ID_22,
      nonce: VALID_NONCE_22,
      webPubKeyHash: VALID_PUBKEY_HASH_43,
      origin: "https://nightly.app.trygoat.ai",
      nowMs: BASE_NOW_MS,
    };

    expect(() => buildTempWebQrUri({ ...baseInput, ttlSec: 1 })).not.toThrow();
    expect(() => buildTempWebQrUri({ ...baseInput, ttlSec: 60 })).not.toThrow();
    expect(() => buildTempWebQrUri({ ...baseInput, ttlSec: 0 })).toThrow();
    expect(() => buildTempWebQrUri({ ...baseInput, ttlSec: 61 })).toThrow();

    for (const badOrigin of [
      "http://app.trygoat.ai",
      "javascript:alert(1)",
      "https://app.trygoat.ai.evil.com",
      "https://app.trygoat.ai/callback",
    ]) {
      expect(() => buildTempWebQrUri({ ...baseInput, origin: badOrigin })).toThrow();
      const spoofedUri =
        `goat2-approve:web/v1?s=${VALID_SESSION_ID_22}&n=${VALID_NONCE_22}&p=${VALID_PUBKEY_HASH_43}` +
        `&o=${encodeURIComponent(badOrigin)}&e=${BASE_NOW_SEC + 60}`;
      expect(parseTempWebQrUri(spoofedUri, BASE_NOW_MS)).toMatchObject({
        ok: false,
        kind: "invalid",
      });
    }

    for (const key of ["token", "jwt", "assertion", "secret", "numberMatch", "code"]) {
      const badInput: Parameters<typeof buildTempWebQrUri>[0] & Record<string, unknown> = {
        ...baseInput,
        [key]: "42",
      };
      expect(() => buildTempWebQrUri(badInput)).toThrow(/Forbidden/);

      const uriWithSecret =
        `goat2-approve:web/v1?s=${VALID_SESSION_ID_22}&n=${VALID_NONCE_22}&p=${VALID_PUBKEY_HASH_43}` +
        `&o=https%3A%2F%2Fapp.trygoat.ai&e=${BASE_NOW_SEC + 60}&${key}=42`;
      expect(parseTempWebQrUri(uriWithSecret, BASE_NOW_MS)).toMatchObject({
        ok: false,
        kind: "invalid",
      });
    }

    const excessiveTtlUri =
      `goat2-approve:web/v1?s=${VALID_SESSION_ID_22}&n=${VALID_NONCE_22}&p=${VALID_PUBKEY_HASH_43}` +
      `&o=https%3A%2F%2Fapp.trygoat.ai&e=${BASE_NOW_SEC + 66}`;
    expect(parseTempWebQrUri(excessiveTtlUri, BASE_NOW_MS)).toMatchObject({
      ok: false,
      kind: "invalid",
    });

    const validUri = buildTempWebQrUri(baseInput);
    expect(parseTempWebQrUri(validUri, (BASE_NOW_SEC + 60) * 1000)).toMatchObject({
      ok: false,
      kind: "expired",
      expSec: BASE_NOW_SEC + 60,
    });
  });
});

describe("classifyApproveQrPayload", () => {
  it("classifies mesh_join, temp_web, expired, invalid, and non-approval payloads", () => {
    const meshUri = buildMeshJoinQrUri({
      joinChallenge: VALID_CHALLENGE_22,
      newDevicePubKeyHash: VALID_PUBKEY_HASH_43,
      targetMeshId: "mesh-1",
      approverNodeId: "node-a",
      requestId: VALID_REQUEST_ID_22,
      nowMs: BASE_NOW_MS,
    });
    const webUri = buildTempWebQrUri({
      qrSessionId: VALID_SESSION_ID_22,
      nonce: VALID_NONCE_22,
      webPubKeyHash: VALID_PUBKEY_HASH_43,
      origin: "https://app.trygoat.ai",
      nowMs: BASE_NOW_MS,
    });

    expect(classifyApproveQrPayload(meshUri, BASE_NOW_MS)).toMatchObject({
      kind: "mesh_join",
      payload: { targetMeshId: "mesh-1" },
    });
    expect(classifyApproveQrPayload(webUri, BASE_NOW_MS)).toMatchObject({
      kind: "temp_web",
      payload: { origin: "https://app.trygoat.ai" },
    });
    expect(classifyApproveQrPayload(meshUri, (BASE_NOW_SEC + 90) * 1000)).toMatchObject({
      kind: "expired",
      target: "mesh_join",
    });
    expect(classifyApproveQrPayload(webUri, (BASE_NOW_SEC + 60) * 1000)).toMatchObject({
      kind: "expired",
      target: "temp_web",
    });
    expect(classifyApproveQrPayload("goat2-approve:unknown/v1?x=1", BASE_NOW_MS)).toMatchObject({
      kind: "invalid",
    });
    expect(classifyApproveQrPayload("goat2://approve?c=abc", BASE_NOW_MS)).toMatchObject({
      kind: "invalid",
    });
    expect(classifyApproveQrPayload("goat2://pair?pen=abc", BASE_NOW_MS)).toBeNull();
    expect(classifyApproveQrPayload("https://app.trygoat.ai", BASE_NOW_MS)).toBeNull();
    expect(classifyApproveQrPayload("", BASE_NOW_MS)).toBeNull();
  });
});

describe("Canonical lp binary transcripts & golden vectors", () => {
  it("encodes lp() and uint64BE() accurately including multi-byte UTF-8", () => {
    expect(Array.from(lp(""))).toEqual([0, 0, 0, 0]);
    expect(Array.from(lp("abc"))).toEqual([0, 0, 0, 3, 0x61, 0x62, 0x63]);
    // "한" is 3 UTF-8 bytes: 0xed 0x95 0x9c
    expect(Array.from(lp("한"))).toEqual([0, 0, 0, 3, 0xed, 0x95, 0x9c]);

    expect(Array.from(uint64BE(0))).toEqual([0, 0, 0, 0, 0, 0, 0, 0]);
    expect(Array.from(uint64BE(0x0102_0304_0506))).toEqual([
      0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06,
    ]);
    expect(Array.from(uint64BE(Number.MAX_SAFE_INTEGER))).toEqual([
      0x00, 0x1f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    ]);

    expect(() => uint64BE(-1)).toThrow(RangeError);
    expect(() => uint64BE(1.5)).toThrow(RangeError);
    expect(() => uint64BE(Number.MAX_SAFE_INTEGER + 1)).toThrow(RangeError);
  });

  it("computes computeDevicePubKeyHashBase64Url matching SHA-256(signPub || 0x00 || noisePub)", () => {
    const signPub = makeBytes32(0x10);
    const noisePub = makeBytes32(0x40);
    const hashB64 = computeDevicePubKeyHashBase64Url(signPub, noisePub);

    expect(hashB64).toHaveLength(43);
    expect(hashB64).toBe(
      sha256Base64Url(Buffer.concat([Buffer.from(signPub), Buffer.from([0x00]), Buffer.from(noisePub)])),
    );
    expect(hashB64).toBe("dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI");
  });

  it("produces deterministic golden vectors for PhoneBindPairV1 and PhoneBindSessionV1", () => {
    const noisePub = makeBytes32(0x01);
    const handshakeHash = makeBytes32(0x21);
    const signPub = makeBytes32(0x41);

    const pairBytes = buildPhoneBindPairV1Transcript(noisePub, handshakeHash, signPub);
    expect(pairBytes.length).toBe(25 + 32 + 32 + 32);
    expect(Buffer.from(pairBytes.subarray(0, 25)).toString("utf8")).toBe(
      "goat2-phone-bind-pair/v1\x00",
    );
    const expectedPair = Buffer.concat([
      Buffer.from("goat2-phone-bind-pair/v1\x00", "utf8"),
      Buffer.from(noisePub),
      Buffer.from(handshakeHash),
      Buffer.from(signPub),
    ]);
    expect(Buffer.from(pairBytes)).toEqual(expectedPair);
    expect(sha256Hex(pairBytes)).toBe(
      "01c13c8cb542fab4b7ee4b5a13c1f326df29d02077bb508c62c082c4ca7f44e3",
    );

    const sessionBytes = buildPhoneBindSessionV1Transcript(
      "mesh-golden-1",
      "phone-golden-1",
      7,
      noisePub,
      signPub,
    );
    expect(Buffer.from(sessionBytes.subarray(0, 28)).toString("utf8")).toBe(
      "goat2-phone-bind-session/v1\x00",
    );
    const expectedSession = Buffer.concat([
      Buffer.from("goat2-phone-bind-session/v1\x00", "utf8"),
      refLp("mesh-golden-1"),
      refLp("phone-golden-1"),
      refUint64BE(7),
      Buffer.from(noisePub),
      Buffer.from(signPub),
    ]);
    expect(Buffer.from(sessionBytes)).toEqual(expectedSession);
    expect(sha256Hex(sessionBytes)).toBe(
      "a7c5e0a30d675c6aed92eb193c8922192393ee866a3204bf6ab0719e3350744c",
    );
  });

  it("produces deterministic golden vector for MeshJoinApproveV1 and prevents delimiter ambiguity", () => {
    const newSignPub = makeBytes32(0x11);
    const newNoisePub = makeBytes32(0x31);
    const approverSignPub = makeBytes32(0x51);

    const transcript = buildMeshJoinApproveV1Transcript({
      meshId: "mesh-golden-1",
      accountId: "acct-golden-1",
      approverNodeId: "node-approver-1",
      requestId: VALID_REQUEST_ID_22,
      joinChallenge: VALID_CHALLENGE_22,
      qrExpiresAtMs: 1_765_497_690_000,
      newDeviceSignPub: newSignPub,
      newDeviceNoisePub: newNoisePub,
      hostFingerprint: "fp-sha256-deadbeef",
      verifyCode: "482913",
      approverPhoneId: "phone-golden-1",
      approverSignPub,
      approvedAtMs: 1_765_497_642_123,
    });

    expect(Buffer.from(transcript.subarray(0, 22)).toString("utf8")).toBe(
      "goat2-qr-mesh-join/v1\x00",
    );
    const expectedMesh = Buffer.concat([
      Buffer.from("goat2-qr-mesh-join/v1\x00", "utf8"),
      refLp("mesh-golden-1"),
      refLp("acct-golden-1"),
      refLp("node-approver-1"),
      refLp(VALID_REQUEST_ID_22),
      refLp(VALID_CHALLENGE_22),
      refUint64BE(1_765_497_690_000),
      Buffer.from(newSignPub),
      Buffer.from(newNoisePub),
      refLp("fp-sha256-deadbeef"),
      refLp("482913"),
      refLp("phone-golden-1"),
      Buffer.from(approverSignPub),
      refUint64BE(1_765_497_642_123),
    ]);
    expect(Buffer.from(transcript)).toEqual(expectedMesh);
    expect(sha256Hex(transcript)).toBe(
      "28bab026022fde730ce008f1131dc13ab9450bd0ec2aaf77ed48b5b3978bbf02",
    );

    // Prefix-collision resistance via length-prefixed encoding:
    // ("ab", "c") must differ from ("a", "bc")
    const a = buildMeshJoinApproveV1Transcript({
      meshId: "ab",
      accountId: "c",
      approverNodeId: "n",
      requestId: VALID_REQUEST_ID_22,
      joinChallenge: VALID_CHALLENGE_22,
      qrExpiresAtMs: 1_765_497_690_000,
      newDeviceSignPub: newSignPub,
      newDeviceNoisePub: newNoisePub,
      hostFingerprint: "fp",
      verifyCode: "123456",
      approverPhoneId: "p",
      approverSignPub,
      approvedAtMs: 1_765_497_642_123,
    });
    const b = buildMeshJoinApproveV1Transcript({
      meshId: "a",
      accountId: "bc",
      approverNodeId: "n",
      requestId: VALID_REQUEST_ID_22,
      joinChallenge: VALID_CHALLENGE_22,
      qrExpiresAtMs: 1_765_497_690_000,
      newDeviceSignPub: newSignPub,
      newDeviceNoisePub: newNoisePub,
      hostFingerprint: "fp",
      verifyCode: "123456",
      approverPhoneId: "p",
      approverSignPub,
      approvedAtMs: 1_765_497_642_123,
    });
    expect(sha256Hex(a)).not.toBe(sha256Hex(b));
  });

  it("produces deterministic golden vector for TempWebGrantV1 and enforces 32-byte keys", () => {
    const webSignPub = makeBytes32(0x71);
    const webNoisePub = makeBytes32(0x91);
    const approverSignPub = makeBytes32(0xb1);

    const transcript = buildTempWebGrantV1Transcript({
      accountId: "acct-golden-1",
      meshId: "mesh-golden-1",
      targetNodeId: "node-target-1",
      grantId: "grant-golden-1",
      sessionId: VALID_SESSION_ID_22,
      nonce: VALID_NONCE_22,
      origin: "https://app.trygoat.ai",
      webSignPub,
      webNoisePub,
      issuedAtMs: 1_765_497_600_000,
      expiresAtMs: 1_765_504_800_000,
      idleTimeoutMs: 1_800_000,
      approverPhoneId: "phone-golden-1",
      approverSignPub,
    });

    expect(Buffer.from(transcript.subarray(0, 24)).toString("utf8")).toBe(
      "goat2-temp-web-grant/v1\x00",
    );
    const expectedWeb = Buffer.concat([
      Buffer.from("goat2-temp-web-grant/v1\x00", "utf8"),
      refLp("acct-golden-1"),
      refLp("mesh-golden-1"),
      refLp("node-target-1"),
      refLp("grant-golden-1"),
      refLp(VALID_SESSION_ID_22),
      refLp(VALID_NONCE_22),
      refLp("https://app.trygoat.ai"),
      Buffer.from(webSignPub),
      Buffer.from(webNoisePub),
      refLp("temporary_web_session"),
      refUint64BE(1_765_497_600_000),
      refUint64BE(1_765_504_800_000),
      refUint64BE(1_800_000),
      refLp("phone-golden-1"),
      Buffer.from(approverSignPub),
    ]);
    expect(Buffer.from(transcript)).toEqual(expectedWeb);
    expect(sha256Hex(transcript)).toBe(
      "d8dfa2a87b5b76725ade89cb2cb23e9dea5c538f57c97313b8361d8626e66c69",
    );

    expect(() =>
      buildPhoneBindPairV1Transcript(new Uint8Array(31), makeBytes32(1), makeBytes32(2)),
    ).toThrow(RangeError);
    expect(() =>
      buildTempWebGrantV1Transcript({
        accountId: "acct",
        meshId: "mesh",
        targetNodeId: "node",
        grantId: "grant",
        sessionId: VALID_SESSION_ID_22,
        nonce: VALID_NONCE_22,
        origin: "https://app.trygoat.ai",
        webSignPub: new Uint8Array(16),
        webNoisePub,
        issuedAtMs: 1,
        expiresAtMs: 2,
        idleTimeoutMs: 3,
        approverPhoneId: "phone",
        approverSignPub,
      }),
    ).toThrow(RangeError);
  });

  it("rejects malformed URI edge cases (missing/unknown params, unencoded +, bad % escape)", () => {
    const validMesh = buildMeshJoinQrUri({
      joinChallenge: VALID_CHALLENGE_22,
      newDevicePubKeyHash: VALID_PUBKEY_HASH_43,
      targetMeshId: "mesh-1",
      approverNodeId: "node-a",
      requestId: VALID_REQUEST_ID_22,
      nowMs: BASE_NOW_MS,
    });
    expect(parseMeshJoinQrUri(`${validMesh}&extra=1`, BASE_NOW_MS)).toMatchObject({
      ok: false,
      kind: "invalid",
    });
    expect(parseMeshJoinQrUri(validMesh.replace(`&r=${VALID_REQUEST_ID_22}`, ""), BASE_NOW_MS)).toMatchObject({
      ok: false,
      kind: "invalid",
    });
    expect(parseMeshJoinQrUri(validMesh.replace("mesh-1", "mesh+1"), BASE_NOW_MS)).toMatchObject({
      ok: false,
      kind: "invalid",
    });
    expect(parseMeshJoinQrUri(validMesh.replace("mesh-1", "mesh%ZZ1"), BASE_NOW_MS)).toMatchObject({
      ok: false,
      kind: "invalid",
    });
    expect(parseMeshJoinQrUri(validMesh.replace("mesh-1", "mesh 1"), BASE_NOW_MS)).toMatchObject({
      ok: false,
      kind: "invalid",
    });
  });
});
