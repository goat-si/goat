// Renderer external store and helpers for Desktop SnapShot Restoration (S4-08).
// Uses useSyncExternalStore with zero useEffect/useMemo/useCallback hooks.
import { useSyncExternalStore } from "react";
import type {
  DesktopScreenRecordingAccessStatus,
  DesktopSnapShotCaptureResult,
  DesktopSnapShotContext,
  DesktopSnapShotErrorCode,
  DesktopSnapShotEvent,
  DesktopSnapShotMode,
  DesktopSnapShotOptions,
  DesktopSnapShotSettingsPatch,
  DesktopSnapShotState,
  DesktopPermissionGuideTarget,
  Goat2DesktopBridge,
} from "../env.d.ts";
import { getWebLocale, webT, type WebLocale } from "../i18n/index.ts";

export type SnapShotBridge = Partial<
  Pick<
    Goat2DesktopBridge,
    | "platform"
    | "captureMacSnapShot"
    | "getSnapShotState"
    | "updateSnapShotSettings"
    | "onSnapShotEvent"
    | "openPermissionGuide"
    | "openSystemSettings"
  >
>;

export type SnapShotCaptureSuccess = Extract<DesktopSnapShotCaptureResult, { readonly ok: true }>;
export type SnapShotCaptureFailure = Extract<DesktopSnapShotCaptureResult, { readonly ok: false }>;
export type SnapShotUiStatus = "idle" | "capturing" | "captured" | "cancelled" | "error";

export interface SnapShotLastCapture {
  readonly filename: string;
  readonly byteLength: number;
  readonly mode: DesktopSnapShotMode;
  readonly context?: DesktopSnapShotContext;
  readonly capturedAt: string;
}

export interface SnapShotUiState {
  readonly state: DesktopSnapShotState | null;
  readonly loadingState: boolean;
  readonly status: SnapShotUiStatus;
  readonly feedbackMessage: string | null;
  readonly errorCode: DesktopSnapShotErrorCode | null;
  readonly accessStatus: DesktopScreenRecordingAccessStatus | null;
  readonly lastCapture: SnapShotLastCapture | null;
  readonly pendingDeliveries: ReadonlyArray<SnapShotCaptureSuccess>;
}

export interface DesktopSnapShotPlatformInfo {
  readonly isDesktop: boolean;
  readonly isMac: boolean;
  readonly supported: boolean;
  readonly unsupportedReason: string | null;
}

export type SnapShotDeliveryHandler = (result: SnapShotCaptureSuccess) => void;

/** English text of `browserSnapShotUnsupportedReason()`; the UI reads the catalog through that function. */
export const BROWSER_SNAPSHOT_UNSUPPORTED_REASON =
  "Desktop SnapShots require the GOAT desktop app on macOS.";
/** English text of `nonMacSnapShotUnsupportedReason()`; the UI reads the catalog through that function. */
export const NON_MAC_SNAPSHOT_UNSUPPORTED_REASON =
  "Screen SnapShots are currently supported on macOS. You can still paste or attach screenshots directly.";

/** Why SnapShots are off outside the desktop app, in the active web language. */
export function browserSnapShotUnsupportedReason(locale: WebLocale = getWebLocale()): string {
  return webT("settings.snapshots.reason.browser", undefined, locale);
}

/** Why SnapShots are off on a desktop app that is not on macOS, in the active web language. */
export function nonMacSnapShotUnsupportedReason(locale: WebLocale = getWebLocale()): string {
  return webT("settings.snapshots.unsupported", undefined, locale);
}

const INITIAL_SNAPSHOT_UI_STATE: SnapShotUiState = {
  state: null,
  loadingState: false,
  status: "idle",
  feedbackMessage: null,
  errorCode: null,
  accessStatus: null,
  lastCapture: null,
  pendingDeliveries: [],
};

let uiState: SnapShotUiState = INITIAL_SNAPSHOT_UI_STATE;
let hasAutoHydrated = false;
let inFlightRefresh: Promise<DesktopSnapShotState | null> | null = null;
let localCaptureInFlight = false;
const storeListeners = new Set<() => void>();
const composerStack: SnapShotDeliveryHandler[] = [];

export function playSnapShotCaptureSound(): void {
  if (typeof window === "undefined") return;
  if (uiState.state?.settings.playSound === false) return;
  const AudioCtx =
    window.AudioContext ??
    (window as unknown as { readonly webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
  if (typeof AudioCtx !== "function") return;
  try {
    const ctx = new AudioCtx();
    const now = ctx.currentTime;
    const steps: ReadonlyArray<{ readonly freq: number; readonly delay: number; readonly dur: number; readonly gain: number }> = [
      { freq: 620, delay: 0, dur: 0.055, gain: 0.08 },
      { freq: 940, delay: 0.045, dur: 0.075, gain: 0.06 },
    ];
    for (const step of steps) {
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = "sine";
      osc.frequency.setValueAtTime(step.freq, now + step.delay);
      gain.gain.setValueAtTime(0.0001, now + step.delay);
      gain.gain.linearRampToValueAtTime(step.gain, now + step.delay + 0.008);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + step.delay + step.dur);
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(now + step.delay);
      osc.stop(now + step.delay + step.dur + 0.01);
    }
    if (typeof ctx.close === "function") {
      setTimeout(() => {
        void Promise.resolve(ctx.close()).catch(() => undefined);
      }, 220);
    }
  } catch {
    // Audio feedback is best-effort and must never interfere with snapshot delivery.
  }
}

function readDesktopBridge(): SnapShotBridge | null {
  return typeof window === "undefined" ? null : (window.goat2Desktop ?? null);
}

function resolveBridge(bridgeOverride?: SnapShotBridge | null): SnapShotBridge | null {
  return bridgeOverride === undefined ? readDesktopBridge() : bridgeOverride;
}

function setUiState(next: SnapShotUiState): void {
  uiState = next;
  for (const listener of storeListeners) listener();
}

function patchUiState(patch: Partial<SnapShotUiState>): void {
  setUiState({ ...uiState, ...patch });
}

function patchCachedState(
  patch: Partial<Pick<DesktopSnapShotState, "capturing" | "screenRecordingStatus">>,
): { readonly state?: DesktopSnapShotState } {
  return uiState.state ? { state: { ...uiState.state, ...patch } } : {};
}

function formatByteSize(bytes: number, locale: WebLocale = getWebLocale()): string {
  const number = (value: number, digits: number): string =>
    new Intl.NumberFormat(locale, { minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: false }).format(value);
  if (bytes < 1024) return webT("settings.snapshots.size.bytes", { value: number(bytes, 0) }, locale);
  if (bytes < 1024 * 1024) return webT("settings.snapshots.size.kilobytes", { value: number(bytes / 1024, 1) }, locale);
  return webT("settings.snapshots.size.megabytes", { value: number(bytes / (1024 * 1024), 2) }, locale);
}

function sanitizeFilenameSegment(raw: string | undefined, fallback: string): string {
  const cleaned = (raw ?? "").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 32);
  return cleaned.length > 0 ? cleaned : fallback;
}

function formatTimestampForFilename(iso: string): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})/.exec(iso);
  if (match) return `${match[1]}${match[2]}${match[3]}-${match[4]}${match[5]}${match[6]}`;
  const cleaned = iso.replace(/[^a-zA-Z0-9]+/g, "-").replace(/^-+|-+$/g, "");
  return cleaned.length > 0 ? cleaned : String(Date.now());
}

function buildSnapShotFilename(result: SnapShotCaptureSuccess): string {
  const segment = sanitizeFilenameSegment(result.context?.appName, result.mode);
  const stamp = formatTimestampForFilename(result.context?.capturedAt ?? new Date().toISOString());
  return `snapshot-${segment}-${stamp}.png`;
}

function buildLastCapture(result: SnapShotCaptureSuccess): SnapShotLastCapture {
  return {
    filename: buildSnapShotFilename(result),
    byteLength: result.byteLength,
    mode: result.mode,
    ...(result.context ? { context: result.context } : {}),
    capturedAt: result.context?.capturedAt ?? new Date().toISOString(),
  };
}

function formatCapturedFeedback(capture: SnapShotLastCapture): string {
  const app = capture.context?.appName?.trim();
  const size = formatByteSize(capture.byteLength);
  return app
    ? webT("settings.snapshots.feedback.capturedFrom", { filename: capture.filename, size, app })
    : webT("settings.snapshots.feedback.captured", { filename: capture.filename, size });
}

export function formatSnapShotErrorMessage(
  code: DesktopSnapShotErrorCode,
  rawMessage?: string,
  accessStatus?: DesktopScreenRecordingAccessStatus,
): string {
  const detail = rawMessage?.trim() ?? "";
  switch (code) {
    case "SCREEN_RECORDING_PERMISSION_DENIED":
      return accessStatus === "restricted"
        ? webT("settings.snapshots.error.restricted")
        : webT("settings.snapshots.error.permissionRequired");
    case "UNSUPPORTED_PLATFORM":
      return detail || nonMacSnapShotUnsupportedReason();
    case "CAPTURE_CANCELLED":
      return webT("settings.snapshots.error.cancelled");
    case "CAPTURE_TIMEOUT":
      return webT("settings.snapshots.error.timeout");
    case "CAPTURE_BUSY":
      return webT("settings.snapshots.error.busy");
    case "CAPTURE_EMPTY":
      return webT("settings.snapshots.error.empty");
    case "CAPTURE_INVALID_PNG":
      return webT("settings.snapshots.error.invalidPng");
    case "MODE_NOT_ALLOWED":
      return webT("settings.snapshots.error.modeNotAllowed");
    case "INVALID_OPTIONS":
      return detail
        ? webT("settings.snapshots.error.invalidOptionsDetail", { detail })
        : webT("settings.snapshots.error.invalidOptions");
    case "CAPTURE_FAILED":
      return detail
        ? webT("settings.snapshots.error.failedDetail", { detail })
        : webT("settings.snapshots.error.failed");
  }
}

export function getSnapShotUiState(): SnapShotUiState {
  return uiState;
}

export function subscribeSnapShotStore(listener: () => void): () => void {
  storeListeners.add(listener);
  if (!hasAutoHydrated && inFlightRefresh === null && readDesktopBridge()?.getSnapShotState) {
    hasAutoHydrated = true;
    void refreshSnapShotState();
  }
  return () => {
    storeListeners.delete(listener);
  };
}

export function useSnapShotUiState(): SnapShotUiState {
  return useSyncExternalStore(subscribeSnapShotStore, getSnapShotUiState, getSnapShotUiState);
}

export function resetSnapShotStoreForTest(): void {
  hasAutoHydrated = false;
  inFlightRefresh = null;
  localCaptureInFlight = false;
  composerStack.length = 0;
  setUiState(INITIAL_SNAPSHOT_UI_STATE);
}

export function dismissSnapShotFeedback(): void {
  patchUiState({
    feedbackMessage: null,
    errorCode: null,
    status: uiState.status === "capturing" ? "capturing" : "idle",
  });
}

export function getDesktopSnapShotPlatformInfo(
  bridgeOverride?: SnapShotBridge | null,
): DesktopSnapShotPlatformInfo {
  const bridge = resolveBridge(bridgeOverride);
  if (!bridge) {
    return { isDesktop: false, isMac: false, supported: false, unsupportedReason: browserSnapShotUnsupportedReason() };
  }
  const platform = uiState.state?.platform ?? bridge.platform ?? "";
  if (platform !== "darwin") {
    return {
      isDesktop: true,
      isMac: false,
      supported: false,
      unsupportedReason: uiState.state?.unsupportedReason ?? nonMacSnapShotUnsupportedReason(),
    };
  }
  if (uiState.state) {
    return {
      isDesktop: true,
      isMac: true,
      supported: uiState.state.supported,
      unsupportedReason: uiState.state.supported
        ? null
        : (uiState.state.unsupportedReason ?? nonMacSnapShotUnsupportedReason()),
    };
  }
  const hasBridgeApi =
    typeof bridge.captureMacSnapShot === "function" || typeof bridge.getSnapShotState === "function";
  return {
    isDesktop: true,
    isMac: true,
    supported: hasBridgeApi,
    unsupportedReason: hasBridgeApi ? null : webT("settings.snapshots.reason.noBridge"),
  };
}

function applyDesktopState(nextState: DesktopSnapShotState): void {
  const nextStatus: SnapShotUiStatus =
    nextState.capturing || localCaptureInFlight
      ? "capturing"
      : uiState.status === "capturing"
        ? "idle"
        : uiState.status;
  patchUiState({
    state: nextState,
    loadingState: false,
    accessStatus: nextState.screenRecordingStatus,
    status: nextStatus,
  });
}

function applyCaptureError(
  code: DesktopSnapShotErrorCode,
  rawMessage: string,
  accessStatus?: DesktopScreenRecordingAccessStatus,
): void {
  const nextAccessStatus =
    accessStatus ?? (code === "SCREEN_RECORDING_PERMISSION_DENIED" ? "denied" : uiState.accessStatus);
  patchUiState({
    status: "error",
    errorCode: code,
    accessStatus: nextAccessStatus,
    feedbackMessage: formatSnapShotErrorMessage(code, rawMessage, nextAccessStatus ?? undefined),
    ...patchCachedState({
      capturing: false,
      ...(nextAccessStatus ? { screenRecordingStatus: nextAccessStatus } : {}),
    }),
  });
}

export async function refreshSnapShotState(
  bridgeOverride?: SnapShotBridge | null,
): Promise<DesktopSnapShotState | null> {
  const bridge = resolveBridge(bridgeOverride);
  if (!bridge?.getSnapShotState) {
    patchUiState({ loadingState: false });
    return null;
  }
  if (inFlightRefresh !== null && bridgeOverride === undefined) return inFlightRefresh;

  patchUiState({ loadingState: true });
  const request = Promise.resolve()
    .then(() => bridge.getSnapShotState?.())
    .then((nextState) => {
      if (!nextState) {
        patchUiState({ loadingState: false });
        return null;
      }
      applyDesktopState(nextState);
      return nextState;
    })
    .catch((err: unknown) => {
      const detail = err instanceof Error ? err.message : String(err);
      patchUiState({
        loadingState: false,
        status: "error",
        errorCode: "CAPTURE_FAILED",
        feedbackMessage: webT("settings.snapshots.feedback.refreshFailed", { detail }),
      });
      return null;
    })
    .finally(() => {
      if (inFlightRefresh === request) inFlightRefresh = null;
    });

  if (bridgeOverride === undefined) inFlightRefresh = request;
  return request;
}

export async function updateDesktopSnapShotSettings(
  patch: DesktopSnapShotSettingsPatch,
  bridgeOverride?: SnapShotBridge | null,
): Promise<
  | { readonly ok: true; readonly state: DesktopSnapShotState }
  | { readonly ok: false; readonly message: string }
> {
  const bridge = resolveBridge(bridgeOverride);
  if (!bridge?.updateSnapShotSettings) {
    const message = getDesktopSnapShotPlatformInfo(bridge).unsupportedReason ?? browserSnapShotUnsupportedReason();
    patchUiState({ status: "error", errorCode: "UNSUPPORTED_PLATFORM", feedbackMessage: message });
    return { ok: false, message };
  }
  try {
    const nextState = await bridge.updateSnapShotSettings(patch);
    patchUiState({
      state: nextState,
      accessStatus: nextState.screenRecordingStatus,
      ...(uiState.status === "error" ? { status: "idle", errorCode: null, feedbackMessage: null } : {}),
    });
    return { ok: true, state: nextState };
  } catch (err: unknown) {
    const message = err instanceof Error ? err.message : String(err);
    patchUiState({
      status: "error",
      errorCode: "CAPTURE_FAILED",
      feedbackMessage: webT("settings.snapshots.feedback.updateFailed", { detail: message }),
    });
    return { ok: false, message };
  }
}

export async function captureDesktopSnapShot(
  options?: Partial<DesktopSnapShotOptions>,
  bridgeOverride?: SnapShotBridge | null,
): Promise<DesktopSnapShotCaptureResult> {
  const bridge = resolveBridge(bridgeOverride);
  if (!bridge || typeof bridge.captureMacSnapShot !== "function") {
    const message = getDesktopSnapShotPlatformInfo(bridge).unsupportedReason ?? browserSnapShotUnsupportedReason();
    patchUiState({ status: "error", errorCode: "UNSUPPORTED_PLATFORM", feedbackMessage: message });
    return { ok: false, code: "UNSUPPORTED_PLATFORM", message };
  }

  const requestOptions: DesktopSnapShotOptions = {
    mode: options?.mode ?? uiState.state?.settings.defaultMode ?? "interactive",
    includeContext: options?.includeContext ?? false,
    ...(options?.displayIndex !== undefined ? { displayIndex: options.displayIndex } : {}),
    ...(options?.windowId !== undefined ? { windowId: options.windowId } : {}),
    ...(options?.rect !== undefined ? { rect: options.rect } : {}),
    ...(options?.includeShadow !== undefined ? { includeShadow: options.includeShadow } : {}),
    ...(options?.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
  };

  localCaptureInFlight = true;
  patchUiState({
    status: "capturing",
    errorCode: null,
    feedbackMessage: webT("settings.snapshots.feedback.selectArea"),
  });

  try {
    const result = await bridge.captureMacSnapShot(requestOptions);
    if (result.ok) {
      const lastCapture = buildLastCapture(result);
      patchUiState({
        status: "captured",
        errorCode: null,
        accessStatus: "granted",
        lastCapture,
        feedbackMessage: formatCapturedFeedback(lastCapture),
        ...patchCachedState({ capturing: false }),
      });
      playSnapShotCaptureSound();
      return result;
    }
    if (result.code === "CAPTURE_CANCELLED") {
      patchUiState({
        status: "cancelled",
        errorCode: "CAPTURE_CANCELLED",
        feedbackMessage: formatSnapShotErrorMessage("CAPTURE_CANCELLED", result.message),
        ...patchCachedState({ capturing: false }),
      });
      return result;
    }
    applyCaptureError(result.code, result.message, result.accessStatus);
    return result;
  } catch (err: unknown) {
    const rawMessage = err instanceof Error ? err.message : String(err);
    const message = formatSnapShotErrorMessage("CAPTURE_FAILED", rawMessage);
    patchUiState({
      status: "error",
      errorCode: "CAPTURE_FAILED",
      feedbackMessage: message,
      ...patchCachedState({ capturing: false }),
    });
    return { ok: false, code: "CAPTURE_FAILED", message };
  } finally {
    localCaptureInFlight = false;
  }
}

const SNAPSHOT_GUIDE_TARGET: DesktopPermissionGuideTarget = Object.freeze({ self: true });

export async function openSnapShotPermissionSettings(
  pane: "screen-recording" | "accessibility",
  bridgeOverride?: SnapShotBridge | null,
): Promise<boolean> {
  const bridge = resolveBridge(bridgeOverride);
  if (!bridge) {
    patchUiState({ feedbackMessage: browserSnapShotUnsupportedReason() });
    return false;
  }
  try {
    // GOAT 2 itself runs screencapture, so the guide targets this app; without a target the desktop
    // guides the Computer Use helper, which SnapShot never uses.
    if (typeof bridge.openPermissionGuide === "function") return await bridge.openPermissionGuide(pane, SNAPSHOT_GUIDE_TARGET);
    if (typeof bridge.openSystemSettings === "function") return await bridge.openSystemSettings(pane, SNAPSHOT_GUIDE_TARGET);
    patchUiState({ feedbackMessage: webT("settings.snapshots.feedback.openSettingsUnavailable") });
    return false;
  } catch (err: unknown) {
    const detail = err instanceof Error ? err.message : String(err);
    patchUiState({ status: "error", errorCode: "CAPTURE_FAILED", feedbackMessage: webT("settings.snapshots.feedback.openSettingsFailed", { detail }) });
    return false;
  }
}

function decodeBase64ToBytes(base64: string): Uint8Array<ArrayBuffer> {
  const binary = globalThis.atob(base64.replace(/\s+/g, ""));
  const bytes = new Uint8Array(new ArrayBuffer(binary.length));
  for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

export function snapShotResultToFile(result: SnapShotCaptureSuccess): File {
  return new File([decodeBase64ToBytes(result.base64)], buildSnapShotFilename(result), { type: "image/png" });
}

export function formatSnapShotContextBlock(context: DesktopSnapShotContext): string {
  const lines: string[] = [];
  if (context.appName?.trim()) lines.push(`App: ${context.appName.trim()}`);
  if (context.windowTitle?.trim()) lines.push(`Window: ${context.windowTitle.trim()}`);
  if (context.bundleId?.trim()) lines.push(`Bundle ID: ${context.bundleId.trim()}`);
  if (context.accessibilitySummary?.trim()) lines.push(`Accessibility: ${context.accessibilitySummary.trim()}`);
  return lines.length === 0 ? `[SnapShot Context · ${context.capturedAt}]` : `[SnapShot Context]\n${lines.join("\n")}`;
}

export function appendSnapShotContextToMessage(
  text: string,
  items: ReadonlyArray<{ readonly status?: string; readonly snapShotContext?: DesktopSnapShotContext | undefined }>,
): string {
  const blocks: string[] = [];
  for (const item of items) {
    if (item.status !== undefined && item.status !== "ready") continue;
    if (!item.snapShotContext) continue;
    const { appName, windowTitle, bundleId, accessibilitySummary } = item.snapShotContext;
    if (!appName?.trim() && !windowTitle?.trim() && !bundleId?.trim() && !accessibilitySummary?.trim()) {
      continue;
    }
    blocks.push(formatSnapShotContextBlock(item.snapShotContext));
  }
  if (blocks.length === 0) return text;
  const trimmed = text.trim();
  const suffix = blocks.join("\n\n");
  return trimmed.length > 0 ? `${trimmed}\n\n${suffix}` : suffix;
}

export function formatSnapShotShortcutLabel(accelerator: string, isMac: boolean): string {
  const parts = accelerator.split("+").map((p) => p.trim()).filter((p) => p.length > 0);
  if (parts.length === 0) return "";
  const mapped = parts.map((part) => {
    const lower = part.toLowerCase();
    if (lower === "commandorcontrol" || lower === "cmdorctrl") return isMac ? "⌘" : "Ctrl";
    if (lower === "command" || lower === "cmd" || lower === "meta" || lower === "super") return isMac ? "⌘" : "Super";
    if (lower === "control" || lower === "ctrl") return isMac ? "⌃" : "Ctrl";
    if (lower === "shift") return isMac ? "⇧" : "Shift";
    if (lower === "alt" || lower === "option" || lower === "altgr") return isMac ? "⌥" : "Alt";
    if (lower === "escape" || lower === "esc") return "Esc";
    if (lower === "space") return "Space";
    return part.length === 1 ? part.toUpperCase() : part;
  });
  return isMac ? mapped.join("") : mapped.join("+");
}

function deliverToComposer(handler: SnapShotDeliveryHandler, result: SnapShotCaptureSuccess): void {
  try {
    handler(result);
  } catch (err: unknown) {
    const detail = err instanceof Error ? err.message : String(err);
    patchUiState({
      status: "error",
      errorCode: "CAPTURE_FAILED",
      feedbackMessage: webT("settings.snapshots.feedback.attachFailed", { detail }),
    });
  }
}

export function registerActiveSnapShotComposer(handler: SnapShotDeliveryHandler): () => void {
  composerStack.push(handler);
  if (uiState.pendingDeliveries.length > 0) {
    const queued = uiState.pendingDeliveries;
    const latest = queued[queued.length - 1];
    patchUiState({
      pendingDeliveries: [],
      ...(latest ? { feedbackMessage: formatCapturedFeedback(buildLastCapture(latest)) } : {}),
    });
    for (const item of queued) deliverToComposer(handler, item);
  }
  let disposed = false;
  return () => {
    if (disposed) return;
    disposed = true;
    for (let i = composerStack.length - 1; i >= 0; i -= 1) {
      if (composerStack[i] === handler) {
        composerStack.splice(i, 1);
        break;
      }
    }
  };
}

export function handleIncomingSnapShotEvent(event: DesktopSnapShotEvent): void {
  switch (event.type) {
    case "state":
      applyDesktopState(event.state);
      return;
    case "capturing":
      patchUiState({
        status: "capturing",
        errorCode: null,
        feedbackMessage:
          event.source === "shortcut"
            ? webT("settings.snapshots.feedback.shortcutCapturing")
            : webT("settings.snapshots.feedback.selectArea"),
        ...patchCachedState({ capturing: true }),
      });
      return;
    case "cancelled":
      patchUiState({
        status: "cancelled",
        errorCode: "CAPTURE_CANCELLED",
        feedbackMessage: formatSnapShotErrorMessage("CAPTURE_CANCELLED"),
        ...patchCachedState({ capturing: false }),
      });
      return;
    case "error":
      applyCaptureError(event.code, event.message, event.accessStatus);
      return;
    case "captured": {
      const lastCapture = buildLastCapture(event.result);
      const basePatch = {
        ...patchCachedState({ capturing: false }),
        status: "captured" as const,
        errorCode: null,
        accessStatus: "granted" as const,
        lastCapture,
      };
      if (event.source === "shortcut") {
        playSnapShotCaptureSound();
        const activeHandler = composerStack[composerStack.length - 1];
        if (activeHandler) {
          patchUiState({ ...basePatch, feedbackMessage: formatCapturedFeedback(lastCapture) });
          deliverToComposer(activeHandler, event.result);
          return;
        }
        patchUiState({
          ...basePatch,
          pendingDeliveries: [...uiState.pendingDeliveries, event.result],
          feedbackMessage: webT("settings.snapshots.feedback.capturedOpenThread"),
        });
        return;
      }
      // source === "composer": update status/lastCapture without re-delivering to avoid duplicate attachment.
      patchUiState({ ...basePatch, feedbackMessage: formatCapturedFeedback(lastCapture) });
    }
  }
}
