// Local-UI HTTP client & external store for GOAT 2 Cloud Auth (`/api/account/*`, frozen contract #264).
// Uses `resolveHostHttpConfig()` + Bearer `ui_token` (never handles or stores raw cloud JWTs in the browser)
// and gracefully no-ops in fake/demo/unit-test environments unless a preview fixture or test override is active.
import { visibleInterval } from "../lib/visibleInterval.ts";
import { type SnapshotSource, useSelectedSnapshot } from "../lib/selectedSnapshot.ts";
import { resolveHostHttpConfig, type FleetHostHttpConfig } from "../fleet/fleetControlClient.ts";
import { confirmHostAccount, syncHostAccount } from "../host/hostIdentity.ts";
import { tokenMayBeOutdated } from "../host/hostRefusal.ts";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { refreshActiveMachineIdentity } from "../identity/machineIdentity.ts";
import type { AccountSignInFlow } from "../settings/AccountSignInSheet.tsx";
import type { EarlyAccessRedeemOutcome } from "../settings/EarlyAccessRedeemCard.tsx";
import { resetCloudAccountManageStore } from "./cloudAccountManage.ts";
import {
  AccountHttpError,
  cancelCloudAccountMeshJoin,
  completeCloudAccountLogin,
  fetchCloudAccountStatus,
  logoutCloudAccount,
  redeemCloudInviteCode,
  redeemCloudLoginHandoff,
  refreshCloudAccountMeshJoinQr, startCloudAccountLogin,
  type FetchLike,
} from "./cloudAccountApi.ts";
import {
  buildFakeAccountSnapshot,
  DEFAULT_LOGIN_URL,
  isActiveMeshJoinState,
  isBlockingMeshJoinState,
  type AuthGateFakeScene,
  type CloudAccountMeshJoinInfo,
  type CloudAccountStatusPayload,
  type CloudAccountStoreSnapshot,
  type CloudAuthProvider,
  type CloudEarlyAccessInfo,
  type CloudLoginStartPayload,
} from "./cloudAccountCodec.ts";

export {
  cancelCloudAccountMeshJoin, completeCloudAccountLogin, fetchCloudAccountStatus, logoutCloudAccount,
  redeemCloudInviteCode, redeemCloudLoginHandoff, refreshCloudAccountMeshJoinQr, startCloudAccountLogin,
} from "./cloudAccountApi.ts";

export {
  buildFakeAccountSnapshot, isActiveMeshJoinState, isAuthGateFakeScene, isBlockingMeshJoinState,
  parseCloudAccountStatus, parseEarlyAccessInfo, parseMeshJoinInfo, toAccountSessionState, toEarlyAccessSummary,
  type AuthGateFakeScene, type CloudAccountInfo, type CloudAccountMeshJoinInfo, type CloudAccountMeshJoinState,
  type CloudAccountStatusPayload, type CloudAccountStoreSnapshot, type CloudAuthProvider, type CloudEarlyAccessInfo,
  type CloudLoginStartPayload, type CloudProviderAvailability, type CloudRedeemPayload,
} from "./cloudAccountCodec.ts";
import { initialReadAnswered, initialReadEntered, initialReadPending, initialReadStarted, resetInitialRead } from "./initialAccountRead.ts";
import { readSkippedLocalFlag, writeSkippedLocalFlag } from "./cloudAuthGateSkipFlag.ts";
import { webT } from "../i18n/index.ts";

export { CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY } from "./cloudAuthGateSkipFlag.ts";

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
let stopMeshJoinPoll: (() => void) | null = null;
let stopMeshJoinTick: (() => void) | null = null;
let tickTimer: ReturnType<typeof setInterval> | null = null;
let penRetryTimer: ReturnType<typeof setTimeout> | null = null;
let penRetryAttempts = 0;
let removeFocusListeners: (() => void) | null = null;
let removeStoreFocusListeners: (() => void) | null = null;
let stopDesktopEndpointWatch: (() => void) | null = null;
let lastBackgroundRefreshAt = 0;
let loginGeneration = 0;
/**
 * Bumped whenever the account state is replaced by an authoritative answer or an explicit user action (sign-out,
 * cancel, completed sign-in, unbind/delete, reset). A status read or sign-in start that began under an older epoch
 * drops its result, so a poll answered after sign-out cannot bring the old account back.
 */
let accountEpoch = 0;
/** Set when sign-in starts while another account is signed in, so polls naming that account keep the switch pending. */
let accountSwitch: { readonly deviceCode: string; readonly fromAccountId: string } | null = null;
let loginAbort: AbortController | null = null;
let completeInFlight = false;
let statusRefreshInFlight: string | null = null;
let statusRead = 0;
let testConfigOverride: FleetHostHttpConfig | null | undefined;
let testFetchOverride: FetchLike | undefined;

const PEN_RETRY_DELAYS_MS = [2000, 3000, 5000, 8000, 10000] as const;
const BACKGROUND_FOCUS_COOLDOWN_MS = 8000;

function configKey(config: FleetHostHttpConfig): string {
  return `${config.baseUrl}\0${config.token}`;
}

function emit(next: CloudAccountStoreSnapshot): void {
  const previous = state;
  state = next;
  syncHostAccount(previous, next, activeConfig);
  notifyListeners();
}

function notifyListeners(): void {
  for (const listener of listeners) listener();
}

function clearPenRetryTimer(): void {
  if (penRetryTimer !== null) {
    clearTimeout(penRetryTimer);
    penRetryTimer = null;
  }
}

function clearMeshJoinPollTimer(): void {
  stopMeshJoinPoll?.();
  stopMeshJoinPoll = null;
  stopMeshJoinTick?.();
  stopMeshJoinTick = null;
}

function syncMeshJoinPolling(meshJoin: CloudAccountMeshJoinInfo | null | undefined): void {
  const active =
    state.fakeMode === null &&
    listeners.size > 0 &&
    meshJoin !== null &&
    meshJoin !== undefined &&
    isActiveMeshJoinState(meshJoin.state);
  if (!active) {
    clearMeshJoinPollTimer();
    return;
  }
  if (stopMeshJoinPoll === null) {
    // A hidden page asks nothing; onFocusOrVisible reads the account when it shows again.
    stopMeshJoinPoll = visibleInterval(() => {
      if (!isActiveMeshJoinState(state.data?.meshJoin?.state)) {
        clearMeshJoinPollTimer();
        return;
      }
      void refreshCloudAccountStatus({ silent: true });
    }, 2500, { onShow: () => undefined });
  }
  const hasQrCountdown = meshJoin.state === "pending_approval" && typeof meshJoin.qrExpiresAt === "number";
  if (hasQrCountdown && stopMeshJoinTick === null) {
    stopMeshJoinTick = visibleInterval(() => {
      const mj = state.data?.meshJoin;
      if (mj?.state !== "pending_approval" || typeof mj.qrExpiresAt !== "number") {
        stopMeshJoinTick?.();
        stopMeshJoinTick = null;
        return;
      }
      emit({ ...state, nowMs: Date.now() });
    }, 1000);
  } else if (!hasQrCountdown) {
    stopMeshJoinTick?.();
    stopMeshJoinTick = null;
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
  statusRefreshInFlight = null;
}

function activeConfig(): FleetHostHttpConfig | null {
  if (testConfigOverride !== undefined) return testConfigOverride;
  return resolveHostHttpConfig();
}

function activeFetch(): FetchLike {
  return testFetchOverride ?? globalThis.fetch;
}

export function skipCloudAuthGateLocally(): void {
  accountEpoch += 1;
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

export function configureCloudAccountFakeScene(scene: AuthGateFakeScene | null): void {
  accountEpoch += 1;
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

// An account push is only an invalidation. The authenticated HTTP read or the existing
// completion request must confirm this window's pending sign-in before it takes focus.
export function reconcileAccountReturn(kind: "account" | "accountSignedOut" = "account") {
  if (kind === "accountSignedOut" && state.fakeMode === null) {
    accountEpoch += 1;
    accountSwitch = null;
    stopLoginTimers();
    clearMeshJoinPollTimer();
    writeSkippedLocalFlag(false);
    emit({ ...makeInitialSnapshot(), phase: "loading", skippedLocal: false });
  }
  return refreshCloudAccountStatus({ silent: true, immediate: true });
}

function wakeSignInWindow(): void {
  if (state.pendingLogin && typeof window !== "undefined") {
    void window.goat2Desktop?.revealWindow?.().catch(() => undefined);
  }
}

function emitAuthenticatedStatus(data: CloudAccountStatusPayload): void {
  wakeSignInWindow();
  stopLoginTimers();
  const wasSkippedLocal = state.skippedLocal === true;
  const completedJoin =
    !wasSkippedLocal &&
    isBlockingMeshJoinState(state.data?.meshJoin?.state) &&
    !isBlockingMeshJoinState(data.meshJoin?.state);
  if (isBlockingMeshJoinState(data.meshJoin?.state)) syncMeshJoinPolling(data.meshJoin);
  else clearMeshJoinPollTimer();
  const isWaitlist = data.earlyAccess?.tier === "waitlist" && data.earlyAccess.relayAllowed === false;
  const keepLocal = wasSkippedLocal && (isBlockingMeshJoinState(data.meshJoin?.state) || isWaitlist) && state.pendingLogin === null;
  writeSkippedLocalFlag(keepLocal);
  emit({ ...state, phase: "ready", data, error: null, pendingLogin: null, loginExpired: false, loginError: null, skippedLocal: keepLocal, meshJoinCompleted: completedJoin ? true : state.meshJoinCompleted, busyAction: null, nowMs: Date.now() });
}

export function acknowledgeCloudMeshJoinCompleted(): void {
  if (!state.meshJoinCompleted) return;
  emit({ ...state, meshJoinCompleted: false });
}

export async function refreshCloudAccountStatus(opts?: {
  readonly silent?: boolean;
  readonly immediate?: boolean;
  readonly extra?: boolean; // a person's click: a question beside the first read's schedule, which keeps its attempts and end
}): Promise<CloudAccountStatusPayload | null> {
  if (state.fakeMode !== null) return state.data;
  const config = activeConfig();
  if (!config) return null;
  const key = configKey(config);
  if (opts?.silent && !opts.immediate && statusRefreshInFlight === key) return state.data;
  const read = ++statusRead;
  hydratedForKey = key;
  statusRefreshInFlight = key;
  if (!opts?.extra) clearPenRetryTimer();
  initialReadStarted(key, notifyListeners);
  const epoch = accountEpoch;
  const prevAuth = state.data?.authenticated ?? null;
  const prevAcctId = state.data?.account?.accountId ?? null;
  if (!opts?.silent) {
    penRetryAttempts = 0;
    emit({
      ...state,
      phase: state.data ? state.phase : "loading",
      busyAction: state.data ? "retry" : null,
      error: null,
    });
  }
  try {
    const data = await fetchCloudAccountStatus(config, activeFetch());
    const current = activeConfig();
    if (read !== statusRead || epoch !== accountEpoch || !current || configKey(current) !== key) return state.data;
    clearPenRetryTimer(); penRetryAttempts = 0;
    const authChanged = prevAuth !== data.authenticated || prevAcctId !== (data.account?.accountId ?? null);
    // A new browser flow can start while Pen still reports the last attempt's waiting or
    // expired join. Only a new join or the device-bound completion can finish this retry.
    const previous = state.data?.meshJoin;
    if (state.pendingLogin && !data.authenticated && previous && data.meshJoin &&
        previous.state === data.meshJoin.state && previous.targetMeshId === data.meshJoin.targetMeshId &&
        previous.requestId === data.meshJoin.requestId && previous.expiresAt === data.meshJoin.expiresAt) return state.data;
    const switchStillOnPreviousAccount =
      data.authenticated &&
      state.pendingLogin !== null &&
      accountSwitch !== null &&
      accountSwitch.deviceCode === state.pendingLogin.deviceCode &&
      (data.account?.accountId ?? null) === accountSwitch.fromAccountId;
    // Any change of identity (signed in, signed out, other account, mesh join) or a finished sign-in supersedes reads
    // and sign-in starts begun before it; a routine poll repeating the same account must not cancel a starting sign-in.
    if (!switchStillOnPreviousAccount && (authChanged || (data.authenticated && state.pendingLogin !== null))) {
      accountEpoch += 1;
    }
    if (switchStillOnPreviousAccount) {
      // The host still reports the account being switched away from: keep the new sign-in and its timers running.
      emit({
        ...state,
        phase: "ready",
        data,
        error: null,
        busyAction: opts?.silent && state.busyAction !== "retry" ? state.busyAction : null,
        nowMs: Date.now(),
      });
    } else if (data.authenticated) {
      emitAuthenticatedStatus(data);
    } else if (data.meshJoin) {
      if (state.pendingLogin !== null) {
        accountEpoch += 1;
        wakeSignInWindow();
        stopLoginTimers();
      }
      emit({
        ...state,
        phase: "ready",
        data,
        error: null,
        pendingLogin: null,
        loginExpired: false,
        loginError: null,
        busyAction: opts?.silent && state.busyAction !== "retry" ? state.busyAction : null,
        nowMs: Date.now(),
      });
      syncMeshJoinPolling(data.meshJoin);
    } else {
      clearMeshJoinPollTimer();
      emit({
        ...state,
        phase: "ready",
        data,
        error: null,
        busyAction: opts?.silent && state.busyAction !== "retry" ? state.busyAction : null,
        nowMs: Date.now(),
      });
    }
    if (authChanged) refreshActiveMachineIdentity();
    return data;
  } catch (err) {
    if (read !== statusRead || epoch !== accountEpoch) return state.data;
    if (err instanceof AccountHttpError && (err.status === 401 || err.status === 403) && !tokenMayBeOutdated(config.baseUrl, config.token)) confirmHostAccount(config, null);
    if (penRetryTimer !== null) return state.data; // an extra question: the schedule goes on
    if (err instanceof AccountHttpError && err.status === 404) {
      // Host does not expose /api/account/status: keep local-only flow unblocked (including silent retries after initial 503).
      if (state.data === null && (!opts?.silent || state.phase === "loading")) {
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
        const message = err.message || webT("appError.networkStarting");
        emit({ ...state, phase: "error", error: message, busyAction: null, nowMs: Date.now() });
      }
      return state.data;
    }
    if (!opts?.silent || (state.phase === "loading" && state.data === null)) {
      const message = err instanceof Error ? err.message : webT("appError.accountUnreachable");
      emit({ ...state, phase: "error", error: message, busyAction: null, nowMs: Date.now() });
    }
    return null;
  } finally {
    if (read === statusRead) {
      statusRefreshInFlight = null;
      if (initialReadAnswered(key, penRetryTimer === null)) notifyListeners();
    }
  }
}

function startLoginCompletionPolling(login: CloudLoginStartPayload): void {
  stopLoginTimers();
  const gen = loginGeneration;
  let expiringCheckInFlight = false;
  const expireAfterFinalCheck = (now: number): void => {
    if (expiringCheckInFlight) return;
    if (state.fakeMode !== null || !activeConfig()) {
      stopLoginTimers();
      emit({ ...state, loginExpired: true, nowMs: now });
      return;
    }
    expiringCheckInFlight = true;
    void refreshCloudAccountStatus({ silent: true }).finally(() => {
      expiringCheckInFlight = false;
      // A finished sign-in clears pendingLogin; a switch still showing the previous account expires like any other.
      if (gen !== loginGeneration || !state.pendingLogin) return;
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
          accountEpoch += 1;
          emitAuthenticatedStatus(updated);
          refreshActiveMachineIdentity();
        } else if (updated.meshJoin) {
          wakeSignInWindow();
          accountEpoch += 1;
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
          syncMeshJoinPolling(updated.meshJoin);
        }
      })
      .catch(async (err: unknown) => {
        if (gen !== loginGeneration || controller.signal.aborted) return;
        const msg = err instanceof Error ? err.message : "";
        const isExplicitRefusal = /denied|other mesh|deleting|conflict/i.test(msg);
        if (!isExplicitRefusal) {
          // Double-check live /api/account/status for transient races (never on explicit denial/conflict).
          const latest = await refreshCloudAccountStatus({ silent: true });
          if (gen !== loginGeneration || !state.pendingLogin) return;
          if (latest?.authenticated && accountSwitch?.deviceCode !== state.pendingLogin.deviceCode) return;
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
      void reconcileAccountReturn();
    };
    const onVisibility = (): void => {
      if (typeof document !== "undefined" && document.visibilityState === "visible" && state.pendingLogin) {
        void reconcileAccountReturn();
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
      void reconcileAccountReturn();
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
  const epoch = accountEpoch;
  const fromAccountId = state.data?.authenticated ? (state.data.account?.accountId ?? null) : null;
  // An expired code stays expired until a new one arrives: a start that fails leaves the expired state and its error.
  emit({ ...state, busyAction: provider, loginError: null });
  try {
    const login = await startCloudAccountLogin(config, provider, state.data?.loginUrl, activeFetch());
    // Cancelled or signed out while the host was starting it: the user no longer wants this sign-in.
    if (epoch !== accountEpoch) return;
    accountEpoch += 1;
    if (state.skippedLocal) initialReadEntered(configKey(config));
    writeSkippedLocalFlag(false);
    accountSwitch = fromAccountId !== null ? { deviceCode: login.deviceCode, fromAccountId } : null;
    emit({
      ...state,
      busyAction: null,
      pendingLogin: login,
      lastLoginProvider: provider,
      skippedLocal: false,
      meshJoinCompleted: false,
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
    if (epoch !== accountEpoch) return;
    const msg = err instanceof Error ? err.message : webT("appError.signInStartFailed");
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
  if (!config) throw new Error(webT("appError.localHostDisconnected"));
  const epoch = accountEpoch;
  const generation = loginGeneration;
  const deviceCode = state.pendingLogin?.deviceCode;
  const parsed = await redeemCloudLoginHandoff(
    config,
    { handoffCode, ...(deviceCode ? { deviceCode } : {}) },
    activeFetch(),
  );
  if (epoch !== accountEpoch || generation !== loginGeneration) return null;
  if (parsed?.authenticated || parsed?.meshJoin) {
    accountEpoch += 1;
    emitAuthenticatedStatus(parsed);
    if (parsed.authenticated) refreshActiveMachineIdentity();
    return parsed;
  }
  const refreshed = await refreshCloudAccountStatus({ silent: true });
  return refreshed ?? parsed;
}

export function cancelCloudSignIn(): void {
  accountEpoch += 1;
  stopLoginTimers();
  emit({ ...state, pendingLogin: null, loginExpired: false, loginError: null, busyAction: null });
}

export async function cancelCloudMeshJoin(): Promise<void> {
  clearMeshJoinPollTimer();
  if (state.fakeMode !== null) {
    emit(buildFakeAccountSnapshot("auth-gate"));
    return;
  }
  const config = activeConfig();
  if (!config) {
    if (state.data) {
      const { meshJoin: _dropped, ...rest } = state.data;
      emit({ ...state, data: rest, nowMs: Date.now() });
    }
    return;
  }
  emit({ ...state, busyAction: "retry" });
  try {
    await cancelCloudAccountMeshJoin(config, activeFetch());
  } catch {
    // Still refresh status below so UI reflects daemon truth.
  }
  await refreshCloudAccountStatus({ silent: false });
}

export async function refreshCloudMeshJoinQr(): Promise<void> {
  if (state.fakeMode !== null) return;
  const config = activeConfig();
  const initialRequestId = state.data?.meshJoin?.requestId ?? null;
  if (!config || !initialRequestId) return;
  const epoch = accountEpoch;
  emit({ ...state, busyAction: "retry", error: null });
  try {
    const refreshed = await refreshCloudAccountMeshJoinQr(config, activeFetch());
    const current = state.data;
    if (epoch !== accountEpoch || !current?.meshJoin || current.meshJoin.requestId !== initialRequestId) {
      if (epoch === accountEpoch && state.busyAction === "retry") emit({ ...state, busyAction: null, nowMs: Date.now() });
      return;
    }
    const rotatedQrRequestId = refreshed.qrRequestId ?? refreshed.requestId;
    const nextMeshJoin: CloudAccountMeshJoinInfo = {
      ...current.meshJoin,
      requestId: refreshed.qrRequestId ? (refreshed.requestId ?? current.meshJoin.requestId) : current.meshJoin.requestId,
      targetMeshId: refreshed.targetMeshId ?? current.meshJoin.targetMeshId,
      ...(rotatedQrRequestId ? { qrRequestId: rotatedQrRequestId } : {}),
      ...(refreshed.accountId ? { accountId: refreshed.accountId } : {}),
      ...(refreshed.devicePubKeyHash ? { devicePubKeyHash: refreshed.devicePubKeyHash } : {}),
      ...(refreshed.qrApproverNodeId
        ? { qrApproverNodeId: refreshed.qrApproverNodeId, approverNodeId: refreshed.qrApproverNodeId }
        : {}),
      ...(refreshed.qrChallenge ? { qrChallenge: refreshed.qrChallenge } : {}),
      ...(refreshed.qrExpiresAt !== null ? { qrExpiresAt: refreshed.qrExpiresAt } : {}),
      ...(refreshed.qrVerifyCode ? { qrVerifyCode: refreshed.qrVerifyCode } : {}),
    };
    emit({ ...state, data: { ...current, meshJoin: nextMeshJoin }, busyAction: null, nowMs: Date.now() });
    syncMeshJoinPolling(nextMeshJoin);
  } catch (err) {
    if (epoch !== accountEpoch) return;
    const msg = err instanceof Error ? err.message : webT("appError.qrRefreshFailed");
    emit({ ...state, busyAction: null, error: msg, nowMs: Date.now() });
  }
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
  if (!config) throw new Error(webT("appError.localHostDisconnected"));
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
  accountEpoch += 1;
  stopLoginTimers();
  clearMeshJoinPollTimer();
  if (state.fakeMode !== null) {
    emit(buildFakeAccountSnapshot("auth-gate"));
    return;
  }
  const config = activeConfig();
  if (!config) return;
  emit({ ...state, busyAction: "logout" });
  try {
    const data = await logoutCloudAccount(config, activeFetch());
    // Reads issued while logout was in flight may still describe the old account.
    accountEpoch += 1;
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
      meshJoinCompleted: false,
      busyAction: null,
      nowMs: Date.now(),
    });
    refreshActiveMachineIdentity();
  } catch (err) {
    const msg = err instanceof Error ? err.message : webT("appError.signOutFailed");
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
      if (isBlockingMeshJoinState(state.data?.meshJoin?.state)) { void reconcileAccountReturn(); return; }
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
  clearMeshJoinPollTimer();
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
    syncMeshJoinPolling(state.data?.meshJoin);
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

const CLOUD_ACCOUNT_STORE: SnapshotSource<CloudAccountStoreSnapshot> = { subscribe, getSnapshot };
const wholeSnapshot = (snapshot: CloudAccountStoreSnapshot) => snapshot;

/** The account snapshot, or the part a selector picks (lib/selectedSnapshot.ts); enabled false reads without listening. */
export function useCloudAccountStore<T>(selector: (snapshot: CloudAccountStoreSnapshot) => T, enabled?: boolean): T;
export function useCloudAccountStore(enabled?: boolean): CloudAccountStoreSnapshot;
export function useCloudAccountStore<T>(first: ((snapshot: CloudAccountStoreSnapshot) => T) | boolean = true, enabled = true): T | CloudAccountStoreSnapshot {
  const select: (snapshot: CloudAccountStoreSnapshot) => T | CloudAccountStoreSnapshot = typeof first === "function" ? first : wholeSnapshot;
  return useSelectedSnapshot(CLOUD_ACCOUNT_STORE, select, typeof first === "function" ? enabled : first);
}

/** A route must not start editing under a temporary owner while the first account read is outstanding (initialAccountRead.ts). */
export function useInitialAccountPending(): boolean {
  return useCloudAccountStore(() => {
    const config = activeConfig();
    return initialReadPending(config && configKey(config), state.skippedLocal === true);
  });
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
  accountEpoch += 1;
  stopLoginTimers();
  clearMeshJoinPollTimer();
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
  accountEpoch += 1;
  accountSwitch = null;
  stopLoginTimers();
  detachStoreWatchers();
  hydratedForKey = null;
  resetInitialRead();
  penRetryAttempts = 0;
  lastBackgroundRefreshAt = 0;
  testConfigOverride = opts?.config;
  testFetchOverride = opts?.fetchImpl;
  resetCloudAccountManageStore();
  emit(opts?.snapshot ?? makeInitialSnapshot());
}
