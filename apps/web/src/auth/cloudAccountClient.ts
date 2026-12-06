// Local-UI HTTP client & external store for GOAT 2 Cloud Auth (`/api/account/*`, frozen contract #264).
// Uses `resolveHostHttpConfig()` + Bearer `ui_token` (never handles or stores raw cloud JWTs in the browser)
// and gracefully no-ops in fake/demo/unit-test environments unless a preview fixture or test override is active.
import { useSyncExternalStore } from "react";
import { resolveHostHttpConfig, type FleetHostHttpConfig } from "../fleet/fleetControlClient.ts";
import type { AccountProfile, AccountSessionState } from "../settings/AccountSettingsPage.tsx";
import type { AccountSignInFlow } from "../settings/AccountSignInSheet.tsx";
import type { EarlyAccessRedeemOutcome, EarlyAccessSummary, EarlyAccessTier } from "../settings/EarlyAccessRedeemCard.tsx";

export type CloudAuthProvider = "google" | "github";
export type CloudProviderAvailability = "enabled" | "disabled";

export interface CloudAccountInfo {
  readonly accountId: string;
  readonly email: string;
  readonly displayName: string;
  readonly provider: CloudAuthProvider | "apple";
}

export interface CloudEarlyAccessInfo {
  readonly status: "waitlist" | "earlyAccess" | "early_access" | "active";
  readonly relayAllowed: boolean;
  readonly tier: EarlyAccessTier;
  readonly hostsUsed: number | null;
  readonly maxHosts: number | null;
  readonly phonesUsed: number | null;
  readonly maxPhones: number | null;
  readonly allowProxy: false;
  readonly monthlyCapBytes: number | null;
}

export interface CloudAccountStatusPayload {
  readonly authenticated: boolean;
  readonly authGateRequired: boolean;
  readonly status: "anonymous" | "signed_in" | "error";
  readonly loginUrl: string;
  readonly providers: {
    readonly google: CloudProviderAvailability;
    readonly github: CloudProviderAvailability;
  };
  readonly account: CloudAccountInfo | null;
  readonly earlyAccess: CloudEarlyAccessInfo | null;
}

export interface CloudLoginStartPayload {
  readonly provider: CloudAuthProvider;
  readonly deviceCode: string;
  readonly userCode: string;
  readonly verificationUri: string;
  readonly expiresAtMs: number;
  readonly intervalSec: number;
}

export interface CloudRedeemPayload {
  readonly earlyAccess: CloudEarlyAccessInfo;
  readonly message: string | null;
}

export interface CloudAccountStoreSnapshot {
  readonly phase: "idle" | "loading" | "ready" | "error";
  readonly data: CloudAccountStatusPayload | null;
  readonly error: string | null;
  readonly pendingLogin: CloudLoginStartPayload | null;
  readonly loginExpired: boolean;
  readonly loginError: string | null;
  readonly busyAction: "google" | "github" | "redeem" | "logout" | "retry" | null;
  readonly nowMs: number;
  readonly fakeMode: AuthGateFakeScene | null;
  readonly skippedLocal?: boolean;
}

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

export type AuthGateFakeScene = "auth-gate" | "auth-gate-device" | "auth-gate-waitlist" | "fleet-unified";

type FetchLike = typeof fetch;

const DEFAULT_LOGIN_URL = "https://auth.trygoat.ai";

function authHeaders(token: string, jsonBody = false): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token.length > 0) headers.Authorization = `Bearer ${token}`;
  if (jsonBody) headers["Content-Type"] = "application/json";
  return headers;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

function asNullableNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function parseTier(value: unknown): EarlyAccessTier {
  switch (value) {
    case "free":
    case "pro":
    case "ultra":
    case "team":
    case "enterprise":
    case "waitlist":
      return value;
    default:
      return "waitlist";
  }
}

export function parseEarlyAccessInfo(raw: unknown): CloudEarlyAccessInfo | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const rawStatus = asString(rec.status);
  const status =
    rawStatus === "earlyAccess" || rawStatus === "early_access" || rawStatus === "active" || rawStatus === "waitlist"
      ? rawStatus
      : "waitlist";
  return {
    status,
    relayAllowed: rec.relayAllowed === true,
    tier: parseTier(rec.tier),
    hostsUsed: asNullableNumber(rec.hostsUsed),
    maxHosts: asNullableNumber(rec.maxHosts),
    phonesUsed: asNullableNumber(rec.phonesUsed),
    maxPhones: asNullableNumber(rec.maxPhones),
    allowProxy: false,
    monthlyCapBytes: asNullableNumber(rec.monthlyCapBytes),
  };
}

export function parseCloudAccountStatus(raw: unknown): CloudAccountStatusPayload | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const providersRec = asRecord(rec.providers);
  const accountRec = asRecord(rec.account);
  const account: CloudAccountInfo | null = accountRec
    ? {
        accountId: asString(accountRec.accountId) ?? "",
        email: asString(accountRec.email) ?? "",
        displayName: asString(accountRec.displayName) ?? asString(accountRec.email) ?? "",
        provider:
          accountRec.provider === "github" || accountRec.provider === "apple" ? accountRec.provider : "google",
      }
    : null;
  const authenticated = rec.authenticated === true && account !== null && account.accountId.length > 0;
  const rawStatus = asString(rec.status);
  const status: CloudAccountStatusPayload["status"] =
    rawStatus === "signed_in" || authenticated ? "signed_in" : rawStatus === "error" ? "error" : "anonymous";
  return {
    authenticated,
    authGateRequired: rec.authGateRequired === true,
    status,
    loginUrl: asString(rec.loginUrl) ?? DEFAULT_LOGIN_URL,
    providers: {
      google: providersRec?.google === "disabled" ? "disabled" : "enabled",
      github: providersRec?.github === "enabled" ? "enabled" : "disabled",
    },
    account: authenticated ? account : null,
    earlyAccess: authenticated ? parseEarlyAccessInfo(rec.earlyAccess) : null,
  };
}

async function readErrorMessage(res: Response, fallback: string): Promise<string> {
  try {
    const body = asRecord(await res.json());
    const msg = asString(body?.message) ?? asString(body?.error);
    if (msg) return msg;
  } catch {
    // Ignore non-JSON error payloads safely.
  }
  return fallback;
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
    throw new Error(await readErrorMessage(res, `account status failed (${res.status})`));
  }
  const parsed = parseCloudAccountStatus(await res.json());
  if (!parsed) throw new Error("malformed account status response");
  return parsed;
}

export async function startCloudAccountLogin(
  config: FleetHostHttpConfig,
  provider: CloudAuthProvider,
  loginUrl?: string,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<CloudLoginStartPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/login`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify(loginUrl ? { provider, loginUrl } : { provider }),
  });
  if (!res.ok) {
    throw new Error(await readErrorMessage(res, `sign-in start failed (${res.status})`));
  }
  const rec = asRecord(await res.json());
  const deviceCode = asString(rec?.deviceCode);
  const userCode = asString(rec?.userCode);
  const verificationUri = asString(rec?.verificationUri);
  if (!deviceCode || !userCode || !verificationUri) {
    throw new Error("incomplete sign-in response from host");
  }
  const expiresAtMs = asNullableNumber(rec?.expiresAtMs) ?? Date.now() + 10 * 60 * 1000;
  const intervalSec = Math.max(2, Math.min(30, asNullableNumber(rec?.intervalSec) ?? 5));
  return {
    provider: rec?.provider === "github" ? "github" : provider,
    deviceCode,
    userCode,
    verificationUri,
    expiresAtMs,
    intervalSec,
  };
}

export async function completeCloudAccountLogin(
  config: FleetHostHttpConfig,
  payload: { readonly provider: CloudAuthProvider; readonly deviceCode: string; readonly loginUrl?: string },
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<CloudAccountStatusPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/account/login/complete`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify(payload),
  });
  if (!res.ok) {
    throw new Error(await readErrorMessage(res, `sign-in completion failed (${res.status})`));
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

export function isAuthGateFakeScene(scene: string | null | undefined): scene is AuthGateFakeScene {
  return (
    scene === "auth-gate" ||
    scene === "auth-gate-device" ||
    scene === "auth-gate-waitlist" ||
    scene === "fleet-unified"
  );
}

export function buildFakeAccountSnapshot(scene: AuthGateFakeScene, nowMs = Date.now()): CloudAccountStoreSnapshot {
  if (scene === "fleet-unified") {
    return {
      phase: "ready",
      data: {
        authenticated: true,
        authGateRequired: false,
        status: "signed_in",
        loginUrl: DEFAULT_LOGIN_URL,
        providers: { google: "enabled", github: "disabled" },
        account: {
          accountId: "acct_c7c1db28c7e8800027425fdb",
          email: "jun@lidgeai.com",
          displayName: "Jun Kim",
          provider: "google",
        },
        earlyAccess: {
          status: "earlyAccess",
          relayAllowed: true,
          tier: "ultra",
          hostsUsed: 4,
          maxHosts: 100,
          phonesUsed: 2,
          maxPhones: null,
          allowProxy: false,
          monthlyCapBytes: null,
        },
      },
      error: null,
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      busyAction: null,
      nowMs,
      fakeMode: scene,
      skippedLocal: false,
    };
  }
  if (scene === "auth-gate-waitlist") {
    return {
      phase: "ready",
      data: {
        authenticated: true,
        authGateRequired: true,
        status: "signed_in",
        loginUrl: DEFAULT_LOGIN_URL,
        providers: { google: "enabled", github: "disabled" },
        account: {
          accountId: "acct_waitlist_demo_001",
          email: "builder@example.com",
          displayName: "Demo Builder",
          provider: "google",
        },
        earlyAccess: {
          status: "waitlist",
          relayAllowed: false,
          tier: "waitlist",
          hostsUsed: 0,
          maxHosts: 0,
          phonesUsed: 0,
          maxPhones: 0,
          allowProxy: false,
          monthlyCapBytes: 0,
        },
      },
      error: null,
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      busyAction: null,
      nowMs,
      fakeMode: scene,
      skippedLocal: false,
    };
  }
  const pendingLogin: CloudLoginStartPayload | null =
    scene === "auth-gate-device"
      ? {
          provider: "google",
          deviceCode: "demo_device_code_001",
          userCode: "8HZE-9X0V",
          verificationUri: `${DEFAULT_LOGIN_URL}/device?code=8HZE-9X0V`,
          expiresAtMs: nowMs + 9 * 60 * 1000,
          intervalSec: 5,
        }
      : null;
  return {
    phase: "ready",
    data: {
      authenticated: false,
      authGateRequired: true,
      status: "anonymous",
      loginUrl: DEFAULT_LOGIN_URL,
      providers: { google: "enabled", github: "disabled" },
      account: null,
      earlyAccess: null,
    },
    error: null,
    pendingLogin,
    loginExpired: false,
    loginError: null,
    busyAction: null,
    nowMs,
    fakeMode: scene,
    skippedLocal: false,
  };
}

export function toAccountSessionState(snap: CloudAccountStoreSnapshot): AccountSessionState | undefined {
  if (snap.phase === "loading" && snap.data === null) return { status: "loading" };
  if (snap.pendingLogin !== null) {
    const flow: AccountSignInFlow = {
      mode: "device_code",
      userCode: snap.pendingLogin.userCode,
      verificationUrl: snap.pendingLogin.verificationUri,
      expiresAt: new Date(snap.pendingLogin.expiresAtMs).toISOString(),
    };
    return { status: "signing_in", flow };
  }
  if (snap.phase === "error" && snap.data === null) {
    return { status: "disconnected", message: snap.error };
  }
  if (!snap.data) return undefined;
  if (snap.data.authenticated && snap.data.account) {
    const tierName =
      snap.data.earlyAccess?.tier === "ultra"
        ? "Ultra"
        : snap.data.earlyAccess?.tier === "pro"
          ? "Pro"
          : snap.data.earlyAccess?.tier === "free"
            ? "Free"
            : "Waitlist";
    const profile: AccountProfile = {
      accountId: snap.data.account.accountId,
      displayName: snap.data.account.displayName || snap.data.account.email,
      email: snap.data.account.email,
      plan: { name: tierName },
    };
    return { status: "signed_in", profile };
  }
  return { status: "signed_out", localOnly: false, error: snap.loginError ?? snap.error };
}

export function toEarlyAccessSummary(info: CloudEarlyAccessInfo | null | undefined): EarlyAccessSummary | null {
  if (!info) return null;
  return {
    status: info.status,
    relayAllowed: info.relayAllowed,
    tier: info.tier,
    hostsUsed: info.hostsUsed,
    maxHosts: info.maxHosts,
    phonesUsed: info.phonesUsed,
    maxPhones: info.maxPhones,
    allowProxy: false,
    monthlyCapBytes: info.monthlyCapBytes,
  };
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
let hydratedForBase: string | null = null;
let pollTimer: ReturnType<typeof setInterval> | null = null;
let statusPollTimer: ReturnType<typeof setInterval> | null = null;
let tickTimer: ReturnType<typeof setInterval> | null = null;
let removeFocusListeners: (() => void) | null = null;
let completeInFlight = false;
let statusRefreshInFlight = false;
let testConfigOverride: FleetHostHttpConfig | null | undefined;
let testFetchOverride: FetchLike | undefined;

function emit(next: CloudAccountStoreSnapshot): void {
  state = next;
  for (const listener of listeners) listener();
}

function stopLoginTimers(): void {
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
      hydratedForBase = null;
      emit(makeInitialSnapshot());
    }
    return;
  }
  if (state.fakeMode === scene) return;
  hydratedForBase = `fake:${scene}`;
  emit(buildFakeAccountSnapshot(scene));
}

export async function refreshCloudAccountStatus(opts?: {
  readonly silent?: boolean;
}): Promise<CloudAccountStatusPayload | null> {
  if (state.fakeMode !== null) return state.data;
  const config = activeConfig();
  if (!config) return null;
  if (opts?.silent && statusRefreshInFlight) return state.data;
  hydratedForBase = config.baseUrl;
  statusRefreshInFlight = true;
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
    return data;
  } catch (err) {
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
  tickTimer = setInterval(() => {
    const now = Date.now();
    if (state.pendingLogin && now >= state.pendingLogin.expiresAtMs) {
      stopLoginTimers();
      emit({ ...state, loginExpired: true, nowMs: now });
      return;
    }
    emit({ ...state, nowMs: now });
  }, 1000);

  if (state.fakeMode !== null) return;
  const config = activeConfig();
  if (!config) return;
  const intervalMs = Math.max(2000, login.intervalSec * 1000);

  const attemptCompleteOnce = (): void => {
    if (completeInFlight || !state.pendingLogin) return;
    if (Date.now() >= state.pendingLogin.expiresAtMs) {
      stopLoginTimers();
      emit({ ...state, loginExpired: true, nowMs: Date.now() });
      return;
    }
    completeInFlight = true;
    const currentLogin = state.pendingLogin;
    void completeCloudAccountLogin(
      config,
      {
        provider: currentLogin.provider,
        deviceCode: currentLogin.deviceCode,
        ...(state.data?.loginUrl ? { loginUrl: state.data.loginUrl } : {}),
      },
      activeFetch(),
    )
      .then((updated) => {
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
        }
      })
      .catch(async (err: unknown) => {
        // Always double-check live /api/account/status before surfacing an error: the host/Pen may
        // already be authenticated (e.g. code consumed on another call or race on return from browser).
        const latest = await refreshCloudAccountStatus({ silent: true });
        if (latest?.authenticated || !state.pendingLogin) return;
        const msg = err instanceof Error ? err.message : "";
        // Pending / slow_down errors are expected while user completes browser sign-in.
        if (!/pending|slow_down|authorization_pending|428/i.test(msg) && msg.length > 0) {
          emit({ ...state, loginError: msg, nowMs: Date.now() });
        }
      })
      .finally(() => {
        completeInFlight = false;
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

  // Immediately refresh when the user returns from the OS browser back to GOAT 2.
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
    window.addEventListener("focus", onFocus);
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onVisibility);
    }
    removeFocusListeners = () => {
      window.removeEventListener("focus", onFocus);
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onVisibility);
      }
    };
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
      expiresAtMs: now + 9 * 60 * 1000,
      intervalSec: 5,
    };
    emit({ ...state, pendingLogin: fakeLogin, loginExpired: false, loginError: null, skippedLocal: false, nowMs: now });
    startLoginCompletionPolling(fakeLogin);
    return {
      mode: "device_code",
      userCode: fakeLogin.userCode,
      verificationUrl: fakeLogin.verificationUri,
      expiresAt: new Date(fakeLogin.expiresAtMs).toISOString(),
    };
  }
  const config = activeConfig();
  if (!config) return;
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
      verificationUrl: login.verificationUri,
      expiresAt: new Date(login.expiresAtMs).toISOString(),
    };
  } catch (err) {
    const msg = err instanceof Error ? err.message : "Could not start sign-in";
    emit({ ...state, busyAction: null, loginError: msg });
    throw err;
  }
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
  writeSkippedLocalFlag(false);
  emit({ ...state, busyAction: "logout", skippedLocal: false });
  try {
    const data = await logoutCloudAccount(config, activeFetch());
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
  } catch (err) {
    const msg = err instanceof Error ? err.message : "Could not sign out";
    emit({ ...state, busyAction: null, error: msg });
    throw err;
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (state.fakeMode === null) {
    const config = activeConfig();
    if (config && hydratedForBase !== config.baseUrl) {
      void refreshCloudAccountStatus({ silent: state.data !== null });
    }
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) stopLoginTimers();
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

/** Test-only store reset & dependency injection hook. */
export function __resetCloudAccountStoreForTests(opts?: {
  readonly snapshot?: CloudAccountStoreSnapshot;
  readonly config?: FleetHostHttpConfig | null;
  readonly fetchImpl?: FetchLike;
}): void {
  stopLoginTimers();
  hydratedForBase = null;
  testConfigOverride = opts?.config;
  testFetchOverride = opts?.fetchImpl;
  emit(opts?.snapshot ?? makeInitialSnapshot());
}
