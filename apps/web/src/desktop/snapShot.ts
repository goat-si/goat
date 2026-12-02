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
  Goat2DesktopBridge,
} from "../env.d.ts";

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

export const BROWSER_SNAPSHOT_UNSUPPORTED_REASON =
  "Desktop SnapShots require the GOAT desktop app on macOS.";
export const NON_MAC_SNAPSHOT_UNSUPPORTED_REASON =
  "Screen SnapShots are currently supported on macOS. You can still paste or attach screenshots directly.";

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

function formatByteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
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
  const appLabel = capture.context?.appName?.trim();
  const sizeLabel = formatByteSize(capture.byteLength);
  return appLabel
    ? `Captured ${capture.filename} (${sizeLabel}) from ${appLabel}.`
    : `Captured ${capture.filename} (${sizeLabel}).`;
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
        ? "Screen Recording is restricted by system policy on this Mac."
        : "Screen Recording permission is required to capture snapshots. Grant access in macOS System Settings › Privacy & Security › Screen Recording, then try again.";
    case "UNSUPPORTED_PLATFORM":
      return detail || NON_MAC_SNAPSHOT_UNSUPPORTED_REASON;
    case "CAPTURE_CANCELLED":
      return "Snapshot cancelled.";
    case "CAPTURE_TIMEOUT":
      return "Snapshot timed out before a selection was captured. Try again.";
    case "CAPTURE_BUSY":
      return "Another snapshot is already in progress. Finish or cancel it first.";
    case "CAPTURE_EMPTY":
      return "No image was captured. Select a non-empty area or window and try again.";
    case "CAPTURE_INVALID_PNG":
      return "Captured screenshot data was not a valid PNG image. Try again.";
    case "MODE_NOT_ALLOWED":
      return "That snapshot capture mode is not allowed from this view.";
    case "INVALID_OPTIONS":
      return detail ? `Invalid snapshot options: ${detail}` : "Invalid snapshot options.";
    case "CAPTURE_FAILED":
      return detail ? `Snapshot failed: ${detail}` : "Snapshot failed unexpectedly. Try again.";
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
    return { isDesktop: false, isMac: false, supported: false, unsupportedReason: BROWSER_SNAPSHOT_UNSUPPORTED_REASON };
  }
  const platform = uiState.state?.platform ?? bridge.platform ?? "";
  if (platform !== "darwin") {
    return {
      isDesktop: true,
      isMac: false,
      supported: false,
      unsupportedReason: uiState.state?.unsupportedReason ?? NON_MAC_SNAPSHOT_UNSUPPORTED_REASON,
    };
  }
  if (uiState.state) {
    return {
      isDesktop: true,
      isMac: true,
      supported: uiState.state.supported,
      unsupportedReason: uiState.state.supported
        ? null
        : (uiState.state.unsupportedReason ?? NON_MAC_SNAPSHOT_UNSUPPORTED_REASON),
    };
  }
  const hasBridgeApi =
    typeof bridge.captureMacSnapShot === "function" || typeof bridge.getSnapShotState === "function";
  return {
    isDesktop: true,
    isMac: true,
    supported: hasBridgeApi,
    unsupportedReason: hasBridgeApi ? null : "Screen SnapShots are not available in this desktop build.",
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
        feedbackMessage: `Failed to refresh SnapShot status: ${detail}`,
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
    const message = getDesktopSnapShotPlatformInfo(bridge).unsupportedReason ?? BROWSER_SNAPSHOT_UNSUPPORTED_REASON;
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
      feedbackMessage: `Failed to update SnapShot settings: ${message}`,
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
    const message = getDesktopSnapShotPlatformInfo(bridge).unsupportedReason ?? BROWSER_SNAPSHOT_UNSUPPORTED_REASON;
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
    feedbackMessage: "Select a region or window to capture (press Esc to cancel).",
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

export async function openSnapShotPermissionSettings(
  pane: "screen-recording" | "accessibility",
  bridgeOverride?: SnapShotBridge | null,
): Promise<boolean> {
  const bridge = resolveBridge(bridgeOverride);
  if (!bridge) {
    patchUiState({ feedbackMessage: BROWSER_SNAPSHOT_UNSUPPORTED_REASON });
    return false;
  }
  try {
    if (typeof bridge.openPermissionGuide === "function") return await bridge.openPermissionGuide(pane);
    if (typeof bridge.openSystemSettings === "function") return await bridge.openSystemSettings(pane);
    patchUiState({ feedbackMessage: "Unable to open macOS System Settings from this build." });
    return false;
  } catch (err: unknown) {
    const detail = err instanceof Error ? err.message : String(err);
    patchUiState({ status: "error", errorCode: "CAPTURE_FAILED", feedbackMessage: `Failed to open System Settings: ${detail}` });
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
      feedbackMessage: `Snapshot captured, but failed to attach to composer: ${detail}`,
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
            ? "Taking snapshot from shortcut (press Esc to cancel)..."
            : "Select a region or window to capture (press Esc to cancel).",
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
          feedbackMessage: "Snapshot captured — open a thread to attach it.",
        });
        return;
      }
      // source === "composer": update status/lastCapture without re-delivering to avoid duplicate attachment.
      patchUiState({ ...basePatch, feedbackMessage: formatCapturedFeedback(lastCapture) });
    }
  }
}
