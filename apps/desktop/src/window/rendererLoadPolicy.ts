import type { BrowserWindow } from "electron";
import { classifyProcessExit } from "../runtime/crashClassifier.ts";
import { isSameOriginRendererNavigation } from "./rendererNavigation.ts";

export const MAIN_WINDOW_BOUNDS_PERSIST_DEBOUNCE_MS = 500;
export const RENDERER_RECOVERY_RELOAD_DELAY_MS = 500;
export const RENDERER_RECOVERY_MAX_ATTEMPTS = 3;
export const RENDERER_RECOVERY_WINDOW_MS = 60_000;
export const DEVELOPMENT_LOAD_RETRY_DELAYS_MS = [100, 250, 500, 1_000, 2_000] as const;
export const DEVELOPMENT_RETRYABLE_LOAD_ERROR_CODES = new Set([-2, -7, -9, -102, -105, -106, -118]);

// v1 DesktopWindow.ts: an unpackaged dev load can fail while Vite is still starting.
export function isRetryableDevelopmentRendererLoadFailure(input: {
  readonly applicationUrl: string;
  readonly errorCode: number;
  readonly isMainFrame: boolean;
  readonly validatedUrl: string;
}): boolean {
  return (
    input.isMainFrame &&
    DEVELOPMENT_RETRYABLE_LOAD_ERROR_CODES.has(input.errorCode) &&
    isSameOriginRendererNavigation({
      applicationUrl: input.applicationUrl,
      navigationUrl: input.validatedUrl,
    })
  );
}

export interface DevelopmentLoadController {
  consumeErrorPageLoad(): boolean;
  noteSuccessfulAppLoad(): void;
  failed(errorCode: number, errorDescription: string, validatedURL: string, isMainFrame: boolean): void;
  dispose(): void;
}

/** Unpackaged dev loads retry while Vite is still starting; a crash error page must not cancel that retry. */
export function createDevelopmentLoadController(input: {
  readonly win: BrowserWindow;
  readonly applicationUrl: string;
  readonly isDevelopment: boolean;
  readonly log: (line: string) => void;
}): DevelopmentLoadController {
  const win = input.win;
  const applicationUrl = input.applicationUrl;
  const isDevelopment = input.isDevelopment;
  const log = input.log;
  let developmentLoadRetryIndex = 0;
  let developmentLoadRetryTimer: ReturnType<typeof setTimeout> | undefined;
  // GOAT 2 fix over v1: after a failed main-frame load Chromium commits its error page and fires
  // did-finish-load for the same URL right away (seen: did-fail-load -102, then did-finish-load
  // 5 ms later), which would cancel the retry just scheduled. Skip that one did-finish-load.
  let errorPagePending = false;
  const clearDevelopmentLoadRetry = () => {
    if (developmentLoadRetryTimer === undefined) return;
    clearTimeout(developmentLoadRetryTimer);
    developmentLoadRetryTimer = undefined;
  };
  const loadApplication = () => {
    if (win.isDestroyed()) return;
    void win.loadURL(applicationUrl).catch(() => undefined);
  };
  const scheduleDevelopmentLoadRetry = () => {
    if (developmentLoadRetryTimer !== undefined || win.isDestroyed()) return undefined;
    const retryIndex = Math.min(developmentLoadRetryIndex, DEVELOPMENT_LOAD_RETRY_DELAYS_MS.length - 1);
    const retryInMs = DEVELOPMENT_LOAD_RETRY_DELAYS_MS[retryIndex] ?? 2_000;
    developmentLoadRetryIndex += 1;
    developmentLoadRetryTimer = setTimeout(() => {
      developmentLoadRetryTimer = undefined;
      if (!win.isDestroyed()) loadApplication();
    }, retryInMs);
    return retryInMs;
  };
  return {
    consumeErrorPageLoad() {
      if (!errorPagePending) return false;
      errorPagePending = false;
      return true;
    },
    noteSuccessfulAppLoad() {
      clearDevelopmentLoadRetry();
      developmentLoadRetryIndex = 0;
    },
    failed(errorCode: number, errorDescription: string, validatedURL: string, isMainFrame: boolean) {
    // -3 ERR_ABORTED: a newer navigation replaced this one; no error page follows.
    if (errorCode !== -3) errorPagePending = true;
    const retryInMs =
      isDevelopment &&
      isRetryableDevelopmentRendererLoadFailure({ applicationUrl, errorCode, isMainFrame, validatedUrl: validatedURL })
        ? scheduleDevelopmentLoadRetry()
        : undefined;
    log(
      `main window failed to load: ${errorCode} ${errorDescription} ${validatedURL}` +
        (retryInMs === undefined ? "" : `, retry in ${retryInMs} ms`),
    );
    },
    dispose() {
      clearDevelopmentLoadRetry();
    },
  };
}

/** Reload delay after a renderer crash. Null means do not reload. The caller performs the reload. */
export function createRendererRecovery(log: (line: string) => void): (
  details: { readonly reason: string; readonly exitCode: number },
  destroyed: boolean,
) => number | null {
  let rendererRecoveryTimestamps: number[] = [];
  return (details, destroyed) => {
    const recoverable =
      details.reason === "crashed" ||
      details.reason === "oom" ||
      details.reason === "killed" ||
      details.reason === "abnormal-exit";
    const now = Date.now();
    rendererRecoveryTimestamps = rendererRecoveryTimestamps.filter(
      (timestamp) => now - timestamp < RENDERER_RECOVERY_WINDOW_MS,
    );
    const shouldRecover = recoverable && !destroyed;
    const oldestAttempt =
      rendererRecoveryTimestamps.length >= RENDERER_RECOVERY_MAX_ATTEMPTS
        ? rendererRecoveryTimestamps[rendererRecoveryTimestamps.length - RENDERER_RECOVERY_MAX_ATTEMPTS]
        : undefined;
    const reloadInMs =
      oldestAttempt === undefined
        ? RENDERER_RECOVERY_RELOAD_DELAY_MS
        : Math.max(RENDERER_RECOVERY_RELOAD_DELAY_MS, oldestAttempt + RENDERER_RECOVERY_WINDOW_MS - now);
    const crashClass = classifyProcessExit({ reason: details.reason, exitCode: details.exitCode });
    log(
      `main window render process gone: ${details.reason} exit=${details.exitCode}` +
        (crashClass !== null ? ` crashClass=${crashClass}` : "") +
        (shouldRecover ? `, reload in ${reloadInMs} ms` : ""),
    );
    if (!shouldRecover) return null;
    rendererRecoveryTimestamps.push(now + reloadInMs);
    return reloadInMs;
  };
}

