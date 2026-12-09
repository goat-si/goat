// Owner-paired GOAT 2 mobile account management & deletion client (`/api/account/*` over Pen HTTP tunnel).
// Hermes-safe: zero top-level Intl.PluralRules, structuredClone, URL.canParse, or WebCrypto calls.
import type { Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import type { EnvironmentId } from "@goat/contracts";
import { Persistence } from "@goat/client-runtime/platform";
import * as Effect from "effect/Effect";
import { useSyncExternalStore } from "react";

import { layerEnvironmentOwnedDataCleanup } from "../../connection/environment-owned-data-cleanup";
import { PEN_HTTP_HOST, penAwareFetch } from "../../connection/penHttpTunnel";
import { runtime } from "../../lib/runtime";

export const DELETE_ACCOUNT_CONFIRM_PHRASE = "DELETE ACCOUNT";

export interface MobileAccountIdentity {
  readonly accountId: string;
  readonly email: string | null;
  readonly displayName: string;
  readonly provider: string;
}

export interface MobileEarlyAccessInfo {
  readonly status: string;
  readonly relayAllowed: boolean;
  readonly tier: string;
  readonly hostsUsed: number | null;
  readonly maxHosts: number | null;
  readonly phonesUsed: number | null;
  readonly maxPhones: number | null;
}

export interface MobileAccountStatus {
  readonly authenticated: boolean;
  readonly status: "anonymous" | "signed_in" | "deleting" | "error";
  readonly account: MobileAccountIdentity | null;
  readonly earlyAccess: MobileEarlyAccessInfo | null;
  readonly meshBound: boolean;
  readonly deletionPending: boolean;
  readonly pendingDeletionAccountId: string | null;
  readonly pendingDeletionEmail: string | null;
  readonly deletionHold: boolean;
  readonly activeRunsCount: number | null;
  readonly pushDevicesCount: number;
}

export interface MobileDeleteAccountStep {
  readonly step: string;
  readonly status: string;
  readonly detail: string | null;
}

export interface MobileDeleteAccountOutcome {
  readonly deleted: boolean;
  readonly completed: boolean;
  readonly deletionPending: boolean;
  readonly inFlight: boolean;
  readonly errorCode: string | null;
  readonly message: string | null;
  readonly steps: ReadonlyArray<MobileDeleteAccountStep>;
  readonly partialWarnings: ReadonlyArray<MobileDeleteAccountStep>;
  readonly status: MobileAccountStatus | null;
}

export interface MobileAccountDeletedNotice {
  readonly environmentId: EnvironmentId;
  readonly message: string | null;
  readonly partialWarnings: ReadonlyArray<MobileDeleteAccountStep>;
  readonly meshStillBound: boolean;
}

interface MobileAccountUiState {
  readonly deletedNotice: MobileAccountDeletedNotice | null;
  readonly lastDeleteSteps: ReadonlyArray<MobileDeleteAccountStep>;
  readonly statusByEnv: Readonly<Record<string, MobileAccountStatus>>;
}

let uiState: MobileAccountUiState = {
  deletedNotice: null,
  lastDeleteSteps: [],
  statusByEnv: {},
};
const uiListeners = new Set<() => void>();

function emitUiState(next: MobileAccountUiState): void {
  uiState = next;
  for (const listener of uiListeners) listener();
}

export function useMobileAccountUiState(): MobileAccountUiState {
  return useSyncExternalStore(
    (listener) => {
      uiListeners.add(listener);
      return () => {
        uiListeners.delete(listener);
      };
    },
    () => uiState,
    () => uiState,
  );
}

export function setMobileAccountDeletedNotice(
  notice: MobileAccountDeletedNotice | null,
  steps?: ReadonlyArray<MobileDeleteAccountStep>,
): void {
  emitUiState({
    ...uiState,
    deletedNotice: notice,
    ...(steps !== undefined ? { lastDeleteSteps: steps } : {}),
  });
}

export function cacheMobileAccountStatus(
  environmentId: EnvironmentId,
  status: MobileAccountStatus,
): void {
  emitUiState({
    ...uiState,
    statusByEnv: { ...uiState.statusByEnv, [environmentId]: status },
  });
}

export function maskMobileAccountId(accountId: string): string {
  const trimmed = accountId.trim();
  if (trimmed.length <= 10) return trimmed;
  return `${trimmed.slice(0, Math.min(5, trimmed.length - 4))}••••${trimmed.slice(-4)}`;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

function asNum(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function parseSteps(raw: unknown): MobileDeleteAccountStep[] {
  if (!Array.isArray(raw)) return [];
  const out: MobileDeleteAccountStep[] = [];
  for (const item of raw) {
    const rec = asRecord(item);
    if (!rec) continue;
    const step = asString(rec.step);
    const status = asString(rec.status);
    if (!step || !status) continue;
    out.push({ step, status, detail: asString(rec.detail) });
  }
  return out;
}

export function parseMobileAccountStatus(raw: unknown): MobileAccountStatus | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const acctRec = asRecord(rec.account);
  const eaRec = asRecord(rec.earlyAccess);
  const deletionPending = rec.deletionPending === true || asString(rec.status) === "deleting";
  const account: MobileAccountIdentity | null =
    !deletionPending && acctRec && asString(acctRec.accountId)
      ? {
          accountId: asString(acctRec.accountId) ?? "",
          email: asString(acctRec.email),
          displayName: asString(acctRec.displayName) ?? asString(acctRec.email) ?? "",
          provider: asString(acctRec.provider) ?? "google",
        }
      : null;
  const authenticated = !deletionPending && rec.authenticated === true && account !== null;
  const rawStatus = asString(rec.status);
  const status: MobileAccountStatus["status"] = deletionPending
    ? "deleting"
    : authenticated || rawStatus === "signed_in"
      ? "signed_in"
      : rawStatus === "error"
        ? "error"
        : "anonymous";
  const earlyAccess: MobileEarlyAccessInfo | null =
    authenticated && eaRec
      ? {
          status: asString(eaRec.status) ?? "waitlist",
          relayAllowed: eaRec.relayAllowed === true,
          tier: asString(eaRec.tier) ?? "waitlist",
          hostsUsed: asNum(eaRec.hostsUsed),
          maxHosts: asNum(eaRec.maxHosts),
          phonesUsed: asNum(eaRec.phonesUsed),
          maxPhones: asNum(eaRec.maxPhones),
        }
      : null;
  return {
    authenticated,
    status,
    account,
    earlyAccess,
    meshBound: rec.meshBound === true,
    deletionPending,
    pendingDeletionAccountId: deletionPending ? asString(rec.pendingDeletionAccountId) : null,
    pendingDeletionEmail: deletionPending ? asString(rec.pendingDeletionEmail) : null,
    deletionHold: rec.deletionHold === true,
    activeRunsCount: asNum(rec.activeRunsCount),
    pushDevicesCount: asNum(rec.pushDevicesCount) ?? 0,
  };
}

export type PenFetchFn = typeof penAwareFetch;

function accountEndpointUrl(path: string): string {
  return `http://${PEN_HTTP_HOST}${path}`;
}

export interface MobileAccountRoomKeyMember {
  readonly nodeId: string;
  readonly noisePub: string;
  readonly name: string;
}

export interface MobileAccountRoomKeyResponse {
  readonly accountId: string;
  readonly meshId: string;
  readonly epoch: number;
  readonly roomKey: string;
  readonly relayUrls: ReadonlyArray<string>;
  readonly channel: "dev" | "release";
  readonly nodeId: string;
  /** Cryptographically authenticated mesh members from the approved desktop's signed Pen 2 mesh view. */
  readonly members: ReadonlyArray<MobileAccountRoomKeyMember>;
}

export async function fetchMobileAccountRoomKey(
  target: Goat2PenConnectionTarget,
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<MobileAccountRoomKeyResponse> {
  const res = await fetchFn(
    accountEndpointUrl("/api/account/room-key"),
    { method: "GET", headers: { "Cache-Control": "no-store" } },
    globalThis.fetch,
    { target },
  );
  const raw: unknown = await res.json().catch(() => null);
  const rec = asRecord(raw);
  if (!res.ok) {
    const code = asString(rec?.error) ?? `http_${res.status}`;
    const err = new Error(asString(rec?.message) ?? `Room key fetch failed (${res.status})`);
    (err as Error & { code?: string; status?: number }).code = code;
    (err as Error & { code?: string; status?: number }).status = res.status;
    throw err;
  }
  const accountId = asString(rec?.accountId);
  const meshId = asString(rec?.meshId);
  const roomKey = asString(rec?.roomKey);
  const epoch = asNum(rec?.epoch);
  const channel = rec?.channel === "dev" ? "dev" : rec?.channel === "release" ? "release" : null;
  const nodeId = asString(rec?.nodeId) ?? "";
  const relayUrls = Array.isArray(rec?.relayUrls)
    ? rec.relayUrls.filter((v): v is string => typeof v === "string" && v.length > 0)
    : [];
  const members: MobileAccountRoomKeyMember[] = [];
  if (Array.isArray(rec?.members)) {
    for (const item of rec.members) {
      const m = asRecord(item);
      const mid = asString(m?.nodeId);
      const mpub = asString(m?.noisePub);
      if (mid && mpub) {
        members.push({ nodeId: mid, noisePub: mpub, name: asString(m?.name) ?? mid });
      }
    }
  }
  if (!accountId || !meshId || !roomKey || !epoch || epoch <= 0 || !channel) {
    throw new Error("Malformed account room key response from host.");
  }
  return { accountId, meshId, epoch, roomKey, relayUrls, channel, nodeId, members };
}

export async function fetchMobileAccountStatus(
  target: Goat2PenConnectionTarget,
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<MobileAccountStatus> {
  const res = await fetchFn(accountEndpointUrl("/api/account/status"), { method: "GET" }, globalThis.fetch, {
    target,
  });
  const raw: unknown = await res.json().catch(() => null);
  const rec = asRecord(raw);
  if (!res.ok) {
    throw new Error(asString(rec?.message) ?? asString(rec?.error) ?? `Account status failed (${res.status})`);
  }
  const parsed = parseMobileAccountStatus(raw);
  if (!parsed) throw new Error("Malformed account status response from host.");
  return parsed;
}

export async function logoutMobileAccount(
  target: Goat2PenConnectionTarget,
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<MobileAccountStatus> {
  const res = await fetchFn(
    accountEndpointUrl("/api/account/logout"),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    },
    globalThis.fetch,
    { target },
  );
  const raw: unknown = await res.json().catch(() => null);
  const rec = asRecord(raw);
  if (!res.ok) {
    throw new Error(asString(rec?.message) ?? asString(rec?.error) ?? `Sign out failed (${res.status})`);
  }
  const parsed = parseMobileAccountStatus(raw);
  if (!parsed) throw new Error("Malformed sign-out response from host.");
  return parsed;
}

export async function unbindMobileAccount(
  target: Goat2PenConnectionTarget,
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<MobileAccountStatus> {
  const res = await fetchFn(
    accountEndpointUrl("/api/account/unbind"),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ confirm: true }),
    },
    globalThis.fetch,
    { target },
  );
  const raw: unknown = await res.json().catch(() => null);
  const rec = asRecord(raw);
  if (!res.ok) {
    throw new Error(asString(rec?.message) ?? asString(rec?.error) ?? `Unbind failed (${res.status})`);
  }
  const parsed = parseMobileAccountStatus(rec?.status);
  if (!parsed) throw new Error("Malformed unbind response from host.");
  return parsed;
}

export async function deleteMobileAccount(
  target: Goat2PenConnectionTarget,
  input: { readonly confirmPhrase: string; readonly confirmEmail?: string | null },
  fetchFn: PenFetchFn = penAwareFetch,
): Promise<MobileDeleteAccountOutcome> {
  const res = await fetchFn(
    accountEndpointUrl("/api/account/delete"),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        confirm: true,
        confirmPhrase: input.confirmPhrase,
        ...(input.confirmEmail ? { confirmEmail: input.confirmEmail.trim() } : {}),
        disconnectRelay: true,
      }),
    },
    globalThis.fetch,
    { target },
  );
  const raw: unknown = await res.json().catch(() => null);
  const rec = asRecord(raw);
  const steps = parseSteps(rec?.steps);
  const partialWarnings = parseSteps(rec?.partialWarnings);
  const status = parseMobileAccountStatus(rec?.status);
  const errorCode = asString(rec?.error);
  const message = asString(rec?.message);
  const inFlight = rec?.inFlight === true || res.status === 504 || errorCode === "account_deletion_in_progress";
  const deleted = res.ok && rec?.deleted === true;
  const deletionPending = rec?.deletionPending === true || status?.deletionPending === true;

  return {
    deleted,
    completed: rec?.completed === true,
    deletionPending,
    inFlight,
    errorCode,
    message,
    steps,
    partialWarnings,
    status,
  };
}

/**
 * Best-effort local mobile cleanup after account deletion or mesh unbind (A-Gate P1-10):
 * clears outbox, drafts, composer errors, bot session, Pen direct addresses, and phone push
 * registration with 5s per-step timeouts and isolated errors so it never blocks the UI.
 */
export async function runMobileAccountEnvironmentCleanup(
  environmentId: EnvironmentId,
): Promise<void> {
  try {
    await runtime.runPromise(
      Effect.gen(function* () {
        const cleanup = yield* Persistence.EnvironmentOwnedDataCleanup;
        yield* cleanup.clear(environmentId);
      }).pipe(Effect.provide(layerEnvironmentOwnedDataCleanup)),
    );
  } catch {
    // Non-blocking best-effort cleanup.
  }
}
