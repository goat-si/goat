import { describe, expect, it, vi } from "vite-plus/test";
import {
  buildMeshJoinApproveV1Transcript,
  buildPhoneBindSessionV1Transcript,
  buildTempWebGrantV1Transcript,
  computeDevicePubKeyHashBase64Url,
} from "@goat2/shared/qrApproval";

vi.mock("@goat/mobile-pen-native", () => ({
  getApprovalSigningKeyStatus: vi.fn(),
  provisionApprovalSigningKey: vi.fn(),
  signApprovalTranscript: vi.fn(),
}));

import {
  decodeBase64Url,
  encodeBase64Url,
  normalizeMeshVerifyCode,
  signMeshJoinApproval,
  signPhoneBindSessionProof,
  signTempWebGrantApproval,
  verifyPubKeyHashMatches,
} from "./biometricGate";

describe("biometricGate", () => {
  it("normalizes 6-digit mesh verification codes to Pen Go 'DDD DDD' format", () => {
    expect(normalizeMeshVerifyCode("482917")).toBe("482 917");
    expect(normalizeMeshVerifyCode(" 482 917 ")).toBe("482 917");
    expect(normalizeMeshVerifyCode("48291")).toBeNull();
    expect(normalizeMeshVerifyCode("4829170")).toBeNull();
  });

  it("round-trips base64url encoding and verifies device key hashes", () => {
    const signPub = new Uint8Array(32).fill(0x11);
    const noisePub = new Uint8Array(32).fill(0x22);
    const signPubB64 = encodeBase64Url(signPub);
    const noisePubB64 = encodeBase64Url(noisePub);
    expect(decodeBase64Url(signPubB64)).toEqual(signPub);
    const expectedHash = computeDevicePubKeyHashBase64Url(signPub, noisePub);
    expect(verifyPubKeyHashMatches(signPubB64, noisePubB64, expectedHash)).toBe(true);
    expect(verifyPubKeyHashMatches(signPubB64, noisePubB64, "A".repeat(43))).toBe(false);
  });

  it("signs exact canonical PhoneBindSessionV1, MeshJoinApproveV1, and TempWebGrantV1 transcripts", async () => {
    const approverSignPub = new Uint8Array(32).fill(0x33);
    const approverSignPubB64 = encodeBase64Url(approverSignPub);
    const noisePub = new Uint8Array(32).fill(0x44);
    const noisePubB64 = encodeBase64Url(noisePub);
    const devSignPub = new Uint8Array(32).fill(0x55);
    const devNoisePub = new Uint8Array(32).fill(0x66);
    const fakeSig = "G".repeat(86);

    const signApprovalTranscript = vi.fn(async (transcriptB64: string) => ({
      signature: fakeSig,
      signPub: approverSignPubB64,
      biometricProtection: "ios_keychain_biometry" as const,
      transcriptB64,
    }));

    const deps = {
      getApprovalSigningKeyStatus: vi.fn(async () => ({
        provisioned: true,
        signPub: approverSignPubB64,
        biometricAvailable: true,
        biometricProtection: "ios_keychain_biometry" as const,
      })),
      provisionApprovalSigningKey: vi.fn(),
      signApprovalTranscript,
    };

    await signPhoneBindSessionProof(
      {
        meshId: "mesh_1",
        phoneId: "phone_1",
        pairingGen: 2,
        noisePubBase64Url: noisePubB64,
        reason: "Bind",
      },
      deps,
    );
    const expectedBindTranscript = encodeBase64Url(
      buildPhoneBindSessionV1Transcript("mesh_1", "phone_1", 2, noisePub, approverSignPub),
    );
    expect(signApprovalTranscript).toHaveBeenNthCalledWith(1, expectedBindTranscript, "Bind");

    await signMeshJoinApproval(
      {
        meshId: "mesh_1",
        accountId: "acct_1",
        approverNodeId: "node_a",
        requestId: "req_1234567890ab",
        joinChallenge: "abcdefghijklmnopqrstuv",
        qrExpiresAtMs: 1_765_497_690_000,
        newDeviceSignPub: encodeBase64Url(devSignPub),
        newDeviceNoisePub: encodeBase64Url(devNoisePub),
        hostFingerprint: "8D65 E213",
        verifyCodeDigits: "482917",
        approverPhoneId: "phone_1",
        approvedAtMs: 1_765_497_610_000,
        reason: "Approve mesh",
      },
      deps,
    );
    const expectedMeshTranscript = encodeBase64Url(
      buildMeshJoinApproveV1Transcript({
        meshId: "mesh_1",
        accountId: "acct_1",
        approverNodeId: "node_a",
        requestId: "req_1234567890ab",
        joinChallenge: "abcdefghijklmnopqrstuv",
        qrExpiresAtMs: 1_765_497_690_000,
        newDeviceSignPub: devSignPub,
        newDeviceNoisePub: devNoisePub,
        hostFingerprint: "8D65 E213",
        verifyCode: "482 917",
        approverPhoneId: "phone_1",
        approverSignPub,
        approvedAtMs: 1_765_497_610_000,
      }),
    );
    expect(signApprovalTranscript).toHaveBeenNthCalledWith(2, expectedMeshTranscript, "Approve mesh");

    const granted = await signTempWebGrantApproval(
      {
        accountId: "acct_1",
        meshId: "mesh_1",
        targetNodeId: "node_a",
        grantId: "grant_1234567890ab",
        sessionId: "sess_1234567890",
        nonce: "abcdefghijklmnopqrstuv",
        origin: "https://app.trygoat.ai",
        webSignPub: encodeBase64Url(devSignPub),
        webNoisePub: encodeBase64Url(devNoisePub),
        issuedAtMs: 1_765_497_610_000,
        expiresAtMs: 1_765_504_810_000,
        idleTimeoutMs: 1_800_000,
        approverPhoneId: "phone_1",
        reason: "Approve web",
      },
      deps,
    );
    const expectedWebTranscript = encodeBase64Url(
      buildTempWebGrantV1Transcript({
        accountId: "acct_1",
        meshId: "mesh_1",
        targetNodeId: "node_a",
        grantId: "grant_1234567890ab",
        sessionId: "sess_1234567890",
        nonce: "abcdefghijklmnopqrstuv",
        origin: "https://app.trygoat.ai",
        webSignPub: devSignPub,
        webNoisePub: devNoisePub,
        issuedAtMs: 1_765_497_610_000,
        expiresAtMs: 1_765_504_810_000,
        idleTimeoutMs: 1_800_000,
        approverPhoneId: "phone_1",
        approverSignPub,
      }),
    );
    expect(signApprovalTranscript).toHaveBeenNthCalledWith(3, expectedWebTranscript, "Approve web");
    expect(granted.grant.scope).toBe("temporary_web_session");
    expect(granted.grant.sig).toBe(fakeSig);
  });
});
