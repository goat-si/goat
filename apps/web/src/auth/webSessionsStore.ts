// External reactive store for Active Temporary Web Sessions (`GET /api/account/web-sessions`,
// `POST /api/account/web-sessions/revoke`) + real-time `HostClient.subscribeTemporaryWebSessionAlert`.
// ZERO React useEffect hooks; uses useSyncExternalStore + WeakMap client subscription adapter.
import { useSyncExternalStore } from "react";
import type { TemporaryWebSessionAlert, TemporaryWebSessionRow } from "@goat2/contracts-rs";
import { resolveHostHttpConfig, type FleetHostHttpConfig } from "../fleet/fleetControlClient.ts";
import type { HostClient } from "../host/client.ts";
import { asNonEmptyString as asString, asRecord } from "~/lib/records.ts";
import type { FetchLike } from "./cloudAccountApi.ts";
import { webT } from "../i18n/index.ts";

export type WebSessionRevokeStatus = "revoked" | "pending_revoke";

export interface WebSessionRevokeResult {
  readonly ok: boolean;
  readonly status?: WebSessionRevokeStatus;
  readonly message?: string;
}

export interface WebSessionsSnapshot {
  readonly phase: "idle" | "loading" | "ready" | "error";
  readonly sessions: ReadonlyArray<TemporaryWebSessionRow>;
  readonly pendingRevokeIds: ReadonlyArray<string>;
  readonly revokingIds: ReadonlyArray<string>;
  readonly revokingAll: boolean;
  readonly lastRevokeStatus: WebSessionRevokeStatus | null;
  readonly alert: TemporaryWebSessionAlert | null;
  readonly error: string | null;
  readonly nowMs: number;
}

const EMPTY_SESSIONS: ReadonlyArray<TemporaryWebSessionRow> = [];
const EMPTY_IDS: ReadonlyArray<string> = [];

function makeInitialSnapshot(nowMs = Date.now()): WebSessionsSnapshot {
  return {
    phase: "idle",
    sessions: EMPTY_SESSIONS,
    pendingRevokeIds: EMPTY_IDS,
    revokingIds: EMPTY_IDS,
    revokingAll: false,
    lastRevokeStatus: null,
    alert: null,
    error: null,
    nowMs,
  };
}

let state: WebSessionsSnapshot = makeInitialSnapshot();
const listeners = new Set<() => void>();
let tickTimer: ReturnType<typeof setInterval> | null = null;
let hydratedKey: string | null = null;
let inFlight = false;
let testConfigOverride: FleetHostHttpConfig | null | undefined;
let testFetchOverride: FetchLike | undefined;

function activeConfig(): FleetHostHttpConfig | null {
  if (testConfigOverride !== undefined) return testConfigOverride;
  return resolveHostHttpConfig();
}

function activeFetch(): FetchLike {
  return testFetchOverride ?? globalThis.fetch;
}

function authHeaders(token: string, jsonBody = false): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token.length > 0) headers.Authorization = `Bearer ${token}`;
  if (jsonBody) headers["Content-Type"] = "application/json";
  return headers;
}

function emit(next: WebSessionsSnapshot): void {
  state = next;
  for (const listener of listeners) listener();
}

function syncTickTimer(): void {
  const needsTick = listeners.size > 0 && state.sessions.length > 0;
  if (needsTick && tickTimer === null) {
    tickTimer = setInterval(() => {
      if (listeners.size === 0 || state.sessions.length === 0) {
        if (tickTimer !== null) {
          clearInterval(tickTimer);
          tickTimer = null;
        }
        return;
      }
      emit({ ...state, nowMs: Date.now() });
    }, 1000);
  } else if (!needsTick && tickTimer !== null) {
    clearInterval(tickTimer);
    tickTimer = null;
  }
}

function parseSessionRows(raw: unknown): ReadonlyArray<TemporaryWebSessionRow> {
  const rec = asRecord(raw);
  const list = Array.isArray(rec?.sessions) ? rec.sessions : [];
  const rows: TemporaryWebSessionRow[] = [];
  for (const item of list) {
    const r = asRecord(item);
    const sessionId = asString(r?.sessionId);
    const origin = asString(r?.origin);
    const approverPhoneId = asString(r?.approverPhoneId);
    const createdAt = asString(r?.createdAt);
    const expiresAt = asString(r?.expiresAt);
    const lastActiveAt = asString(r?.lastActiveAt) ?? createdAt;
    if (!sessionId || !origin || !approverPhoneId || !createdAt || !expiresAt || !lastActiveAt) {
      continue;
    }
    const browserLabel = asString(r?.browserLabel);
    const ipRegion = asString(r?.ipRegion);
    rows.push({
      sessionId,
      origin,
      ...(browserLabel ? { browserLabel } : {}),
      ...(ipRegion ? { ipRegion } : {}),
      approverPhoneId,
      createdAt,
      expiresAt,
      lastActiveAt,
      connected: r?.connected === true,
    });
  }
  return rows.length === 0 ? EMPTY_SESSIONS : rows;
}

export async function refreshWebSessions(opts?: { readonly silent?: boolean }): Promise<void> {
  const config = activeConfig();
  if (!config) {
    if (state.phase === "idle") {
      emit({ ...state, phase: "ready", sessions: EMPTY_SESSIONS, error: null, nowMs: Date.now() });
    }
    return;
  }
  if (inFlight && opts?.silent) return;
  hydratedKey = `${config.baseUrl}\0${config.token}`;
  inFlight = true;
  if (!opts?.silent && state.phase === "idle") {
    emit({ ...state, phase: "loading", error: null });
  }
  try {
    const res = await activeFetch()(`${config.baseUrl}/api/account/web-sessions`, {
      method: "GET",
      cache: "no-store",
      headers: authHeaders(config.token),
    });
    if (res.status === 404) {
      emit({ ...state, phase: "ready", sessions: EMPTY_SESSIONS, error: null, nowMs: Date.now() });
      syncTickTimer();
      return;
    }
    if (!res.ok) {
      let msg = webT("appError.webSessionsLoadFailedStatus", { status: res.status });
      try {
        const body = asRecord(await res.json());
        msg = asString(body?.message) ?? asString(body?.error) ?? msg;
      } catch {
        // Ignore non-JSON bodies.
      }
      emit({ ...state, phase: "error", error: msg, nowMs: Date.now() });
      return;
    }
    const rawBody = await res.json();
    const sessions = parseSessionRows(rawBody);
    const bodyRec = asRecord(rawBody);
    const serverPending = Array.isArray(bodyRec?.pendingRevocations)
      ? bodyRec.pendingRevocations.filter((v): v is string => typeof v === "string" && v.length > 0)
      : [];
    const serverPendingAll = bodyRec?.pendingRevokeAll === true;
    const storageBroken = bodyRec?.storageBroken === true;
    const remainingIds = new Set(sessions.map((s) => s.sessionId));
    const mergedPending = new Set<string>(
      state.pendingRevokeIds.filter((id) => remainingIds.has(id)),
    );
    for (const id of serverPending) mergedPending.add(id);
    if (serverPendingAll) {
      for (const s of sessions) mergedPending.add(s.sessionId);
    }
    const nextPending = Array.from(mergedPending);
    emit({
      ...state,
      phase: "ready",
      sessions,
      pendingRevokeIds: nextPending.length === 0 ? EMPTY_IDS : nextPending,
      error: storageBroken
        ? webT("appError.webSessionsBlocked")
        : null,
      nowMs: Date.now(),
    });
    syncTickTimer();
  } catch (err) {
    if (!opts?.silent) {
      emit({
        ...state,
        phase: "error",
        error: err instanceof Error ? err.message : webT("appError.webSessionsLoadFailed"),
        nowMs: Date.now(),
      });
    }
  } finally {
    inFlight = false;
  }
}

export async function revokeWebSession(sessionId: string): Promise<WebSessionRevokeResult> {
  const config = activeConfig();
  if (!config) return { ok: false, message: webT("appError.localHostUnavailable") };
  const nextRevoking = state.revokingIds.includes(sessionId)
    ? state.revokingIds
    : [...state.revokingIds, sessionId];
  emit({ ...state, revokingIds: nextRevoking, error: null });
  try {
    const res = await activeFetch()(`${config.baseUrl}/api/account/web-sessions/revoke`, {
      method: "POST",
      cache: "no-store",
      headers: authHeaders(config.token, true),
      body: JSON.stringify({ sessionId }),
    });
    if (!res.ok) {
      let msg = webT("appError.webSessionRevokeFailedStatus", { status: res.status });
      try {
        const body = asRecord(await res.json());
        msg = asString(body?.message) ?? asString(body?.error) ?? msg;
      } catch {
        // Ignore non-JSON bodies.
      }
      emit({
        ...state,
        revokingIds: state.revokingIds.filter((id) => id !== sessionId),
        error: msg,
        nowMs: Date.now(),
      });
      return { ok: false, message: msg };
    }
    const body = asRecord(await res.json());
    const status: WebSessionRevokeStatus = body?.status === "pending_revoke" ? "pending_revoke" : "revoked";
    const remainingRevoking = state.revokingIds.filter((id) => id !== sessionId);
    const nextAlert = state.alert?.sessionId === sessionId ? null : state.alert;
    if (status === "pending_revoke") {
      const nextPending = state.pendingRevokeIds.includes(sessionId)
        ? state.pendingRevokeIds
        : [...state.pendingRevokeIds, sessionId];
      emit({
        ...state,
        revokingIds: remainingRevoking,
        pendingRevokeIds: nextPending,
        lastRevokeStatus: "pending_revoke",
        alert: nextAlert,
        error: null,
        nowMs: Date.now(),
      });
    } else {
      const nextSessions = state.sessions.filter((s) => s.sessionId !== sessionId);
      emit({
        ...state,
        sessions: nextSessions.length === 0 ? EMPTY_SESSIONS : nextSessions,
        revokingIds: remainingRevoking,
        pendingRevokeIds: state.pendingRevokeIds.filter((id) => id !== sessionId),
        lastRevokeStatus: "revoked",
        alert: nextAlert,
        error: null,
        nowMs: Date.now(),
      });
      syncTickTimer();
    }
    return { ok: true, status };
  } catch (err) {
    const msg = err instanceof Error ? err.message : webT("appError.webSessionRevokeFailed");
    emit({
      ...state,
      revokingIds: state.revokingIds.filter((id) => id !== sessionId),
      error: msg,
      nowMs: Date.now(),
    });
    return { ok: false, message: msg };
  }
}

export async function revokeAllWebSessions(): Promise<WebSessionRevokeResult> {
  const config = activeConfig();
  if (!config) return { ok: false, message: webT("appError.localHostUnavailable") };
  emit({ ...state, revokingAll: true, error: null });
  try {
    const res = await activeFetch()(`${config.baseUrl}/api/account/web-sessions/revoke`, {
      method: "POST",
      cache: "no-store",
      headers: authHeaders(config.token, true),
      body: JSON.stringify({ all: true }),
    });
    if (!res.ok) {
      let msg = webT("appError.webSessionsRevokeFailedStatus", { status: res.status });
      try {
        const body = asRecord(await res.json());
        msg = asString(body?.message) ?? asString(body?.error) ?? msg;
      } catch {
        // Ignore non-JSON bodies.
      }
      emit({ ...state, revokingAll: false, error: msg, nowMs: Date.now() });
      return { ok: false, message: msg };
    }
    const body = asRecord(await res.json());
    const status: WebSessionRevokeStatus = body?.status === "pending_revoke" ? "pending_revoke" : "revoked";
    if (status === "pending_revoke") {
      emit({
        ...state,
        revokingAll: false,
        pendingRevokeIds: state.sessions.map((s) => s.sessionId),
        lastRevokeStatus: "pending_revoke",
        alert: null,
        error: null,
        nowMs: Date.now(),
      });
    } else {
      emit({
        ...state,
        sessions: EMPTY_SESSIONS,
        revokingAll: false,
        pendingRevokeIds: EMPTY_IDS,
        lastRevokeStatus: "revoked",
        alert: null,
        error: null,
        nowMs: Date.now(),
      });
      syncTickTimer();
    }
    return { ok: true, status };
  } catch (err) {
    const msg = err instanceof Error ? err.message : webT("appError.webSessionsRevokeFailed");
    emit({ ...state, revokingAll: false, error: msg, nowMs: Date.now() });
    return { ok: false, message: msg };
  }
}

export function dismissWebSessionAlert(): void {
  if (state.alert === null) return;
  emit({ ...state, alert: null, nowMs: Date.now() });
}

export function pushWebSessionAlert(alert: TemporaryWebSessionAlert): void {
  emit({ ...state, alert, nowMs: Date.now() });
  void refreshWebSessions({ silent: true });
}

function subscribeBase(listener: () => void): () => void {
  listeners.add(listener);
  const config = activeConfig();
  if (config && hydratedKey !== `${config.baseUrl}\0${config.token}`) {
    void refreshWebSessions({ silent: state.phase !== "idle" });
  }
  syncTickTimer();
  return () => {
    listeners.delete(listener);
    syncTickTimer();
  };
}

const clientSubscribers = new WeakMap<HostClient, (listener: () => void) => () => void>();

function subscribeWithClient(client: HostClient | null): (listener: () => void) => () => void {
  if (client === null) return subscribeBase;
  let sub = clientSubscribers.get(client);
  if (!sub) {
    let refCount = 0;
    let unsubAlert: (() => void) | null = null;
    sub = (listener: () => void) => {
      refCount += 1;
      if (refCount === 1) {
        unsubAlert = client.subscribeTemporaryWebSessionAlert((alert) => {
          pushWebSessionAlert(alert);
        });
      }
      const unsubBase = subscribeBase(listener);
      return () => {
        unsubBase();
        refCount -= 1;
        if (refCount === 0 && unsubAlert !== null) {
          unsubAlert();
          unsubAlert = null;
        }
      };
    };
    clientSubscribers.set(client, sub);
  }
  return sub;
}

export function getWebSessionsSnapshot(): WebSessionsSnapshot {
  return state;
}

export function useWebSessionsStore(client: HostClient | null = null): WebSessionsSnapshot {
  const subscribe = subscribeWithClient(client);
  return useSyncExternalStore(subscribe, getWebSessionsSnapshot, getWebSessionsSnapshot);
}

export const webSessionsStore = {
  getSnapshot: getWebSessionsSnapshot,
  refresh: refreshWebSessions,
  revoke: revokeWebSession,
  revokeAll: revokeAllWebSessions,
  dismissAlert: dismissWebSessionAlert,
  pushAlert: pushWebSessionAlert,
  /** Test-only store reset & dependency injection hook. */
  __resetForTests(opts?: {
    readonly snapshot?: Partial<WebSessionsSnapshot>;
    readonly config?: FleetHostHttpConfig | null;
    readonly fetchImpl?: FetchLike;
  }): void {
    if (tickTimer !== null) {
      clearInterval(tickTimer);
      tickTimer = null;
    }
    hydratedKey = null;
    inFlight = false;
    testConfigOverride = opts?.config;
    testFetchOverride = opts?.fetchImpl;
    state = { ...makeInitialSnapshot(), ...opts?.snapshot };
    for (const listener of listeners) listener();
  },
};
