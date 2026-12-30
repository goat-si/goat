import { createHmac } from "node:crypto";
import { describe, expect, it } from "vitest";
import {
  PersistentIdentityStore,
  base64UrlDecode,
  base64UrlEncode,
  buildAuthResponse,
  buildHmacMessage,
  constantTimeEqual,
  decodePairKeyBytes,
  deriveHmacTag,
  describeAuthErrorCode,
  parseStrictPreAuthJson,
  sanitizeProfileLabel,
  validateExtensionId,
  validateInstanceId,
  validateNonce,
  verifyAuthOk,
  type HmacContext,
} from "../auth.ts";
import { FramingError } from "../framing.ts";
import { PROTOCOL_VERSION, type AuthChallengeFrame, type AuthOkFrame } from "../protocol.ts";
import { MemoryStorage } from "./testHelpers.ts";

const VALID_EXT_ID = "abcdefghijklmnopabcdefghijklmnop";
const VALID_INSTANCE_ID = "0123456789abcdef0123456789abcdef";
const TEST_KEY_BYTES = new Uint8Array(32).map((_, i) => (i * 7 + 13) & 0xff);
const TEST_KEY_B64 = base64UrlEncode(TEST_KEY_BYTES);

function nodeHmacBase64Url(key: Uint8Array, msg: string): string {
  return createHmac("sha256", key)
    .update(msg, "utf8")
    .digest("base64")
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/g, "");
}

describe("auth: HMAC-SHA256 transcript parity with Rust chrome_bridge/auth.rs", () => {
  it("matches exact transcript format and Node/Rust SHA-256 HMAC vectors for session, client, and server roles", async () => {
    const ctx: HmacContext = {
      extensionId: VALID_EXT_ID,
      instanceId: VALID_INSTANCE_ID,
      clientNonce: "client_nonce_0123456789abcdef",
      serverNonce: "server_nonce_fedcba9876543210",
      epoch: "abcdef0123456789abcdef0123456789",
    };

    expect(buildHmacMessage(ctx, "client")).toBe(
      `goat2-chrome-bridge-v1|${ctx.extensionId}|${ctx.instanceId}|${ctx.clientNonce}|${ctx.serverNonce}|${ctx.epoch}|client`,
    );

    for (const role of ["session", "client", "server"] as const) {
      const webCryptoTag = await deriveHmacTag(TEST_KEY_BYTES, ctx, role);
      const expectedTag = nodeHmacBase64Url(TEST_KEY_BYTES, buildHmacMessage(ctx, role));
      expect(webCryptoTag).toBe(expectedTag);
      expect(webCryptoTag).not.toContain("=");
      expect(base64UrlDecode(webCryptoTag).byteLength).toBe(32);
    }
  });

  it("builds auth.response and verifies auth.ok serverProof in constant time", async () => {
    const challenge: AuthChallengeFrame = {
      v: PROTOCOL_VERSION,
      t: "auth.challenge",
      hostVersion: "0.2.0",
      epoch: "00112233445566778899aabbccddeeff",
      serverNonce: "srv_nonce_0123456789abcdef012345",
      issuedAtMs: 1_796_970_000_000,
      expiresInMs: 10_000,
      negotiatedCapabilities: ["cdp_flat_session_125", "tab_groups"],
    };
    const clientNonce = "cli_nonce_0123456789abcdef012345";

    const response = await buildAuthResponse({
      pairKeyBytes: TEST_KEY_BYTES,
      extensionId: VALID_EXT_ID,
      instanceId: VALID_INSTANCE_ID,
      clientNonce,
      challenge,
      respondedAtMs: 1_796_970_000_050,
    });

    const ctx: HmacContext = {
      extensionId: VALID_EXT_ID,
      instanceId: VALID_INSTANCE_ID,
      clientNonce,
      serverNonce: challenge.serverNonce,
      epoch: challenge.epoch,
    };
    const serverProof = await deriveHmacTag(TEST_KEY_BYTES, ctx, "server");

    const okFrame: AuthOkFrame = {
      v: PROTOCOL_VERSION,
      t: "auth.ok",
      epoch: challenge.epoch,
      sessionId: response.sessionId,
      profileKey: `chrome:${VALID_INSTANCE_ID.slice(0, 8)}`,
      serverProof,
      maxHostFrameBytes: 900_000,
      chunkThresholdBytes: 786_432,
    };

    expect(
      await verifyAuthOk({
        pairKeyBytes: TEST_KEY_BYTES,
        extensionId: VALID_EXT_ID,
        instanceId: VALID_INSTANCE_ID,
        clientNonce,
        serverNonce: challenge.serverNonce,
        expectedEpoch: challenge.epoch,
        expectedSessionId: response.sessionId,
        okFrame,
      }),
    ).toBe(true);

    // Mismatched epoch fails even if serverProof was signed with the wrong epoch (P1-1)
    const wrongEpoch = "ffeeddccbbaa99887766554433221100";
    const wrongEpochProof = await deriveHmacTag(
      TEST_KEY_BYTES,
      { ...ctx, epoch: wrongEpoch },
      "server",
    );
    expect(
      await verifyAuthOk({
        pairKeyBytes: TEST_KEY_BYTES,
        extensionId: VALID_EXT_ID,
        instanceId: VALID_INSTANCE_ID,
        clientNonce,
        serverNonce: challenge.serverNonce,
        expectedEpoch: challenge.epoch,
        expectedSessionId: response.sessionId,
        okFrame: { ...okFrame, epoch: wrongEpoch, serverProof: wrongEpochProof },
      }),
    ).toBe(false);

    // Tampered serverProof fails
    const badProofBytes = base64UrlDecode(serverProof);
    badProofBytes[0] = (badProofBytes[0] ?? 0) ^ 0x01;
    expect(
      await verifyAuthOk({
        pairKeyBytes: TEST_KEY_BYTES,
        extensionId: VALID_EXT_ID,
        instanceId: VALID_INSTANCE_ID,
        clientNonce,
        serverNonce: challenge.serverNonce,
        expectedEpoch: challenge.epoch,
        expectedSessionId: response.sessionId,
        okFrame: { ...okFrame, serverProof: base64UrlEncode(badProofBytes) },
      }),
    ).toBe(false);

    // Mismatched sessionId fails
    expect(
      await verifyAuthOk({
        pairKeyBytes: TEST_KEY_BYTES,
        extensionId: VALID_EXT_ID,
        instanceId: VALID_INSTANCE_ID,
        clientNonce,
        serverNonce: challenge.serverNonce,
        expectedEpoch: challenge.epoch,
        expectedSessionId: "wrong_session_id",
        okFrame,
      }),
    ).toBe(false);
  });

  it("persists instanceId, default Profile label, and bootstraps pairKey exactly once", async () => {
    const storage = new MemoryStorage();
    const store = new PersistentIdentityStore(storage);

    const first = await store.loadOrCreate();
    expect(validateInstanceId(first.instanceId)).toBe(true);
    expect(first.profileLabel).toBe(`Profile ${first.instanceId.slice(0, 6)}`);
    expect(first.pairKey).toBeNull();

    const persisted = await store.persistBootstrapPairKeyOnce(TEST_KEY_B64, first.instanceId);
    expect(persisted).toBe(TEST_KEY_B64);
    expect(decodePairKeyBytes(persisted)).toEqual(TEST_KEY_BYTES);

    // Subsequent bootstrap attempt does NOT overwrite existing valid pairKey
    const otherKey = base64UrlEncode(new Uint8Array(32).fill(9));
    const second = await store.persistBootstrapPairKeyOnce(otherKey, first.instanceId);
    expect(second).toBe(TEST_KEY_B64);

    // Profile label sanitization strips control chars and falls back when empty
    const savedLabel = await store.saveProfileLabel("  Work\u0007 Profile  ");
    expect(savedLabel).toBe("Work Profile");
    expect(sanitizeProfileLabel("   \n\t ", VALID_INSTANCE_ID)).toBe("Profile 012345");
  });

  it("validates identities, rejects oversize/duplicate-key pre-auth JSON, and describes version errors", () => {
    expect(validateExtensionId(VALID_EXT_ID)).toBe(true);
    expect(validateExtensionId("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz")).toBe(false);
    expect(validateNonce("valid_nonce_12345678")).toBe(true);
    expect(validateNonce("short")).toBe(false);
    expect(constantTimeEqual(new Uint8Array([1, 2, 3]), new Uint8Array([1, 2, 3]))).toBe(true);
    expect(constantTimeEqual(new Uint8Array([1, 2, 3]), new Uint8Array([1, 2, 4]))).toBe(false);
    expect(constantTimeEqual(new Uint8Array([1, 2]), new Uint8Array([1, 2, 0]))).toBe(false);

    expect(() => parseStrictPreAuthJson('{"v":1,"v":2}')).toThrow(FramingError);
    expect(() => parseStrictPreAuthJson(`{"pad":"${"a".repeat(17_000)}"}`)).toThrow(FramingError);

    expect(describeAuthErrorCode("extension_update_required", "")).toMatch(/Update GOAT Browser Bridge/i);
    expect(describeAuthErrorCode("host_update_required", "")).toMatch(/Update your local GOAT/i);
    expect(describeAuthErrorCode("replaced_by_newer_connection", "")).toMatch(/replaced by a newer/i);
  });
});
