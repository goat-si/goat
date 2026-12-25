// Pure HTTP client helpers for GOAT 2 local host `/api/account/*` routes (Bearer ui_token).
import type { FleetHostHttpConfig } from "../fleet/fleetControlClient.ts";
import { asNonEmptyString as asString, asRecord } from "~/lib/records.ts";
import {
  asNullableNumber,
  parseCloudAccountStatus,
  parseEarlyAccessInfo,
  type CloudAccountStatusPayload,
  type CloudAuthProvider,
  type CloudLoginStartPayload,
  type CloudRedeemPayload,
} from "./cloudAccountCodec.ts";
import { webT } from "../i18n/index.ts";

export type FetchLike = typeof fetch;

export function authHeaders(token: string, jsonBody = false): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token.length > 0) headers.Authorization = `Bearer ${token}`;
  if (jsonBody) headers["Content-Type"] = "application/json";
  return headers;
}

export class AccountHttpError extends Error {
  readonly status: number;
  readonly code: string | null;
  constructor(message: string, status: number, code: string | null) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

export async function readErrorDetails(res: Response, fallback: string): Promise<{ message: string; code: string | null }> {
  try {
    const body = asRecord(await res.json());
    const code = asString(body?.error) ?? null;
    const msg = asString(body?.message) ?? code;
    if (msg) return { message: msg, code };
  } catch {
    // Ignore non-JSON error payloads safely.
  }
  return { message: fallback, code: null };
}

async function readErrorMessage(res: Response, fallback: string): Promise<string> {
  return (await readErrorDetails(res, fallback)).message;
}

export async function fetchCloudAccountStatus(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<CloudAccountStatusPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/status`, {
    method: "GET",
    cache: "no-store",
    headers: authHeaders(config.token),
  });
  if (!res.ok) {
    const details = await readErrorDetails(res, webT("appError.accountStatusFailed", { status: res.status }));
    throw new AccountHttpError(details.message, res.status, details.code);
  }
  const parsed = parseCloudAccountStatus(await res.json());
  if (!parsed) throw new Error("malformed account status response");
  return parsed;
}

function resolveLoopbackCallbackOrigin(baseUrl: string): string | null {
  try {
    const parsed = new URL(baseUrl);
    const host = parsed.hostname.toLowerCase();
    if (parsed.protocol === "http:" && (host === "127.0.0.1" || host === "localhost")) {
      return parsed.origin;
    }
  } catch {
    // Ignore malformed origins.
  }
  return null;
}

/** The host's answer to a sign-in start; throws when it names no code or page. */
export function parseLoginStart(raw: unknown, provider: CloudAuthProvider): CloudLoginStartPayload {
  const rec = asRecord(raw);
  const deviceCode = asString(rec?.deviceCode);
  const userCode = asString(rec?.userCode);
  const verificationUri = asString(rec?.verificationUri) ?? asString(rec?.verificationUrl);
  const directOAuthUrl = asString(rec?.directOAuthUrl);
  if (!deviceCode || !userCode || !verificationUri) {
    throw new Error("incomplete sign-in response from host");
  }
  const explicitExpiresInSec = asNullableNumber(rec?.expiresInSec) ?? asNullableNumber(rec?.expiresIn);
  const rawExpiresAt = asNullableNumber(rec?.expiresAtMs) ?? asNullableNumber(rec?.expiresAt);
  const expiresAtMs =
    explicitExpiresInSec !== null && explicitExpiresInSec > 0
      ? Date.now() + explicitExpiresInSec * 1000
      : rawExpiresAt !== null && rawExpiresAt > 0
        ? (rawExpiresAt < 10_000_000_000 ? rawExpiresAt * 1000 : rawExpiresAt)
        : Date.now() + 10 * 60 * 1000;
  const intervalSec = Math.max(2, Math.min(30, asNullableNumber(rec?.intervalSec) ?? 5));
  return {
    provider: rec?.provider === "github" ? "github" : provider,
    deviceCode,
    userCode,
    verificationUri,
    ...(directOAuthUrl ? { directOAuthUrl } : {}),
    expiresAtMs,
    intervalSec,
  };
}

export async function startCloudAccountLogin(
  config: FleetHostHttpConfig,
  provider: CloudAuthProvider,
  loginUrl?: string,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<CloudLoginStartPayload> {
  const localCallbackOrigin = resolveLoopbackCallbackOrigin(config.baseUrl);
  const res = await fetchImpl(`${config.baseUrl}/api/account/login`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify({
      provider,
      ...(loginUrl ? { loginUrl } : {}),
      ...(localCallbackOrigin ? { localCallbackOrigin } : {}),
    }),
  });
  if (!res.ok) {
    throw new Error(await readErrorMessage(res, webT("appError.signInStartFailedStatus", { status: res.status })));
  }
  return parseLoginStart(await res.json(), provider);
}

export async function redeemCloudLoginHandoff(
  config: FleetHostHttpConfig,
  payload: { readonly handoffCode: string; readonly deviceCode?: string },
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<CloudAccountStatusPayload | null> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/login/handoff`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify(payload),
  });
  if (!res.ok) {
    throw new Error(await readErrorMessage(res, webT("appError.signInHandoffFailed", { status: res.status })));
  }
  const raw: unknown = await res.json();
  return parseCloudAccountStatus(raw);
}

export async function completeCloudAccountLogin(
  config: FleetHostHttpConfig,
  payload: { readonly provider: CloudAuthProvider; readonly deviceCode: string; readonly loginUrl?: string },
  fetchImpl: FetchLike = globalThis.fetch,
  signal?: AbortSignal,
): Promise<CloudAccountStatusPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/login/complete`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify(payload),
    ...(signal ? { signal } : {}),
  });
  if (!res.ok) {
    const details = await readErrorDetails(res, webT("appError.signInCompletionFailed", { status: res.status }));
    throw new AccountHttpError(details.message, res.status, details.code);
  }
  const parsed = parseCloudAccountStatus(await res.json());
  if (!parsed) throw new Error("malformed login completion response");
  return parsed;
}

export async function redeemCloudInviteCode(
  config: FleetHostHttpConfig,
  code: string,
  loginUrl?: string,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<CloudRedeemPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/redeem`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify(loginUrl ? { code, loginUrl } : { code }),
  });
  if (!res.ok) {
    throw new Error(await readErrorMessage(res, webT("appError.inviteRedeemFailed", { status: res.status })));
  }
  const rec = asRecord(await res.json());
  const earlyAccess = parseEarlyAccessInfo(rec?.earlyAccess ?? rec);
  if (!earlyAccess) throw new Error("malformed invite redeem response");
  return {
    earlyAccess,
    message: asString(rec?.message),
  };
}

export async function cancelCloudAccountMeshJoin(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<void> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/join/cancel`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: "{}",
  });
  if (!res.ok) {
    throw new Error(await readErrorMessage(res, `cancel join failed (${res.status})`));
  }
}

export interface CloudMeshJoinQrRefreshPayload {
  readonly requestId: string | null;
  readonly qrRequestId: string | null;
  readonly targetMeshId: string | null;
  readonly accountId: string | null;
  readonly devicePubKeyHash: string | null;
  readonly qrApproverNodeId: string | null;
  readonly approverNodeId: string | null;
  readonly qrChallenge: string | null;
  readonly qrExpiresAt: number | null;
  readonly qrVerifyCode: string | null;
}

export async function refreshCloudAccountMeshJoinQr(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<CloudMeshJoinQrRefreshPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/join/qr-refresh`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: "{}",
  });
  if (!res.ok) {
    const details = await readErrorDetails(res, webT("appError.qrRefreshFailedStatus", { status: res.status }));
    throw new AccountHttpError(details.message, res.status, details.code);
  }
  const rec = asRecord(await res.json());
  const qrApproverNodeId = asString(rec?.qrApproverNodeId) ?? asString(rec?.approverNodeId);
  return {
    requestId: asString(rec?.requestId),
    qrRequestId: asString(rec?.qrRequestId),
    targetMeshId: asString(rec?.targetMeshId),
    accountId: asString(rec?.accountId),
    devicePubKeyHash: asString(rec?.devicePubKeyHash) ?? asString(rec?.qrPubKeyHash),
    qrApproverNodeId,
    approverNodeId: qrApproverNodeId,
    qrChallenge: asString(rec?.qrChallenge),
    qrExpiresAt: asNullableNumber(rec?.qrExpiresAt) ?? asNullableNumber(rec?.qrExpiresAtMs),
    qrVerifyCode: asString(rec?.qrVerifyCode),
  };
}

export async function logoutCloudAccount(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<CloudAccountStatusPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/logout`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: "{}",
  });
  if (!res.ok) {
    throw new Error(await readErrorMessage(res, `sign-out failed (${res.status})`));
  }
  const parsed = parseCloudAccountStatus(await res.json());
  if (!parsed) throw new Error("malformed sign-out response");
  return parsed;
}

export interface PhoneAccountAdmitRequest {
  readonly id: string;
  readonly deviceName: string;
  readonly platform: string;
  readonly email?: string | null;
  readonly code: string;
  readonly fingerprint: string;
  readonly at: number;
  readonly expiresAt: number;
}

export async function fetchPhoneAccountAdmits(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<ReadonlyArray<PhoneAccountAdmitRequest>> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/phone-admits`, {
    method: "GET",
    cache: "no-store",
    headers: authHeaders(config.token),
  });
  if (!res.ok) return [];
  const raw = asRecord(await res.json());
  const list = Array.isArray(raw?.requests) ? raw.requests : [];
  const out: PhoneAccountAdmitRequest[] = [];
  for (const item of list) {
    const rec = asRecord(item);
    const id = asString(rec?.id);
    const deviceName = asString(rec?.deviceName);
    const platform = asString(rec?.platform) ?? "mobile";
    const code = asString(rec?.code);
    const fingerprint = asString(rec?.fingerprint);
    const at = asNullableNumber(rec?.at);
    const expiresAt = asNullableNumber(rec?.expiresAt);
    if (!id || !deviceName || !code || !fingerprint || at === null || expiresAt === null) continue;
    out.push({
      id,
      deviceName,
      platform,
      email: asString(rec?.email) ?? null,
      code,
      fingerprint,
      at,
      expiresAt,
    });
  }
  return out;
}

export async function answerPhoneAccountAdmit(
  config: FleetHostHttpConfig,
  id: string,
  accept: boolean,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<{ readonly ok: true; readonly state: string } | { readonly ok: false; readonly message: string }> {
  const path = accept ? "/api/account/phone-admits/approve" : "/api/account/phone-admits/deny";
  const res = await fetchImpl(`${config.baseUrl}${path}`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify({ id }),
  });
  if (!res.ok) {
    return { ok: false, message: await readErrorMessage(res, `phone admit action failed (${res.status})`) };
  }
  const rec = asRecord(await res.json());
  return { ok: true, state: asString(rec?.state) ?? (accept ? "approved" : "denied") };
}

export interface PendingPhoneSignKeyBind {
  readonly bindId: string;
  readonly phoneId: string;
  readonly phoneName: string;
  readonly noisePub: string;
  readonly signPub: string;
  readonly pairingGen: number;
  readonly createdAtMs: number;
  readonly expiresAtMs: number;
}

export async function fetchPendingPhoneSignKeyBinds(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<ReadonlyArray<PendingPhoneSignKeyBind>> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/phone/bind-sign-key/pending`, {
    method: "GET",
    cache: "no-store",
    headers: authHeaders(config.token),
  });
  if (!res.ok) return [];
  const raw = asRecord(await res.json());
  const list = Array.isArray(raw?.requests) ? raw.requests : [];
  const out: PendingPhoneSignKeyBind[] = [];
  for (const item of list) {
    const rec = asRecord(item);
    const bindId = asString(rec?.bindId);
    const phoneId = asString(rec?.phoneId);
    const phoneName = asString(rec?.phoneName) ?? phoneId;
    const noisePub = asString(rec?.noisePub);
    const signPub = asString(rec?.signPub);
    const pairingGen = asNullableNumber(rec?.pairingGen) ?? 0;
    const createdAtMs = asNullableNumber(rec?.createdAtMs) ?? 0;
    const expiresAtMs = asNullableNumber(rec?.expiresAtMs) ?? 0;
    if (!bindId || !phoneId || !phoneName || !noisePub || !signPub) continue;
    out.push({ bindId, phoneId, phoneName, noisePub, signPub, pairingGen, createdAtMs, expiresAtMs });
  }
  return out;
}

export async function answerPendingPhoneSignKeyBind(
  config: FleetHostHttpConfig,
  bindId: string,
  accept: boolean,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<{ readonly ok: true; readonly state: string } | { readonly ok: false; readonly message: string }> {
  const path = accept ? "/api/account/phone/bind-sign-key/approve" : "/api/account/phone/bind-sign-key/deny";
  const res = await fetchImpl(`${config.baseUrl}${path}`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify({ bindId }),
  });
  if (!res.ok) {
    return { ok: false, message: await readErrorMessage(res, `approval key bind action failed (${res.status})`) };
  }
  const rec = asRecord(await res.json());
  return { ok: true, state: asString(rec?.state) ?? (accept ? "bound" : "denied") };
}
