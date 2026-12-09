// Local-UI HTTP client & external store for GOAT 2 Cloud Auth (`/api/account/*`, frozen contract #264).
// Uses `resolveHostHttpConfig()` + Bearer `ui_token` (never handles or stores raw cloud JWTs in the browser)
// and gracefully no-ops in fake/demo/unit-test environments unless a preview fixture or test override is active.
import { useSyncExternalStore } from "react";
import { resolveHostHttpConfig, type FleetHostHttpConfig } from "../fleet/fleetControlClient.ts";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { refreshActiveMachineIdentity } from "../identity/machineIdentity.ts";
import type { AccountSignInFlow } from "../settings/AccountSignInSheet.tsx";
import type { EarlyAccessRedeemOutcome } from "../settings/EarlyAccessRedeemCard.tsx";
import { resetCloudAccountManageStore } from "./cloudAccountManage.ts";
import {
  asNullableNumber,
  asRecord,
  asString,
  buildFakeAccountSnapshot,
  DEFAULT_LOGIN_URL,
  parseCloudAccountStatus,
  parseEarlyAccessInfo,
  type AuthGateFakeScene,
  type CloudAccountStatusPayload,
  type CloudAccountStoreSnapshot,
  type CloudAuthProvider,
  type CloudEarlyAccessInfo,
  type CloudLoginStartPayload,
  type CloudRedeemPayload,
} from "./cloudAccountCodec.ts";

export {
  buildFakeAccountSnapshot,
  isAuthGateFakeScene,
  parseCloudAccountStatus,
  parseEarlyAccessInfo,
  toAccountSessionState,
  toEarlyAccessSummary,
  type AuthGateFakeScene,
  type CloudAccountInfo,
  type CloudAccountStatusPayload,
  type CloudAccountStoreSnapshot,
  type CloudAuthProvider,
  type CloudEarlyAccessInfo,
  type CloudLoginStartPayload,
  type CloudProviderAvailability,
  type CloudRedeemPayload,
} from "./cloudAccountCodec.ts";

export const CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY = "goat2.authGate.skippedLocal";

function readSkippedLocalFlag(): boolean {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      return window.localStorage.getItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY) === "1";
    }
  } catch {
    // Ignore storage access errors in restricted sandboxes.
  }
  return false;
}

function writeSkippedLocalFlag(skipped: boolean): void {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      if (skipped) {
        window.localStorage.setItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY, "1");
      } else {
        window.localStorage.removeItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY);
      }
    }
  } catch {
    // Ignore storage access errors in restricted sandboxes.
  }
}

type FetchLike = typeof fetch;

function authHeaders(token: string, jsonBody = false): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token.length > 0) headers.Authorization = `Bearer ${token}`;
  if (jsonBody) headers["Content-Type"] = "application/json";
  return headers;
}

class AccountHttpError extends Error {
  readonly status: number;
  readonly code: string | null;
  constructor(message: string, status: number, code: string | null) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

async function readErrorDetails(res: Response, fallback: string): Promise<{ message: string; code: string | null }> {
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
    const details = await readErrorDetails(res, `account status failed (${res.status})`);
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
    throw new Error(await readErrorMessage(res, `sign-in start failed (${res.status})`));
  }
  const rec = asRecord(await res.json());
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
    throw new Error(await readErrorMessage(res, `sign-in handoff failed (${res.status})`));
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
    const details = await readErrorDetails(res, `sign-in completion failed (${res.status})`);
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
    throw new Error(await readErrorMessage(res, `invite redeem failed (${res.status})`));
  }
  const rec = asRecord(await res.json());
  const earlyAccess = parseEarlyAccessInfo(rec?.earlyAccess ?? rec);
  if (!earlyAccess) throw new Error("malformed invite redeem response");
  return {
    earlyAccess,
    message: asString(rec?.message),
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

// ---------- Shared Reactive External Store (zero component useEffects) ----------

function makeInitialSnapshot(): CloudAccountStoreSnapshot {
  return {
    phase: "idle",
    data: null,
    error: null,
    pendingLogin: null,
    loginExpired: false,
    loginError: null,
    busyAction: null,
    nowMs: Date.now(),
    fakeMode: null,
    skippedLocal: readSkippedLocalFlag(),
  };
}

let state: CloudAccountStoreSnapshot = makeInitialSnapshot();
const listeners = new Set<() => void>();
let hydratedForKey: string | null = null;
let pollTimer: ReturnType<typeof setInterval> | null = null;
let statusPollTimer: ReturnType<typeof setInterval> | null = null;
let tickTimer: ReturnType<typeof setInterval> | null = null;
let penRetryTimer: ReturnType<typeof setTimeout> | null = null;
let penRetryAttempts = 0;
let removeFocusListeners: (() => void) | null = null;
let removeStoreFocusListeners: (() => void) | null = null;
let stopDesktopEndpointWatch: (() => void) | null = null;
let lastBackgroundRefreshAt = 0;
let loginGeneration = 0;
let loginAbort: AbortController | null = null;
let completeInFlight = false;
let statusRefreshInFlight = false;
let testConfigOverride: FleetHostHttpConfig | null | undefined;
let testFetchOverride: FetchLike | undefined;

const PEN_RETRY_DELAYS_MS = [2000, 3000, 5000, 8000, 10000] as const;
const BACKGROUND_FOCUS_COOLDOWN_MS = 8000;

function configKey(config: FleetHostHttpConfig): string {
  return `${config.baseUrl}\0${config.token}`;
}

function emit(next: CloudAccountStoreSnapshot): void {
  state = next;
  for (const listener of listeners) listener();
}

function clearPenRetryTimer(): void {
  if (penRetryTimer !== null) {
    clearTimeout(penRetryTimer);
    penRetryTimer = null;
  }
}

function stopLoginTimers(): void {
  loginGeneration += 1;
  if (loginAbort !== null) {
    loginAbort.abort();
    loginAbort = null;
  }
  if (pollTimer !== null) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
  if (statusPollTimer !== null) {
    clearInterval(statusPollTimer);
    statusPollTimer = null;
  }
  if (tickTimer !== null) {
    clearInterval(tickTimer);
    tickTimer = null;
  }
  if (removeFocusListeners !== null) {
    removeFocusListeners();
    removeFocusListeners = null;
  }
  completeInFlight = false;
  statusRefreshInFlight = false;
}

function activeConfig(): FleetHostHttpConfig | null {
  if (testConfigOverride !== undefined) return testConfigOverride;
  return resolveHostHttpConfig();
}

function activeFetch(): FetchLike {
  return testFetchOverride ?? globalThis.fetch;
}

export function skipCloudAuthGateLocally(): void {
  stopLoginTimers();
  if (state.fakeMode === null) {
    writeSkippedLocalFlag(true);
  }
  emit({
    ...state,
    skippedLocal: true,
    pendingLogin: null,
    loginExpired: false,
    loginError: null,
    busyAction: null,
    nowMs: Date.now(),
  });
}

export function clearCloudAuthGateSkip(): void {
  if (state.fakeMode === null) {
    writeSkippedLocalFlag(false);
  }
  if (state.skippedLocal) {
    emit({ ...state, skippedLocal: false, nowMs: Date.now() });
  }
}

export function configureCloudAccountFakeScene(scene: AuthGateFakeScene | null): void {
  stopLoginTimers();
  if (scene === null) {
    if (state.fakeMode !== null) {
      hydratedForKey = null;
      emit(makeInitialSnapshot());
    }
    return;
  }
  if (state.fakeMode === scene) return;
  hydratedForKey = `fake:${scene}`;
  emit(buildFakeAccountSnapshot(scene));
}

export async function refreshCloudAccountStatus(opts?: {
  readonly silent?: boolean;
}): Promise<CloudAccountStatusPayload | null> {
  if (state.fakeMode !== null) return state.data;
  const config = activeConfig();
  if (!config) return null;
  if (opts?.silent && statusRefreshInFlight) return state.data;
  const key = configKey(config);
  hydratedForKey = key;
  statusRefreshInFlight = true;
  clearPenRetryTimer();
  const prevAuth = state.data?.authenticated ?? null;
  const prevAcctId = state.data?.account?.accountId ?? null;
  if (!opts?.silent) {
    emit({
      ...state,
      phase: state.data ? state.phase : "loading",
      busyAction: state.data ? "retry" : null,
      error: null,
    });
  }
  try {
    const data = await fetchCloudAccountStatus(config, activeFetch());
    penRetryAttempts = 0;
    const authChanged = prevAuth !== data.authenticated || prevAcctId !== (data.account?.accountId ?? null);
    if (data.authenticated) {
      stopLoginTimers();
      writeSkippedLocalFlag(false);
      emit({
        ...state,
        phase: "ready",
        data,
        error: null,
        pendingLogin: null,
        loginExpired: false,
        loginError: null,
        skippedLocal: false,
        busyAction: null,
        nowMs: Date.now(),
      });
    } else {
      emit({
        ...state,
        phase: "ready",
        data,
        error: null,
        busyAction: opts?.silent ? state.busyAction : null,
        nowMs: Date.now(),
      });
    }
    if (authChanged) {
      refreshActiveMachineIdentity();
    }
    return data;
  } catch (err) {
    if (err instanceof AccountHttpError && err.status === 404) {
      // Host does not expose /api/account/status: keep local-only flow unblocked.
      if (!opts?.silent && state.data === null) {
        emit({ ...state, phase: "idle", error: null, busyAction: null, nowMs: Date.now() });
      }
      return state.data;
    }
    const isPenUnavailable =
      err instanceof AccountHttpError && (err.status === 503 || err.code === "pen_unavailable");
    if (isPenUnavailable) {
      // Preserve any previously signed-in snapshot across transient Pen restarts/warm-up
      // instead of kicking the user to the Sign-In gate, and schedule bounded retry.
      const hasMoreRetries = listeners.size > 0 && penRetryAttempts < PEN_RETRY_DELAYS_MS.length;
      if (hasMoreRetries) {
        const delay = PEN_RETRY_DELAYS_MS[penRetryAttempts] ?? 5000;
        penRetryAttempts += 1;
        penRetryTimer = setTimeout(() => {
          penRetryTimer = null;
          void refreshCloudAccountStatus({ silent: true });
        }, delay);
        return state.data;
      }
      if (state.data === null) {
        const message = err.message || "Network service is starting up.";
        emit({ ...state, phase: "error", error: message, busyAction: null, nowMs: Date.now() });
      }
      return state.data;
    }
    if (!opts?.silent) {
      const message = err instanceof Error ? err.message : "Could not reach host account service";
      emit({ ...state, phase: "error", error: message, busyAction: null, nowMs: Date.now() });
    }
    return null;
  } finally {
    statusRefreshInFlight = false;
  }
}

function startLoginCompletionPolling(login: CloudLoginStartPayload): void {
  stopLoginTimers();
  const gen = loginGeneration;
  let expiringCheckInFlight = false;
  const expireAfterFinalCheck = (now: number): void => {
    if (expiringCheckInFlight || gen !== loginGeneration) return;
    if (state.fakeMode !== null) {
      stopLoginTimers();
      emit({ ...state, loginExpired: true, nowMs: now });
      return;
    }
    expiringCheckInFlight = true;
    void refreshCloudAccountStatus({ silent: true }).finally(() => {
      expiringCheckInFlight = false;
      if (gen !== loginGeneration || state.data?.authenticated || !state.pendingLogin) return;
      stopLoginTimers();
      emit({ ...state, loginExpired: true, nowMs: Date.now() });
    });
  };
  tickTimer = setInterval(() => {
    if (gen !== loginGeneration) return;
    const now = Date.now();
    if (state.pendingLogin && now >= state.pendingLogin.expiresAtMs) {
      expireAfterFinalCheck(now);
      return;
    }
    emit({ ...state, nowMs: now });
  }, 1000);

  if (state.fakeMode !== null) return;
  if (!activeConfig()) return;
  const intervalMs = Math.max(2000, login.intervalSec * 1000);

  const attemptCompleteOnce = (): void => {
    if (gen !== loginGeneration || completeInFlight || !state.pendingLogin) return;
    const liveConfig = activeConfig();
    if (!liveConfig) return;
    if (Date.now() >= state.pendingLogin.expiresAtMs) {
      expireAfterFinalCheck(Date.now());
      return;
    }
    completeInFlight = true;
    const currentLogin = state.pendingLogin;
    const controller = new AbortController();
    loginAbort = controller;
    void completeCloudAccountLogin(
      liveConfig,
      {
        provider: currentLogin.provider,
        deviceCode: currentLogin.deviceCode,
        ...(state.data?.loginUrl ? { loginUrl: state.data.loginUrl } : {}),
      },
      activeFetch(),
      controller.signal,
    )
      .then((updated) => {
        if (gen !== loginGeneration || controller.signal.aborted) return;
        if (updated.authenticated) {
          stopLoginTimers();
          writeSkippedLocalFlag(false);
          emit({
            ...state,
            phase: "ready",
            data: updated,
            error: null,
            pendingLogin: null,
            loginExpired: false,
            loginError: null,
            skippedLocal: false,
            busyAction: null,
            nowMs: Date.now(),
          });
          refreshActiveMachineIdentity();
        }
      })
      .catch(async (err: unknown) => {
        if (gen !== loginGeneration || controller.signal.aborted) return;
        const msg = err instanceof Error ? err.message : "";
        const isExplicitRefusal = /denied|other mesh|deleting|conflict/i.test(msg);
        if (!isExplicitRefusal) {
          // Double-check live /api/account/status for transient races (never on explicit denial/conflict).
          const latest = await refreshCloudAccountStatus({ silent: true });
          if (gen !== loginGeneration || latest?.authenticated || !state.pendingLogin) return;
        }
        // Pending / slow_down / pre-expiry long-poll timeouts are expected while user completes browser sign-in.
        if (
          !/pending|slow_down|authorization_pending|428|pen request timed out/i.test(msg) &&
          msg.length > 0
        ) {
          emit({ ...state, loginError: msg, nowMs: Date.now() });
        }
      })
      .finally(() => {
        if (loginAbort === controller) {
          loginAbort = null;
          if (gen === loginGeneration) completeInFlight = false;
        }
      });
  };

  // Fire login completion immediately (0ms) instead of waiting 5s for the first tick.
  attemptCompleteOnce();
  pollTimer = setInterval(attemptCompleteOnce, intervalMs);

  // Simultaneously poll GET /api/account/status every 2000ms for instant unlock even while
  // completeCloudAccountLogin is long-polling or blocked in Pen.
  statusPollTimer = setInterval(() => {
    if (!state.pendingLogin) return;
    void refreshCloudAccountStatus({ silent: true });
  }, 2000);

  // Immediately refresh when the user returns from the OS browser, wakes from sleep, or regains network.
  if (typeof window !== "undefined") {
    const onFocus = (): void => {
      if (!state.pendingLogin) return;
      void refreshCloudAccountStatus({ silent: true });
    };
    const onVisibility = (): void => {
      if (typeof document !== "undefined" && document.visibilityState === "visible" && state.pendingLogin) {
        void refreshCloudAccountStatus({ silent: true });
      }
    };
    const onResume = (): void => {
      if (gen !== loginGeneration || !state.pendingLogin) return;
      // Abort only a wedged in-flight complete request without resetting timers or generation.
      if (loginAbort !== null) {
        loginAbort.abort();
        loginAbort = null;
        completeInFlight = false;
      }
      void refreshCloudAccountStatus({ silent: true });
      attemptCompleteOnce();
    };
    window.addEventListener("focus", onFocus);
    window.addEventListener("online", onResume);
    const unsubWake = window.goat2Desktop?.onSystemWake?.(onResume);
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onVisibility);
    }
    removeFocusListeners = () => {
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("online", onResume);
      unsubWake?.();
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onVisibility);
      }
    };
  }
}

/** beginCloudSignIn had no host to ask (no host connection config), so no sign-in started. */
export class CloudSignInUnavailableError extends Error {
  constructor() {
    super("no GOAT host to start sign-in with");
    this.name = "CloudSignInUnavailableError";
  }
}

export async function beginCloudSignIn(provider: CloudAuthProvider): Promise<AccountSignInFlow | void> {
  if (state.fakeMode !== null) {
    const now = Date.now();
    const fakeLogin: CloudLoginStartPayload = {
      provider,
      deviceCode: `fake_${provider}_code`,
      userCode: "8HZE-9X0V",
      verificationUri: `${DEFAULT_LOGIN_URL}/device?code=8HZE-9X0V`,
      directOAuthUrl: `${DEFAULT_LOGIN_URL}/v1/oauth/${provider}/start?code=8HZE-9X0V&callback=http%3A%2F%2F127.0.0.1%3A4193%2Fapi%2Faccount%2Foauth%2Fcallback&state=fake_state`,
      expiresAtMs: now + 9 * 60 * 1000,
      intervalSec: 5,
    };
    emit({ ...state, pendingLogin: fakeLogin, loginExpired: false, loginError: null, skippedLocal: false, nowMs: now });
    startLoginCompletionPolling(fakeLogin);
    return {
      mode: "device_code",
      userCode: fakeLogin.userCode,
      verificationUrl: fakeLogin.directOAuthUrl ?? fakeLogin.verificationUri,
      expiresAt: new Date(fakeLogin.expiresAtMs).toISOString(),
    };
  }
  const config = activeConfig();
  // Saying nothing here left "Continue with Google" looking dead; the caller shows why instead.
  if (!config) throw new CloudSignInUnavailableError();
  emit({ ...state, busyAction: provider, loginError: null, loginExpired: false });
  try {
    const login = await startCloudAccountLogin(config, provider, state.data?.loginUrl, activeFetch());
    emit({
      ...state,
      busyAction: null,
      pendingLogin: login,
      loginExpired: false,
      loginError: null,
      nowMs: Date.now(),
    });
    startLoginCompletionPolling(login);
    return {
      mode: "device_code",
      userCode: login.userCode,
      verificationUrl: login.directOAuthUrl ?? login.verificationUri,
      expiresAt: new Date(login.expiresAtMs).toISOString(),
    };
  } catch (err) {
    const msg = err instanceof Error ? err.message : "Could not start sign-in";
    emit({ ...state, busyAction: null, loginError: msg });
    throw err;
  }
}

export async function submitCloudLoginHandoff(rawHandoffCode: string): Promise<CloudAccountStatusPayload | null> {
  const handoffCode = rawHandoffCode.trim();
  if (handoffCode.length === 0) {
    throw new Error("Enter the handoff code copied from your browser.");
  }
  if (state.fakeMode !== null) {
    if (handoffCode.toUpperCase() === "INVALID") {
      throw new Error("Invalid or expired handoff code.");
    }
    const signedIn = buildFakeAccountSnapshot("fleet-unified");
    stopLoginTimers();
    emit({ ...signedIn, fakeMode: state.fakeMode });
    return signedIn.data;
  }
  const config = activeConfig();
  if (!config) throw new Error("Local host is not connected.");
  const deviceCode = state.pendingLogin?.deviceCode;
  const parsed = await redeemCloudLoginHandoff(
    config,
    { handoffCode, ...(deviceCode ? { deviceCode } : {}) },
    activeFetch(),
  );
  if (parsed?.authenticated) {
    stopLoginTimers();
    writeSkippedLocalFlag(false);
    emit({
      ...state,
      phase: "ready",
      data: parsed,
      error: null,
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      skippedLocal: false,
      busyAction: null,
      nowMs: Date.now(),
    });
    refreshActiveMachineIdentity();
    return parsed;
  }
  const refreshed = await refreshCloudAccountStatus({ silent: true });
  return refreshed ?? parsed;
}

export function cancelCloudSignIn(): void {
  stopLoginTimers();
  emit({ ...state, pendingLogin: null, loginExpired: false, loginError: null, busyAction: null });
}

export async function submitCloudInviteRedeem(code: string): Promise<EarlyAccessRedeemOutcome> {
  if (state.fakeMode !== null) {
    const normalized = code.trim().toUpperCase();
    if (normalized === "GOAT-FAIL-0000") {
      throw new Error("Invalid or already-used invite code.");
    }
    const upgraded: CloudEarlyAccessInfo = {
      status: "earlyAccess",
      relayAllowed: true,
      tier: "pro",
      hostsUsed: 1,
      maxHosts: 15,
      phonesUsed: 0,
      maxPhones: 5,
      allowProxy: false,
      monthlyCapBytes: 1000 * 1024 * 1024 * 1024,
    };
    if (state.data) {
      emit({
        ...state,
        data: { ...state.data, authGateRequired: false, earlyAccess: upgraded },
        busyAction: null,
      });
    }
    return {
      status: upgraded.status,
      relayAllowed: upgraded.relayAllowed,
      tier: upgraded.tier,
      hostsUsed: upgraded.hostsUsed,
      maxHosts: upgraded.maxHosts,
      phonesUsed: upgraded.phonesUsed,
      maxPhones: upgraded.maxPhones,
      allowProxy: false,
      monthlyCapBytes: upgraded.monthlyCapBytes,
    };
  }
  const config = activeConfig();
  if (!config) throw new Error("Local host is not connected.");
  emit({ ...state, busyAction: "redeem" });
  try {
    const res = await redeemCloudInviteCode(config, code, state.data?.loginUrl, activeFetch());
    if (state.data) {
      emit({
        ...state,
        data: {
          ...state.data,
          authGateRequired: res.earlyAccess.relayAllowed ? false : state.data.authGateRequired,
          earlyAccess: res.earlyAccess,
        },
        busyAction: null,
      });
    } else {
      emit({ ...state, busyAction: null });
    }
    return {
      status: res.earlyAccess.status,
      relayAllowed: res.earlyAccess.relayAllowed,
      tier: res.earlyAccess.tier,
      hostsUsed: res.earlyAccess.hostsUsed,
      maxHosts: res.earlyAccess.maxHosts,
      phonesUsed: res.earlyAccess.phonesUsed,
      maxPhones: res.earlyAccess.maxPhones,
      allowProxy: false,
      monthlyCapBytes: res.earlyAccess.monthlyCapBytes,
      message: res.message,
    };
  } catch (err) {
    emit({ ...state, busyAction: null });
    throw err;
  }
}

export async function signOutCloudAccount(): Promise<void> {
  stopLoginTimers();
  if (state.fakeMode !== null) {
    emit(buildFakeAccountSnapshot("auth-gate"));
    return;
  }
  const config = activeConfig();
  if (!config) return;
  emit({ ...state, busyAction: "logout" });
  try {
    const data = await logoutCloudAccount(config, activeFetch());
    writeSkippedLocalFlag(false);
    emit({
      ...state,
      phase: "ready",
      data,
      error: null,
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      skippedLocal: false,
      busyAction: null,
      nowMs: Date.now(),
    });
    refreshActiveMachineIdentity();
  } catch (err) {
    const msg = err instanceof Error ? err.message : "Could not sign out";
    emit({ ...state, busyAction: null, error: msg });
    throw err;
  }
}

function attachStoreWatchers(): void {
  if (stopDesktopEndpointWatch === null && testConfigOverride === undefined) {
    stopDesktopEndpointWatch = subscribeDesktopHostEndpoint(() => {
      if (state.fakeMode !== null) return;
      const next = activeConfig();
      if (next && hydratedForKey !== configKey(next)) {
        void refreshCloudAccountStatus({ silent: state.data !== null });
      }
    });
  }
  if (removeStoreFocusListeners === null && typeof window !== "undefined") {
    const onFocusOrVisible = (): void => {
      if (state.fakeMode !== null || state.pendingLogin !== null) return;
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      const now = Date.now();
      if (now - lastBackgroundRefreshAt < BACKGROUND_FOCUS_COOLDOWN_MS) return;
      lastBackgroundRefreshAt = now;
      void refreshCloudAccountStatus({ silent: true });
    };
    window.addEventListener("focus", onFocusOrVisible);
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onFocusOrVisible);
    }
    removeStoreFocusListeners = () => {
      window.removeEventListener("focus", onFocusOrVisible);
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onFocusOrVisible);
      }
    };
  }
}

function detachStoreWatchers(): void {
  clearPenRetryTimer();
  if (stopDesktopEndpointWatch !== null) {
    stopDesktopEndpointWatch();
    stopDesktopEndpointWatch = null;
  }
  if (removeStoreFocusListeners !== null) {
    removeStoreFocusListeners();
    removeStoreFocusListeners = null;
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  attachStoreWatchers();
  if (state.fakeMode === null) {
    const config = activeConfig();
    if (config && hydratedForKey !== configKey(config)) {
      void refreshCloudAccountStatus({ silent: state.data !== null });
    }
    if (state.pendingLogin !== null && pollTimer === null && Date.now() < state.pendingLogin.expiresAtMs) {
      startLoginCompletionPolling(state.pendingLogin);
    }
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      stopLoginTimers();
      detachStoreWatchers();
    }
  };
}

function getSnapshot(): CloudAccountStoreSnapshot {
  return state;
}

function noopSubscribe(): () => void {
  return () => {};
}

export function useCloudAccountStore(enabled = true): CloudAccountStoreSnapshot {
  return useSyncExternalStore(enabled ? subscribe : noopSubscribe, getSnapshot, getSnapshot);
}

/** Internal bridge for sibling `cloudAccountManage.ts` (keeps `cloudAccountClient.ts` < 1000 lines). */
export function getCloudAccountHttpBridge(): {
  readonly config: FleetHostHttpConfig | null;
  readonly fetchImpl: FetchLike;
  readonly snapshot: CloudAccountStoreSnapshot;
} {
  return { config: activeConfig(), fetchImpl: activeFetch(), snapshot: state };
}

/** Apply an authoritative `AccountStatusPayload` returned by unbind/delete back into the reactive store. */
export function applyCloudAccountStatusUpdate(data: CloudAccountStatusPayload): void {
  stopLoginTimers();
  if (!data.authenticated) {
    writeSkippedLocalFlag(false);
  }
  emit({
    ...state,
    phase: "ready",
    data,
    error: null,
    pendingLogin: null,
    loginExpired: false,
    loginError: null,
    skippedLocal: false,
    busyAction: null,
    nowMs: Date.now(),
  });
  refreshActiveMachineIdentity();
}

/** Test-only store reset & dependency injection hook. */
export function __resetCloudAccountStoreForTests(opts?: {
  readonly snapshot?: CloudAccountStoreSnapshot;
  readonly config?: FleetHostHttpConfig | null;
  readonly fetchImpl?: FetchLike;
}): void {
  stopLoginTimers();
  detachStoreWatchers();
  hydratedForKey = null;
  penRetryAttempts = 0;
  lastBackgroundRefreshAt = 0;
  testConfigOverride = opts?.config;
  testFetchOverride = opts?.fetchImpl;
  resetCloudAccountManageStore();
  emit(opts?.snapshot ?? makeInitialSnapshot());
}
