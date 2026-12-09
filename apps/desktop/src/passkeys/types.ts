export const MAC_PASSKEY_BRIDGE_VERSION = 1;

export const MAX_PASSKEY_BRIDGE_MESSAGE_BYTES = 64 * 1024;

export const MIN_PASSKEY_TIMEOUT_MS = 5_000;
export const MAX_PASSKEY_TIMEOUT_MS = 300_000;

export type PasskeyPlatform = "mac_os" | "windows" | "linux" | "unsupported";

export interface PasskeyBackendStatus {
  readonly available: boolean;
  readonly platform: PasskeyPlatform;
  readonly supportsAssertion: boolean;
  readonly supportsRegistration: boolean;
  readonly requiresUserPresence: boolean;
  readonly unavailableReason: string | null;
}

export type PasskeyOperationKind = "assert" | "register";

export type PasskeyPromptPhase =
  | "pending_presence"
  | "blocked_origin"
  | "cancelled"
  | "timed_out"
  | "unavailable"
  | "completed";

/** Value-free metadata describing an active or recently settled passkey ceremony for UI display. */
export interface PasskeyRuntimePromptState {
  readonly requestId: string;
  readonly operation: PasskeyOperationKind;
  readonly rpId: string;
  readonly origin: string;
  readonly phase: PasskeyPromptPhase;
  readonly requiresUserPresence: boolean;
  readonly startedAt: string;
  readonly settledAt: string | null;
  readonly detail: string | null;
}

export interface DesktopPasskeyStateSnapshot {
  readonly status: PasskeyBackendStatus;
  readonly activePrompt: PasskeyRuntimePromptState | null;
}

export type PasskeyBridgeErrorCode =
  | "user_cancelled"
  | "timed_out"
  | "human_presence_required"
  | "credential_not_found"
  | "origin_rp_id_mismatch"
  | "invalid_request"
  | "blocked_origin"
  | "bridge_unavailable"
  | "unsupported_platform"
  | "unauthorized"
  | "protocol_mismatch"
  | "bridge_error";

export type UserVerificationRequirement = "required" | "preferred" | "discouraged";
export type ResidentKeyRequirement = "required" | "preferred" | "discouraged";
export type AttestationConveyance = "none" | "indirect" | "direct";

export interface PasskeyAssertionRequest {
  readonly rpId: string;
  readonly origin: string;
  readonly challengeB64url: string;
  readonly allowCredentialIdsB64url?: readonly string[];
  readonly userVerification?: UserVerificationRequirement;
  readonly timeoutMs: number;
}

export interface PasskeyRegistrationRequest {
  readonly rpId: string;
  readonly rpName: string;
  readonly origin: string;
  readonly challengeB64url: string;
  readonly userIdB64url: string;
  readonly userName: string;
  readonly userDisplayName: string;
  readonly residentKey?: ResidentKeyRequirement;
  readonly userVerification?: UserVerificationRequirement;
  readonly attestation?: AttestationConveyance;
  readonly timeoutMs: number;
}

export interface PasskeyAssertionResponse {
  readonly credentialIdB64url: string;
  readonly clientDataJsonB64url: string;
  readonly authenticatorDataB64url: string;
  readonly signatureB64url: string;
  readonly userHandleB64url: string | null;
}

export interface PasskeyRegistrationResponse {
  readonly credentialIdB64url: string;
  readonly clientDataJsonB64url: string;
  readonly attestationObjectB64url: string;
  readonly transports: readonly string[];
}

export type MacPasskeyBridgeRequest =
  | {
      readonly operation: "assert";
      readonly version: number;
      readonly request: PasskeyAssertionRequest;
    }
  | {
      readonly operation: "register";
      readonly version: number;
      readonly request: PasskeyRegistrationRequest;
    };

export type MacPasskeyBridgeResponse =
  | {
      readonly operation: "assertion";
      readonly version: number;
      readonly response: PasskeyAssertionResponse;
    }
  | {
      readonly operation: "registration";
      readonly version: number;
      readonly response: PasskeyRegistrationResponse;
    };

export interface MacPasskeyBridgeWireRequest {
  readonly version: number;
  readonly requestId: string;
  readonly authToken?: string;
  readonly payload: MacPasskeyBridgeRequest;
}

export interface MacPasskeyBridgeWireError {
  readonly code: PasskeyBridgeErrorCode;
  readonly detail?: string;
}

export type MacPasskeyBridgeWireResponse =
  | {
      readonly status: "ok";
      readonly version: number;
      readonly requestId: string;
      readonly payload: MacPasskeyBridgeResponse;
    }
  | {
      readonly status: "error";
      readonly version: number;
      readonly requestId?: string;
      readonly error: MacPasskeyBridgeWireError;
    };

export interface PasskeyBridgeConnection {
  readonly socketPath: string;
  readonly authToken: string;
}

export interface MacNativePasskeyExecutor {
  probe?(signal?: AbortSignal): Promise<boolean>;
  status(): PasskeyBackendStatus;
  execute(request: MacPasskeyBridgeRequest, signal: AbortSignal): Promise<MacPasskeyBridgeResponse>;
}

export class PasskeyBridgeError extends Error {
  readonly code: PasskeyBridgeErrorCode;
  readonly detail: string;

  constructor(code: PasskeyBridgeErrorCode, detail: string) {
    super(`${code}: ${detail}`);
    this.name = "PasskeyBridgeError";
    this.code = code;
    this.detail = detail;
  }
}

export function mapNodePlatformToPasskeyPlatform(platform: NodeJS.Platform): PasskeyPlatform {
  if (platform === "darwin") return "mac_os";
  if (platform === "win32") return "windows";
  if (platform === "linux") return "linux";
  return "unsupported";
}

const UNPAD_BASE64URL_PATTERN = /^[A-Za-z0-9_-]+$/;

export function isValidUnpaddedBase64Url(
  value: unknown,
  minBytes = 1,
  maxBytes = 32 * 1024,
): value is string {
  if (typeof value !== "string" || value.length === 0 || !UNPAD_BASE64URL_PATTERN.test(value)) {
    return false;
  }
  if (value.length % 4 === 1) return false;
  try {
    const decoded = Buffer.from(value, "base64url");
    if (decoded.length < minBytes || decoded.length > maxBytes) return false;
    return decoded.toString("base64url") === value;
  } catch {
    return false;
  }
}

export function isPasskeyBridgeErrorCode(value: unknown): value is PasskeyBridgeErrorCode {
  return (
    value === "user_cancelled" ||
    value === "timed_out" ||
    value === "human_presence_required" ||
    value === "credential_not_found" ||
    value === "origin_rp_id_mismatch" ||
    value === "invalid_request" ||
    value === "blocked_origin" ||
    value === "bridge_unavailable" ||
    value === "unsupported_platform" ||
    value === "unauthorized" ||
    value === "protocol_mismatch" ||
    value === "bridge_error"
  );
}

export function isValidAssertionResponse(value: unknown): value is PasskeyAssertionResponse {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  if (!isValidUnpaddedBase64Url(record["credentialIdB64url"], 1, 1024)) return false;
  if (!isValidUnpaddedBase64Url(record["clientDataJsonB64url"], 1, 32 * 1024)) return false;
  if (!isValidUnpaddedBase64Url(record["authenticatorDataB64url"], 1, 32 * 1024)) return false;
  if (!isValidUnpaddedBase64Url(record["signatureB64url"], 1, 32 * 1024)) return false;
  const userHandle = record["userHandleB64url"];
  if (userHandle !== null && userHandle !== undefined && !isValidUnpaddedBase64Url(userHandle, 1, 64)) {
    return false;
  }
  return true;
}

export function isValidRegistrationResponse(value: unknown): value is PasskeyRegistrationResponse {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  if (!isValidUnpaddedBase64Url(record["credentialIdB64url"], 1, 1024)) return false;
  if (!isValidUnpaddedBase64Url(record["clientDataJsonB64url"], 1, 32 * 1024)) return false;
  if (!isValidUnpaddedBase64Url(record["attestationObjectB64url"], 1, 32 * 1024)) return false;
  const transports = record["transports"];
  if (transports !== undefined && (!Array.isArray(transports) || !transports.every((item) => typeof item === "string"))) {
    return false;
  }
  return true;
}

export function isPasskeyPlatform(value: unknown): value is PasskeyPlatform {
  return value === "mac_os" || value === "windows" || value === "linux" || value === "unsupported";
}

export function isPasskeyPromptPhase(value: unknown): value is PasskeyPromptPhase {
  return (
    value === "pending_presence" ||
    value === "blocked_origin" ||
    value === "cancelled" ||
    value === "timed_out" ||
    value === "unavailable" ||
    value === "completed"
  );
}

export function isDesktopPasskeyStateSnapshot(value: unknown): value is DesktopPasskeyStateSnapshot {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const root = value as Record<string, unknown>;
  const status = root["status"];
  if (typeof status !== "object" || status === null || Array.isArray(status)) return false;
  const s = status as Record<string, unknown>;
  if (
    typeof s["available"] !== "boolean" ||
    !isPasskeyPlatform(s["platform"]) ||
    typeof s["supportsAssertion"] !== "boolean" ||
    typeof s["supportsRegistration"] !== "boolean" ||
    typeof s["requiresUserPresence"] !== "boolean" ||
    (s["unavailableReason"] !== null && typeof s["unavailableReason"] !== "string")
  ) {
    return false;
  }
  const activePrompt = root["activePrompt"];
  if (activePrompt === null) return true;
  if (typeof activePrompt !== "object" || Array.isArray(activePrompt)) return false;
  const p = activePrompt as Record<string, unknown>;
  return (
    typeof p["requestId"] === "string" &&
    (p["operation"] === "assert" || p["operation"] === "register") &&
    typeof p["rpId"] === "string" &&
    typeof p["origin"] === "string" &&
    isPasskeyPromptPhase(p["phase"]) &&
    typeof p["requiresUserPresence"] === "boolean" &&
    typeof p["startedAt"] === "string" &&
    (p["settledAt"] === null || typeof p["settledAt"] === "string") &&
    (p["detail"] === null || typeof p["detail"] === "string")
  );
}
