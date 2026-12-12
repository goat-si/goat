// QR Approval, Sign-Key Binding, Active Temporary Web Sessions, and 1-Tap Device Revoke API client.
// Uses penAwareFetch (`http://pen.invalid/api/account/...`) for paired-host routes and HTTPS fetch for
// the temporary web QR rendezvous broker (`POST /v1/web/qr/{inspect,approve}`).
// Hermes-safe: zero global `crypto`, `structuredClone`, `URL.parse`, or `Intl.PluralRules`.
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import {
  validateTempWebOrigin,
  type MeshJoinQrPayload,
  type TempWebQrPayload,
} from "@goat2/shared/qrApproval";

export interface TemporaryWebSessionRow {
  readonly sessionId: string;
  readonly origin: string;
  readonly browserLabel?: string;
  readonly ipRegion?: string;
  readonly approverPhoneId: string;
  readonly createdAt: string;
  readonly expiresAt: string;
  readonly lastActiveAt: string;
  readonly connected: boolean;
}

export interface TemporaryWebSessionAlert {
  readonly sessionId: string;
  readonly origin: string;
  readonly browserLabel?: string;
  readonly ipRegion?: string;
  readonly createdAt: string;
  readonly expiresAt: string;
}

export interface MobilePhoneRow {
  readonly id: string;
  readonly name: string;
  readonly platform: string;
  readonly pairedAt: string;
  readonly lastSeenAt?: string;
  readonly connected: boolean;
}

export interface MobileFleetMachine {
  readonly status: {
    readonly machine: {
      readonly nodeId: string;
      readonly name: string;
    };
  };
}

import { PEN_HTTP_HOST, penAwareFetch } from "../../connection/penHttpTunnel";
import { verifyPubKeyHashMatches, type TempWebGrantV1Envelope } from "./biometricGate";

export type PenFetchFn = typeof penAwareFetch;
export type HttpFetchFn = typeof fetch;

export class QrApprovalHttpError extends Error {
  readonly status: number;
  readonly code: string;
  readonly pairingGen?: number;

  constructor(
    status: number,
    code: string,
    message: string,
    pairingGen?: number,
  ) {
    super(message);
    this.name = "QrApprovalHttpError";
    this.status = status;
    this.code = code;
    if (pairingGen !== undefined) {
      this.pairingGen = pairingGen;
    }
  }
}

function accountUrl(path: string): string {
  return `http://${PEN_HTTP_HOST}${path}`;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asStr(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

function asPosInt(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : null;
}

function parseErrorAndThrow(status: number, raw: unknown, fallback: string): never {
  const rec = asRecord(raw);
  const code = asStr(rec?.error) ?? `http_${status}`;
  const message = asStr(rec?.message) ?? fallback;
  const pairingGen =
    typeof rec?.pairingGen === "number" && Number.isSafeInteger(rec.pairingGen) && rec.pairingGen >= 0
      ? rec.pairingGen
      : undefined;
  throw new QrApprovalHttpError(status, code, message, pairingGen);
}

export interface MeshJoinInspectResponse {
  readonly requestId: string;
  readonly meshId: string;
  readonly accountId: string;
  readonly approverNodeId: string;
  readonly deviceName: string;
  readonly os: string | null;
  readonly observedIp: string | null;
  readonly region: string | null;
  readonly email: string | null;
  readonly hostFingerprint: string;
  readonly devicePubKeyHash: string;
  readonly newDeviceSignPub: string;
  readonly newDeviceNoisePub: string;
  readonly qrExpiresAtMs: number;
}

export async function inspectMeshJoinQr(
  target: Goat2PenConnectionTarget,
  input: {
    readonly payload: MeshJoinQrPayload;
    readonly accountId: string;
  },
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<MeshJoinInspectResponse> {
  const res = await fetchFn(
    accountUrl("/api/account/qr/mesh-join/inspect"),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        requestId: input.payload.requestId,
        challenge: input.payload.joinChallenge,
        devicePubKeyHash: input.payload.newDevicePubKeyHash,
        targetMeshId: input.payload.targetMeshId,
        accountId: input.accountId,
      }),
    },
    globalThis.fetch,
    { target },
  );
  const raw: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    parseErrorAndThrow(res.status, raw, `Mesh join inspect failed (${res.status}).`);
  }
  const rec = asRecord(raw);
  if (!rec) {
    throw new QrApprovalHttpError(res.status, "malformed_response", "Malformed inspect response.");
  }
  const requestId = asStr(rec.requestId) ?? input.payload.requestId;
  const meshId = asStr(rec.meshId) ?? input.payload.targetMeshId;
  const accountId = asStr(rec.accountId) ?? input.accountId;
  const approverNodeId = asStr(rec.approverNodeId) ?? input.payload.approverNodeId;
  const devicePubKeyHash = asStr(rec.devicePubKeyHash) ?? input.payload.newDevicePubKeyHash;
  const newDeviceSignPub = asStr(rec.newDeviceSignPub);
  const newDeviceNoisePub = asStr(rec.newDeviceNoisePub);
  const hostFingerprint = asStr(rec.hostFingerprint);
  const qrExpiresAtMs =
    asPosInt(rec.qrExpiresAtMs) ??
    asPosInt(rec.qrExpiresAt) ??
    asPosInt(rec.expiresAtMs) ??
    input.payload.expSec * 1000;

  if (!newDeviceSignPub || !newDeviceNoisePub || !hostFingerprint) {
    throw new QrApprovalHttpError(
      res.status,
      "incomplete_inspect_metadata",
      "Host returned incomplete device keys or fingerprint.",
    );
  }
  if (!verifyPubKeyHashMatches(newDeviceSignPub, newDeviceNoisePub, input.payload.newDevicePubKeyHash)) {
    throw new QrApprovalHttpError(
      403,
      "pubkey_hash_mismatch",
      "Device public keys do not match the scanned QR code.",
    );
  }

  return {
    requestId,
    meshId,
    accountId,
    approverNodeId,
    deviceName: asStr(rec.deviceName) ?? "New device",
    os: asStr(rec.os),
    observedIp: asStr(rec.observedIp),
    region: asStr(rec.region),
    email: asStr(rec.email),
    hostFingerprint,
    devicePubKeyHash,
    newDeviceSignPub,
    newDeviceNoisePub,
    qrExpiresAtMs,
  };
}

export async function approveMeshJoinQr(
  target: Goat2PenConnectionTarget,
  body: {
    readonly requestId: string;
    readonly challenge: string;
    readonly verifyCode: string;
    readonly devicePubKeyHash: string;
    readonly signature: string;
    readonly approvedAtMs: number;
  },
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<{ readonly state: string; readonly requestId: string }> {
  const res = await fetchFn(
    accountUrl("/api/account/qr/mesh-join/approve"),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
    globalThis.fetch,
    { target },
  );
  const raw: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    parseErrorAndThrow(res.status, raw, `Mesh join approval failed (${res.status}).`);
  }
  const rec = asRecord(raw);
  return {
    state: asStr(rec?.state) ?? "approved",
    requestId: asStr(rec?.requestId) ?? body.requestId,
  };
}

export type BindApprovalSignKeyResult =
  | { readonly state: "already_bound_same_key"; readonly phoneId: string; readonly signPub: string }
  | {
      readonly state: "pending_owner_confirmation";
      readonly bindId: string;
      readonly phoneId: string;
      readonly signPub: string;
      readonly pairingGen: number;
      readonly expiresAtMs: number;
    };

export async function requestBindApprovalSignKey(
  target: Goat2PenConnectionTarget,
  body: {
    readonly meshId: string;
    readonly pairingGen: number;
    readonly signPub: string;
    readonly proof: string;
  },
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<BindApprovalSignKeyResult> {
  const res = await fetchFn(
    accountUrl("/api/account/phone/bind-sign-key"),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
    globalThis.fetch,
    { target },
  );
  const raw: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    parseErrorAndThrow(res.status, raw, `Approval key binding failed (${res.status}).`);
  }
  const rec = asRecord(raw);
  const state = asStr(rec?.state);
  if (state === "already_bound_same_key") {
    return {
      state: "already_bound_same_key",
      phoneId: asStr(rec?.phoneId) ?? "",
      signPub: asStr(rec?.signPub) ?? body.signPub,
    };
  }
  return {
    state: "pending_owner_confirmation",
    bindId: asStr(rec?.bindId) ?? "",
    phoneId: asStr(rec?.phoneId) ?? "",
    signPub: asStr(rec?.signPub) ?? body.signPub,
    pairingGen: typeof rec?.pairingGen === "number" ? rec.pairingGen : body.pairingGen,
    expiresAtMs: asPosInt(rec?.expiresAtMs) ?? Date.now() + 300_000,
  };
}

export interface TempWebInspectResponse {
  readonly qrSessionId: string;
  readonly origin: string;
  readonly browserLabel: string | null;
  readonly ipRegion: string | null;
  readonly webSignPub: string;
  readonly webNoisePub: string;
  readonly webPubKeyHash: string;
  readonly expiresAtMs: number;
}

export async function inspectTempWebQr(
  loginBaseUrl: string,
  payload: TempWebQrPayload,
  options?: { readonly allowLoopbackOriginForTests?: boolean },
  fetchImpl: HttpFetchFn = globalThis.fetch,
): Promise<TempWebInspectResponse> {
  const cleanBase = loginBaseUrl.replace(/\/+$/, "");
  const res = await fetchImpl(`${cleanBase}/v1/web/qr/inspect`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      qrSessionId: payload.qrSessionId,
      nonce: payload.nonce,
      webPubKeyHash: payload.webPubKeyHash,
    }),
  });
  const raw: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    parseErrorAndThrow(res.status, raw, `Temporary web QR inspect failed (${res.status}).`);
  }
  const rec = asRecord(raw);
  if (!rec) {
    throw new QrApprovalHttpError(res.status, "malformed_response", "Malformed inspect response.");
  }
  const origin = asStr(rec.origin) ?? payload.origin;
  const originCheck = validateTempWebOrigin(
    origin,
    options?.allowLoopbackOriginForTests === true ? { allowLoopbackForTests: true } : undefined,
  );
  if (!originCheck.ok || originCheck.origin !== payload.origin) {
    throw new QrApprovalHttpError(403, "origin_not_allowed", "Web origin failed verification.");
  }
  const webSignPub = asStr(rec.webSignPub);
  const webNoisePub = asStr(rec.webNoisePub);
  const webPubKeyHash = asStr(rec.webPubKeyHash) ?? payload.webPubKeyHash;
  if (!webSignPub || !webNoisePub || webPubKeyHash !== payload.webPubKeyHash) {
    throw new QrApprovalHttpError(
      403,
      "pubkey_hash_mismatch",
      "Browser public keys did not match the scanned QR code.",
    );
  }
  if (!verifyPubKeyHashMatches(webSignPub, webNoisePub, payload.webPubKeyHash)) {
    throw new QrApprovalHttpError(
      403,
      "pubkey_hash_mismatch",
      "Browser public keys do not match the QR key hash.",
    );
  }
  return {
    qrSessionId: asStr(rec.qrSessionId) ?? payload.qrSessionId,
    origin: originCheck.origin,
    browserLabel: asStr(rec.browserLabel),
    ipRegion: asStr(rec.ipRegion),
    webSignPub,
    webNoisePub,
    webPubKeyHash,
    expiresAtMs: asPosInt(rec.expiresAtMs) ?? payload.expSec * 1000,
  };
}

export async function approveTempWebQr(
  loginBaseUrl: string,
  body: {
    readonly qrSessionId: string;
    readonly nonce: string;
    readonly numberMatch: string;
    readonly grant: TempWebGrantV1Envelope;
  },
  fetchImpl: HttpFetchFn = globalThis.fetch,
): Promise<{ readonly ok: boolean; readonly grantId: string; readonly sessionId: string }> {
  const cleanBase = loginBaseUrl.replace(/\/+$/, "");
  const res = await fetchImpl(`${cleanBase}/v1/web/qr/approve`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const raw: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    parseErrorAndThrow(res.status, raw, `Temporary web login approval failed (${res.status}).`);
  }
  const rec = asRecord(raw);
  return {
    ok: rec?.ok === true,
    grantId: asStr(rec?.grantId) ?? body.grant.grantId,
    sessionId: asStr(rec?.sessionId) ?? body.grant.sessionId,
  };
}

export interface ActiveWebSessionsListResult {
  readonly sessions: TemporaryWebSessionRow[];
  readonly pendingRevocations: string[];
  readonly pendingRevokeAll: boolean;
  readonly storageBroken: boolean;
}

export async function listActiveWebSessionsState(
  target: Goat2PenConnectionTarget,
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<ActiveWebSessionsListResult> {
  const res = await fetchFn(accountUrl("/api/account/web-sessions"), { method: "GET" }, globalThis.fetch, {
    target,
  });
  const raw: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    parseErrorAndThrow(res.status, raw, `Could not load temporary web sessions (${res.status}).`);
  }
  const rec = asRecord(raw);
  const sessions = Array.isArray(rec?.sessions) ? rec.sessions : [];
  const out: TemporaryWebSessionRow[] = [];
  for (const entry of sessions) {
    const row = asRecord(entry);
    if (!row) continue;
    const sessionId = asStr(row.sessionId);
    const origin = asStr(row.origin);
    const approverPhoneId = asStr(row.approverPhoneId);
    const createdAt = asStr(row.createdAt);
    const expiresAt = asStr(row.expiresAt);
    const lastActiveAt = asStr(row.lastActiveAt) ?? createdAt;
    if (!sessionId || !origin || !approverPhoneId || !createdAt || !expiresAt || !lastActiveAt) {
      continue;
    }
    const browserLabel = asStr(row.browserLabel);
    const ipRegion = asStr(row.ipRegion);
    out.push({
      sessionId,
      origin,
      ...(browserLabel ? { browserLabel } : {}),
      ...(ipRegion ? { ipRegion } : {}),
      approverPhoneId,
      createdAt,
      expiresAt,
      lastActiveAt,
      connected: row.connected === true,
    });
  }
  const pendingRevocations = Array.isArray(rec?.pendingRevocations)
    ? rec.pendingRevocations.filter((v): v is string => typeof v === "string" && v.length > 0)
    : [];
  return {
    sessions: out,
    pendingRevocations,
    pendingRevokeAll: rec?.pendingRevokeAll === true,
    storageBroken: rec?.storageBroken === true,
  };
}

export async function listActiveWebSessions(
  target: Goat2PenConnectionTarget,
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<TemporaryWebSessionRow[]> {
  const res = await listActiveWebSessionsState(target, fetchFn);
  return res.sessions;
}

export interface RevokeActiveWebSessionResult {
  readonly revoked: boolean;
  readonly status: "revoked" | "pending_revoke";
  readonly sessionId?: string;
  readonly all?: boolean;
  readonly revokedCount?: number;
  readonly durableLocalFence: boolean;
  readonly penAcknowledged: boolean;
}

export async function revokeActiveWebSession(
  target: Goat2PenConnectionTarget,
  body: { readonly sessionId?: string; readonly all?: boolean },
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<RevokeActiveWebSessionResult> {
  const res = await fetchFn(
    accountUrl("/api/account/web-sessions/revoke"),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
    globalThis.fetch,
    { target },
  );
  const raw: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    parseErrorAndThrow(res.status, raw, `Could not revoke web session (${res.status}).`);
  }
  const rec = asRecord(raw);
  const status = asStr(rec?.status) === "revoked" ? "revoked" : "pending_revoke";
  const sessionId = asStr(rec?.sessionId);
  const revokedCount =
    typeof rec?.revokedCount === "number" && Number.isFinite(rec.revokedCount)
      ? rec.revokedCount
      : undefined;
  return {
    revoked: rec?.revoked === true,
    status,
    ...(sessionId ? { sessionId } : {}),
    ...(rec?.all === true ? { all: true } : {}),
    ...(revokedCount !== undefined ? { revokedCount } : {}),
    durableLocalFence: rec?.durableLocalFence === true,
    penAcknowledged: rec?.penAcknowledged === true,
  };
}

export async function revokeMeshDevice(
  target: Goat2PenConnectionTarget,
  body: { readonly nodeId?: string; readonly phoneId?: string; readonly compromised?: boolean },
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<{ readonly revoked: boolean; readonly kind: "mesh_member" | "phone" }> {
  const res = await fetchFn(
    accountUrl("/api/account/devices/revoke"),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
    globalThis.fetch,
    { target },
  );
  const raw: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    parseErrorAndThrow(res.status, raw, `Could not revoke device (${res.status}).`);
  }
  const rec = asRecord(raw);
  return {
    revoked: rec?.revoked === true,
    kind: asStr(rec?.kind) === "phone" ? "phone" : "mesh_member",
  };
}
