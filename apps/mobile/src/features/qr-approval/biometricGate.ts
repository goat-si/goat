// Biometric-gated Ed25519 approval signing wrappers over `@goat/mobile-pen-native`.
// Hermes-safe: zero global `crypto`, `structuredClone`, `URL.parse`, or `Intl.PluralRules`.
import type {
  ApprovalBiometricProtection,
  ApprovalSigningKeyStatus,
  getApprovalSigningKeyStatus,
  provisionApprovalSigningKey,
  signApprovalTranscript,
} from "@goat/mobile-pen-native";
import {
  TEMP_WEB_SESSION_SCOPE,
  buildMeshJoinApproveV1Transcript,
  buildPhoneBindSessionV1Transcript,
  buildTempWebGrantV1Transcript,
  computeDevicePubKeyHashBase64Url,
} from "@goat2/shared/qrApproval";
import { loadPenNative } from "../../native/lazyNativeModules";

const BASE64URL_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const BASE64URL_LOOKUP = (() => {
  const table = new Int16Array(128).fill(-1);
  for (let i = 0; i < BASE64URL_ALPHABET.length; i += 1) {
    table[BASE64URL_ALPHABET.charCodeAt(i)] = i;
  }
  return table;
})();

export function encodeBase64Url(bytes: Uint8Array): string {
  const out: string[] = [];
  let i = 0;
  while (i + 2 < bytes.length) {
    const n = ((bytes[i] ?? 0) << 16) | ((bytes[i + 1] ?? 0) << 8) | (bytes[i + 2] ?? 0);
    out.push(
      BASE64URL_ALPHABET.charAt((n >>> 18) & 63),
      BASE64URL_ALPHABET.charAt((n >>> 12) & 63),
      BASE64URL_ALPHABET.charAt((n >>> 6) & 63),
      BASE64URL_ALPHABET.charAt(n & 63),
    );
    i += 3;
  }
  const remaining = bytes.length - i;
  if (remaining === 1) {
    const b0 = bytes[i] ?? 0;
    out.push(BASE64URL_ALPHABET.charAt((b0 >>> 2) & 63), BASE64URL_ALPHABET.charAt((b0 << 4) & 63));
  } else if (remaining === 2) {
    const n = ((bytes[i] ?? 0) << 8) | (bytes[i + 1] ?? 0);
    out.push(
      BASE64URL_ALPHABET.charAt((n >>> 10) & 63),
      BASE64URL_ALPHABET.charAt((n >>> 4) & 63),
      BASE64URL_ALPHABET.charAt((n << 2) & 63),
    );
  }
  return out.join("");
}

export function decodeBase64Url(raw: string): Uint8Array {
  const clean = raw.trim().replace(/=+$/, "");
  if (clean.length === 0 || clean.length % 4 === 1) {
    throw new Error("Invalid base64url encoding");
  }
  const outLen = Math.floor((clean.length * 3) / 4);
  const out = new Uint8Array(outLen);
  let outIdx = 0;
  let i = 0;
  while (i < clean.length) {
    const c0 = clean.charCodeAt(i);
    const c1 = clean.charCodeAt(i + 1);
    const v0 = c0 < 128 ? (BASE64URL_LOOKUP[c0] ?? -1) : -1;
    const v1 = c1 < 128 ? (BASE64URL_LOOKUP[c1] ?? -1) : -1;
    if (v0 < 0 || v1 < 0) throw new Error("Invalid base64url character");
    const c2 = i + 2 < clean.length ? clean.charCodeAt(i + 2) : -1;
    const c3 = i + 3 < clean.length ? clean.charCodeAt(i + 3) : -1;
    const v2 = c2 >= 0 ? (c2 < 128 ? (BASE64URL_LOOKUP[c2] ?? -1) : -1) : -1;
    const v3 = c3 >= 0 ? (c3 < 128 ? (BASE64URL_LOOKUP[c3] ?? -1) : -1) : -1;
    if ((c2 >= 0 && v2 < 0) || (c3 >= 0 && v3 < 0)) {
      throw new Error("Invalid base64url character");
    }
    const triple = (v0 << 18) | (v1 << 12) | ((v2 >= 0 ? v2 : 0) << 6) | (v3 >= 0 ? v3 : 0);
    out[outIdx++] = (triple >>> 16) & 0xff;
    if (v2 >= 0 && outIdx < outLen) out[outIdx++] = (triple >>> 8) & 0xff;
    if (v3 >= 0 && outIdx < outLen) out[outIdx++] = triple & 0xff;
    i += 4;
  }
  return out;
}

/** Pen Go mints 6-digit verify codes as `"DDD DDD"`; normalize typed digits to match. */
export function normalizeMeshVerifyCode(rawInput: string): string | null {
  const digits = rawInput.replace(/\D+/g, "");
  if (digits.length !== 6) return null;
  return `${digits.slice(0, 3)} ${digits.slice(3, 6)}`;
}

/** Verifies `SHA-256(signPub32 || 0x00 || noisePub32)` matches the QR's pinned hash. */
export function verifyPubKeyHashMatches(
  signPubBase64Url: string,
  noisePubBase64Url: string,
  expectedHashBase64Url: string,
): boolean {
  try {
    const signPub32 = decodeBase64Url(signPubBase64Url);
    const noisePub32 = decodeBase64Url(noisePubBase64Url);
    return computeDevicePubKeyHashBase64Url(signPub32, noisePub32) === expectedHashBase64Url;
  } catch {
    return false;
  }
}

export interface BiometricGateDeps {
  readonly getApprovalSigningKeyStatus?: typeof getApprovalSigningKeyStatus;
  readonly provisionApprovalSigningKey?: typeof provisionApprovalSigningKey;
  readonly signApprovalTranscript?: typeof signApprovalTranscript;
}

export async function getBiometricApprovalKeyStatus(
  deps?: BiometricGateDeps,
): Promise<ApprovalSigningKeyStatus> {
  const getStatus =
    deps?.getApprovalSigningKeyStatus ?? (await loadPenNative()).getApprovalSigningKeyStatus;
  return getStatus();
}

export async function ensureBiometricApprovalKeyProvisioned(
  reason: string,
  deps?: BiometricGateDeps,
): Promise<{ readonly signPub: string; readonly biometricProtection: ApprovalBiometricProtection }> {
  const getStatus =
    deps?.getApprovalSigningKeyStatus ?? (await loadPenNative()).getApprovalSigningKeyStatus;
  const status = await getStatus();
  if (status.provisioned && status.signPub) {
    return {
      signPub: status.signPub,
      biometricProtection: status.biometricProtection,
    };
  }
  const provision =
    deps?.provisionApprovalSigningKey ?? (await loadPenNative()).provisionApprovalSigningKey;
  return provision(reason);
}

export async function signPhoneBindSessionProof(
  params: {
    readonly meshId: string;
    readonly phoneId: string;
    readonly pairingGen: number;
    readonly noisePubBase64Url: string;
    readonly reason: string;
  },
  deps?: BiometricGateDeps,
): Promise<{
  readonly signPub: string;
  readonly proof: string;
  readonly biometricProtection: ApprovalBiometricProtection;
}> {
  const provisioned = await ensureBiometricApprovalKeyProvisioned(params.reason, deps);
  const transcript = buildPhoneBindSessionV1Transcript(
    params.meshId,
    params.phoneId,
    params.pairingGen,
    decodeBase64Url(params.noisePubBase64Url),
    decodeBase64Url(provisioned.signPub),
  );
  const sign = deps?.signApprovalTranscript ?? (await loadPenNative()).signApprovalTranscript;
  const signed = await sign(encodeBase64Url(transcript), params.reason);
  return {
    signPub: signed.signPub,
    proof: signed.signature,
    biometricProtection: signed.biometricProtection,
  };
}

export async function signMeshJoinApproval(
  params: {
    readonly meshId: string;
    readonly accountId: string;
    readonly approverNodeId: string;
    readonly requestId: string;
    readonly joinChallenge: string;
    readonly qrExpiresAtMs: number;
    readonly newDeviceSignPub: string;
    readonly newDeviceNoisePub: string;
    readonly hostFingerprint: string;
    readonly verifyCodeDigits: string;
    readonly approverPhoneId: string;
    readonly approvedAtMs: number;
    readonly reason: string;
  },
  deps?: BiometricGateDeps,
): Promise<{
  readonly signature: string;
  readonly approverSignPub: string;
  readonly verifyCode: string;
  readonly biometricProtection: ApprovalBiometricProtection;
}> {
  const normalizedCode = normalizeMeshVerifyCode(params.verifyCodeDigits);
  if (!normalizedCode) {
    throw new Error("Enter the 6-digit verification code shown on the new computer.");
  }
  const provisioned = await ensureBiometricApprovalKeyProvisioned(params.reason, deps);
  const transcript = buildMeshJoinApproveV1Transcript({
    meshId: params.meshId,
    accountId: params.accountId,
    approverNodeId: params.approverNodeId,
    requestId: params.requestId,
    joinChallenge: params.joinChallenge,
    qrExpiresAtMs: params.qrExpiresAtMs,
    newDeviceSignPub: decodeBase64Url(params.newDeviceSignPub),
    newDeviceNoisePub: decodeBase64Url(params.newDeviceNoisePub),
    hostFingerprint: params.hostFingerprint,
    verifyCode: normalizedCode,
    approverPhoneId: params.approverPhoneId,
    approverSignPub: decodeBase64Url(provisioned.signPub),
    approvedAtMs: params.approvedAtMs,
  });
  const sign = deps?.signApprovalTranscript ?? (await loadPenNative()).signApprovalTranscript;
  const signed = await sign(encodeBase64Url(transcript), params.reason);
  return {
    signature: signed.signature,
    approverSignPub: signed.signPub,
    verifyCode: normalizedCode,
    biometricProtection: signed.biometricProtection,
  };
}

export interface TempWebGrantV1Envelope {
  readonly v: 1;
  readonly grantId: string;
  readonly accountId: string;
  readonly meshId: string;
  readonly targetNodeId: string;
  readonly sessionId: string;
  readonly nonce: string;
  readonly origin: string;
  readonly webSignPub: string;
  readonly webNoisePub: string;
  readonly scope: typeof TEMP_WEB_SESSION_SCOPE;
  readonly issuedAtMs: number;
  readonly expiresAtMs: number;
  readonly idleTimeoutMs: number;
  readonly approverPhoneId: string;
  readonly approverSignPub: string;
  readonly browserLabel?: string;
  readonly ipRegion?: string;
  readonly sig: string;
}

export async function signTempWebGrantApproval(
  params: {
    readonly accountId: string;
    readonly meshId: string;
    readonly targetNodeId: string;
    readonly grantId: string;
    readonly sessionId: string;
    readonly nonce: string;
    readonly origin: string;
    readonly webSignPub: string;
    readonly webNoisePub: string;
    readonly issuedAtMs: number;
    readonly expiresAtMs: number;
    readonly idleTimeoutMs: number;
    readonly approverPhoneId: string;
    readonly browserLabel?: string;
    readonly ipRegion?: string;
    readonly reason: string;
  },
  deps?: BiometricGateDeps,
): Promise<{
  readonly grant: TempWebGrantV1Envelope;
  readonly biometricProtection: ApprovalBiometricProtection;
}> {
  const provisioned = await ensureBiometricApprovalKeyProvisioned(params.reason, deps);
  const transcript = buildTempWebGrantV1Transcript({
    accountId: params.accountId,
    meshId: params.meshId,
    targetNodeId: params.targetNodeId,
    grantId: params.grantId,
    sessionId: params.sessionId,
    nonce: params.nonce,
    origin: params.origin,
    webSignPub: decodeBase64Url(params.webSignPub),
    webNoisePub: decodeBase64Url(params.webNoisePub),
    scope: TEMP_WEB_SESSION_SCOPE,
    issuedAtMs: params.issuedAtMs,
    expiresAtMs: params.expiresAtMs,
    idleTimeoutMs: params.idleTimeoutMs,
    approverPhoneId: params.approverPhoneId,
    approverSignPub: decodeBase64Url(provisioned.signPub),
  });
  const sign = deps?.signApprovalTranscript ?? (await loadPenNative()).signApprovalTranscript;
  const signed = await sign(encodeBase64Url(transcript), params.reason);
  return {
    grant: {
      v: 1,
      grantId: params.grantId,
      accountId: params.accountId,
      meshId: params.meshId,
      targetNodeId: params.targetNodeId,
      sessionId: params.sessionId,
      nonce: params.nonce,
      origin: params.origin,
      webSignPub: params.webSignPub,
      webNoisePub: params.webNoisePub,
      scope: TEMP_WEB_SESSION_SCOPE,
      issuedAtMs: params.issuedAtMs,
      expiresAtMs: params.expiresAtMs,
      idleTimeoutMs: params.idleTimeoutMs,
      approverPhoneId: params.approverPhoneId,
      approverSignPub: signed.signPub,
      ...(params.browserLabel ? { browserLabel: params.browserLabel } : {}),
      ...(params.ipRegion ? { ipRegion: params.ipRegion } : {}),
      sig: signed.signature,
    },
    biometricProtection: signed.biometricProtection,
  };
}
