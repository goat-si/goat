// The QR approval signing key (goat-native-controls GoatApprovalSigning: iOS Keychain .biometryCurrentSet + CryptoKit,
// Android Keystore AES-256-GCM + BiometricPrompt). Mobile Pen L3-A moved the native code out of the Go-linked GoatPen
// module with the same identifiers, results and error codes, and these wrappers keep the checks GoatPen's JS made.
// A binary without the module (an older native build under a JS update) reports the key unavailable and signs nothing:
// it never provisions a replacement key.
import { loadExpo } from "../../native/lazyNativeModules";

export type ApprovalBiometricProtection =
  | "ios_keychain_biometry"
  | "android_keystore_biometric_aes"
  | "simulator_memory"
  | "unavailable";

export interface ApprovalSigningKeyStatus {
  provisioned: boolean;
  signPub?: string;
  biometricAvailable: boolean;
  biometricProtection: ApprovalBiometricProtection;
}

export interface ProvisionApprovalSigningKeyResult {
  signPub: string;
  biometricProtection: ApprovalBiometricProtection;
}

export interface SignApprovalTranscriptResult {
  signature: string;
  signPub: string;
  biometricProtection: ApprovalBiometricProtection;
}

interface ApprovalSigningNative {
  getApprovalSigningKeyStatus(): Promise<ApprovalSigningKeyStatus>;
  provisionApprovalSigningKey(reason: string): Promise<ProvisionApprovalSigningKeyResult>;
  signApprovalTranscript(transcriptBase64Url: string, reason: string): Promise<SignApprovalTranscriptResult>;
  resetApprovalSigningKey(): Promise<void>;
}

export const APPROVAL_SIGNING_NATIVE_MODULE = "GoatApprovalSigning";
const VALID_B64URL = /^[A-Za-z0-9_-]+$/;

async function approvalNative(): Promise<Partial<ApprovalSigningNative> | null> {
  try {
    const { requireOptionalNativeModule } = await loadExpo();
    return requireOptionalNativeModule<Partial<ApprovalSigningNative>>(APPROVAL_SIGNING_NATIVE_MODULE);
  } catch {
    // No Expo runtime (web, Node).
    return null;
  }
}

function unavailable(): Error {
  return Object.assign(new Error("ERR_APPROVAL_SIGNING_UNAVAILABLE: this build has no approval signing module"), {
    code: "ERR_APPROVAL_SIGNING_UNAVAILABLE",
  });
}

function promptReason(reason: string): string {
  const trimmed = reason.trim();
  if (!trimmed) throw new TypeError("biometric prompt reason is required");
  return trimmed;
}

/** The key's status from OS storage. Never prompts for biometrics or exposes private key material to JS. */
export async function getApprovalSigningKeyStatus(): Promise<ApprovalSigningKeyStatus> {
  const native = await approvalNative();
  if (typeof native?.getApprovalSigningKeyStatus !== "function") {
    return { provisioned: false, biometricAvailable: false, biometricProtection: "unavailable" };
  }
  return native.getApprovalSigningKeyStatus();
}

/** Provisions a fresh Ed25519 approval signing key inside native OS biometric storage. */
export async function provisionApprovalSigningKey(reason: string): Promise<ProvisionApprovalSigningKeyResult> {
  const trimmed = promptReason(reason);
  const native = await approvalNative();
  if (typeof native?.provisionApprovalSigningKey !== "function") throw unavailable();
  return native.provisionApprovalSigningKey(trimmed);
}

/** Signs a canonical approval transcript in native code after OS biometric confirmation; the seed never reaches JS. */
export async function signApprovalTranscript(
  transcriptBase64Url: string,
  reason: string,
): Promise<SignApprovalTranscriptResult> {
  if (typeof transcriptBase64Url !== "string" || transcriptBase64Url.length === 0) {
    throw new TypeError("transcriptBase64Url must be non-empty base64url");
  }
  if (!VALID_B64URL.test(transcriptBase64Url) || transcriptBase64Url.length % 4 === 1) {
    throw new TypeError("invalid base64url transcriptBase64Url");
  }
  const trimmed = promptReason(reason);
  const native = await approvalNative();
  if (typeof native?.signApprovalTranscript !== "function") throw unavailable();
  return native.signApprovalTranscript(transcriptBase64Url, trimmed);
}

/** Deletes the approval signing key (e.g. for re-pairing rotation). */
export async function resetApprovalSigningKey(): Promise<void> {
  const native = await approvalNative();
  if (typeof native?.resetApprovalSigningKey !== "function") return;
  await native.resetApprovalSigningKey();
}
