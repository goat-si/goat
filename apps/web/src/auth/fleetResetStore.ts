// The fleet reset a person starts when every other computer of the account is gone (POST /api/account/fleet/reset).
// It lives outside the screens on purpose: the reset changes the account's join state while it runs, so the panel that
// started it can disappear. Its sign-in never enters the account store, whose polling would complete it as an ordinary one.
import { useState, useSyncExternalStore } from "react";
import { AccountHttpError, cancelCloudAccountMeshJoin } from "./cloudAccountApi.ts";
import { closeReservedTab, hasDesktopOpener, openInDesktopBrowser, pointReservedTab, reserveBrowserTab } from "./browserTab.ts";
import { getCloudAccountHttpBridge, refreshCloudAccountStatus } from "./cloudAccountClient.ts";
import type { CloudAuthProvider, CloudLoginStartPayload } from "./cloudAccountCodec.ts";
import { FLEET_RESET_CONFIRM_PHRASE, postFleetReset, startFleetResetLogin } from "./cloudAccountRecoveryApi.ts";
import { withdrawDeviceReplacement } from "./deviceReplacementStore.ts";
import { startSignInFromTap } from "./signInTab.ts";
import { sanitizeExternalUrl } from "../settings/safeExternalUrl.ts";

export type FleetResetError =
  | "start"
  | "unsupported"
  | "blocked"
  /** Blocked after an earlier attempt that may have reset the account. */
  | "blockedUnsure"
  | "usedUp"
  | "bind"
  /** Done, but this computer is not registered yet; only an ordinary sign-in does that. */
  | "applied"
  | "lost"
  | "recoveryNeeded"
  | "recoveryWrong"
  | "rate"
  | "expired"
  | "generic";

export interface FleetResetSnapshot {
  readonly phase: "closed" | "explain" | "confirm" | "waiting";
  readonly busy: "start" | "cancel" | null;
  readonly userCode: string | null;
  readonly pageUrl: string | null;
  readonly pageBlocked: boolean;
  readonly phrase: string;
  readonly recoveryCode: string;
  readonly askRecoveryCode: boolean;
  readonly error: FleetResetError | null;
}

const CLOSED: FleetResetSnapshot = {
  phase: "closed",
  busy: null,
  userCode: null,
  pageUrl: null,
  pageBlocked: false,
  phrase: "",
  recoveryCode: "",
  askRecoveryCode: false,
  error: null,
};
/** The least time between two requests, so a host that answers at once is not asked in a tight loop. */
const REPEAT_MS = 1000;
/** Pen refuses with one code when the person declined and when it lost the login service, so it is asked again first. */
const REFUSALS_ASKED_AGAIN = 2;

let state: FleetResetSnapshot = CLOSED;
let provider: CloudAuthProvider = "google";
let login: { readonly start: CloudLoginStartPayload; readonly loginUrl: string | undefined; readonly expiresIn: number } | null = null;
/** Moves on with every start, cancel and close; an answer to an earlier attempt changes nothing. */
let attempt = 0;
/** An earlier attempt may have reset the account already, so a later one must not say that nothing changed. */
let mayBeDone: "lost" | "bind" | null = null;
let request: AbortController | null = null;
let pauseTimer: ReturnType<typeof setTimeout> | null = null;

interface Owner {
  readonly rank: number;
  readonly notify: () => void;
}
const owners = new Set<Owner>();

function notifyAll(): void {
  for (const owner of [...owners]) owner.notify();
}

function emit(next: FleetResetSnapshot): void {
  state = next;
  notifyAll();
}

function endAttempt(): void {
  attempt += 1;
  request?.abort();
  request = null;
  if (pauseTimer !== null) clearTimeout(pauseTimer);
  pauseTimer = null;
}

function close(): void {
  endAttempt();
  mayBeDone = null;
  login = null;
  emit(CLOSED);
}

export function openFleetReset(forProvider: CloudAuthProvider): void {
  if (state.phase !== "closed") return;
  provider = forProvider;
  emit({ ...CLOSED, phase: "explain" });
}

/** After "applied": closes the dialog and signs this computer in the ordinary way. Call from the tap itself. */
export function finishFleetResetFromTap(): void {
  close();
  void startSignInFromTap(provider);
}

/** The error to show, given what an earlier attempt may have done. */
function told(error: FleetResetError): FleetResetError {
  if (error === "lost" || error === "bind") mayBeDone = error;
  if (mayBeDone === null) return error;
  // The confirmation is still good after "blocked", so that one keeps its own message and button.
  if (error === "blocked") return "blockedUnsure";
  return error === "start" || error === "expired" ? mayBeDone : error;
}

export function setFleetResetPhrase(phrase: string): void {
  emit({ ...state, phrase });
}

export function setFleetResetRecoveryCode(recoveryCode: string): void {
  emit({ ...state, recoveryCode });
}

export function fleetResetPhraseMatches(phrase: string): boolean {
  return phrase.trim() === FLEET_RESET_CONFIRM_PHRASE;
}

/** Opens a page from a tap: a plain browser's tab has to be reserved before anything is awaited. */
function pageOpener(): { readonly open: (url: string) => Promise<boolean>; readonly drop: () => void } {
  if (hasDesktopOpener()) return { open: openInDesktopBrowser, drop: () => undefined };
  const tab = reserveBrowserTab();
  return { open: (url) => Promise.resolve(pointReservedTab(tab, url)), drop: () => closeReservedTab(tab) };
}

/** Starts the browser confirmation, also again after one that is used up. Call from the tap itself. */
export async function startFleetResetFromTap(): Promise<void> {
  if (state.phase === "closed" || state.busy !== null) return;
  endAttempt();
  const mine = attempt;
  const page = pageOpener();
  const { config, fetchImpl, snapshot } = getCloudAccountHttpBridge();
  const loginUrl = snapshot.data?.loginUrl;
  // The confirmation before this one is over, also when no new one can be started.
  login = null;
  emit({ ...state, busy: "start", error: null, userCode: null, pageUrl: null });
  try {
    if (!config) throw new Error("Not connected to the host.");
    const start = await startFleetResetLogin(config, provider, loginUrl, fetchImpl);
    const url = sanitizeExternalUrl(start.verificationUri);
    if (mine !== attempt || url === null) {
      page.drop();
      if (mine === attempt) throw new Error("The confirmation page address is not valid.");
      return;
    }
    const expiresIn = Math.min(3600, Math.max(1, Math.round((start.expiresAtMs - Date.now()) / 1000)));
    login = { start, loginUrl, expiresIn };
    emit({ ...state, phase: "confirm", busy: null, userCode: start.userCode, pageUrl: url, pageBlocked: false });
    const opened = await page.open(url);
    if (mine === attempt && !opened) emit({ ...state, pageBlocked: true });
  } catch (err) {
    page.drop();
    if (mine !== attempt) return;
    const unsupported = err instanceof AccountHttpError && (err.status === 404 || err.status === 501);
    emit({ ...state, busy: null, error: unsupported ? "unsupported" : told("start") });
  }
}

export async function reopenFleetResetPageFromTap(): Promise<void> {
  if (state.pageUrl === null) return;
  const mine = attempt;
  const opened = await pageOpener().open(state.pageUrl);
  if (mine === attempt) emit({ ...state, pageBlocked: !opened });
}

function errorOf(err: unknown): FleetResetError {
  // No answer at all: the host may have finished the reset.
  if (!(err instanceof AccountHttpError)) return "lost";
  switch (err.code) {
    case "recovery_code_required":
      return "recoveryNeeded";
    case "invalid_recovery_code":
      return "recoveryWrong";
    case "fleet_reset_answer_lost":
      return "lost";
    case "fleet_reset_bind_pending":
      return "bind";
    case "fleet_reset_blocked":
      return "blocked";
    case "reset_applied_sign_in_again":
      return "applied";
    case "fleet_reset_sign_in":
    case "assertion_stale":
    case "reset_intent_required":
    case "mesh_mismatch":
    // Declined on the page, or a code the login service no longer takes: Pen's plain refusals.
    case "pen_request_refused":
    case "account_request_rejected":
    case "already_redeemed":
    case "code_revoked":
      return "usedUp";
    case "code_expired":
      return "expired";
    default:
      if (err.status === 429) return "rate";
      if (err.status === 501 || err.status === 404) return "unsupported";
      return "generic";
  }
}

function pause(ms: number): Promise<void> {
  return new Promise((resolve) => {
    pauseTimer = setTimeout(() => {
      pauseTimer = null;
      resolve();
    }, ms);
  });
}

/** Sends the typed confirmation, and the same request again for as long as the browser confirmation is awaited. */
export async function submitFleetReset(): Promise<void> {
  const current = login;
  const { config, fetchImpl } = getCloudAccountHttpBridge();
  if (state.phase !== "confirm" || state.busy !== null || !current || !fleetResetPhraseMatches(state.phrase)) return;
  if (!config) {
    emit({ ...state, error: "generic" });
    return;
  }
  endAttempt();
  const mine = attempt;
  const controller = new AbortController();
  request = controller;
  const recoveryCode = state.recoveryCode.trim();
  const input = {
    provider: current.start.provider,
    deviceCode: current.start.deviceCode,
    ...(recoveryCode ? { recoveryCode } : {}),
    ...(current.loginUrl ? { loginUrl: current.loginUrl } : {}),
    expiresIn: current.expiresIn,
  };
  emit({ ...state, phase: "waiting", error: null });
  // A replacement that is still armed would act on the fleet this reset makes.
  if (!(await withdrawDeviceReplacement())) {
    if (mine === attempt) emit({ ...state, phase: "confirm", error: told("blocked") });
    return;
  }
  let boundAgain = false;
  let refusals = 0;
  while (mine === attempt) {
    const sentAt = Date.now();
    try {
      await postFleetReset(config, input, fetchImpl, controller.signal);
      if (mine !== attempt) return;
      await refreshCloudAccountStatus({ silent: true, immediate: true });
      if (mine === attempt) close();
      return;
    } catch (err) {
      if (mine !== attempt) return;
      const waiting = err instanceof AccountHttpError && err.status === 428;
      // Expiry counts only once the host said it still waits: a confirmation made in time is kept there.
      let error: FleetResetError | null = waiting ? (sentAt >= current.start.expiresAtMs ? "expired" : null) : errorOf(err);
      if (error === "bind" && !boundAgain) {
        boundAgain = true;
        mayBeDone = "bind";
        error = null;
      }
      if (waiting) refusals = 0;
      else if (err instanceof AccountHttpError && err.code === "pen_request_refused" && refusals < REFUSALS_ASKED_AGAIN) {
        refusals += 1;
        error = null;
      }
      // No screen shows the wait or its Cancel any more, so nothing goes on behind the person's back.
      if (error !== null || owners.size === 0) {
        request = null;
        emit({
          ...state,
          phase: "confirm",
          error: error === null ? null : told(error),
          askRecoveryCode: state.askRecoveryCode || error === "recoveryNeeded" || error === "recoveryWrong",
        });
        return;
      }
      await pause(Math.max(0, REPEAT_MS - (Date.now() - sentAt)));
    }
  }
}

/**
 * Closes the dialog. While a request runs, dropping it here would not stop the host, so the host is told to end the
 * attempt first; that also ends a join that waits. Without its answer the outcome is unknown, and the dialog says so.
 */
export async function cancelFleetReset(): Promise<void> {
  if (state.busy === "cancel") return;
  if (state.phase !== "waiting") {
    close();
    return;
  }
  endAttempt();
  const mine = attempt;
  const { config, fetchImpl } = getCloudAccountHttpBridge();
  emit({ ...state, busy: "cancel" });
  try {
    if (!config) throw new Error("Not connected to the host.");
    await cancelCloudAccountMeshJoin(config, fetchImpl);
  } catch {
    if (mine === attempt) emit({ ...state, phase: "confirm", busy: null, error: told("lost") });
    return;
  }
  await refreshCloudAccountStatus({ silent: true, immediate: true });
  if (mine === attempt) close();
}

/**
 * The reset as the one screen that draws it sees it: of the mounted ones, the highest rank. The sign-in gate can cover a
 * Settings page that is still mounted, and two dialogs would fight over the focus.
 */
export function useFleetResetDialog(rank: number): FleetResetSnapshot {
  const [source] = useState(() => {
    let owner: Owner | null = null;
    return {
      subscribe: (notify: () => void) => {
        const mine: Owner = { rank, notify };
        owner = mine;
        owners.add(mine);
        notifyAll();
        return () => {
          owners.delete(mine);
          if (owner === mine) owner = null;
          notifyAll();
        };
      },
      get: () => (owner !== null && ![...owners].some((other) => other.rank > rank) ? state : CLOSED),
    };
  });
  return useSyncExternalStore(source.subscribe, source.get, () => CLOSED);
}
