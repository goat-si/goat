import type { UpdateStoragePort } from "./UpdateStoragePort.ts";
import type { DesktopUpdateChannel } from "./updateChannels.ts";
import type { PresencePort } from "./updatePresence.ts";
import type { UpdateHostIdentity, UpdateInfo, UpdaterPort } from "./UpdaterPort.ts";
import { isReadyUpdateStatus, type DesktopHostCoreState, type DesktopUpdateState, type ReadyUpdateTarget } from "./updateMachine.ts";
import { desktopText, DESKTOP_TEXT_EN, relocalizeDesktopText } from "../i18n/desktopText.ts";

export interface RunningWorkPort {
  count(): number;
  /** Actual count for display; unknown host state is treated as busy for scheduling. */
  reportedCount?(): number | null;
  subscribe(listener: () => void): () => void;
  refresh?(): Promise<number>;
}

/** "now": stop the work, update app and host. "ui-only": keep the host and its work, update only the app. */
export type InstallChoice = "now" | "when-work-finishes" | "ui-only" | "later";
export interface InstallQuestion {
  /** The staged app proved it can use the running host. */
  readonly uiOnlyAvailable: boolean;
}
export type DesktopUpdateInstallPolicy = DesktopUpdateState["installPolicy"];
export interface DesktopUpdatesOptions {
  currentVersion: string;
  channel: DesktopUpdateChannel;
  installPolicy?: DesktopUpdateInstallPolicy;
  updater: UpdaterPort & { detectBundleSwap?: () => Promise<boolean> | boolean };
  runningWork: RunningWorkPort;
  storage: UpdateStoragePort;
  runtimeInfo?: { hostArch: string; appArch: string; runningUnderArm64Translation: boolean };
  installationNotice?: string;
  askInstall: (question: InstallQuestion) => Promise<InstallChoice>;
  /** True when at least one trusted renderer window can display the in-app RestartActiveWorkDialog. */
  hasLiveWindow?: () => boolean;
  /** Proves that a staged target can use the current host. Asked only while work runs, to offer the app-only choice. */
  liveHostForUpdate?: (targetVersion: string, downloadedFile: string) => Promise<UpdateHostIdentity | null>;
  /** Cancels any active handoff/helper cleanly before returning to ready. */
  cancelHandOff?: () => Promise<void>;
  /** Escape hatch: forces immediate quit & relaunch (stalled restart or unlinked bundle). */
  forceQuitAndRelaunch?: () => Promise<void> | void;
  /** Path to install-helper.log surfaced in error details. */
  updateLogPath?: string;
  detectBundleSwap?: (downloadedFile: string) => Promise<boolean> | boolean;
  sleep?: (ms: number) => Promise<void>;
  now?: () => Date;
  checkTimeoutMs?: number;
  idleInstallDelayMs?: number;
  restartStallTimeoutMs?: number;
  /** A hung swap may be force-quit: false where an installer helper owns the relaunch (Windows NSIS handoff). */
  swapEscapeHatch?: boolean;
  presence?: PresencePort;
  awayRecheckMs?: number;
  autoDownload?: boolean;
  log?: (line: string) => void;
}
export interface UpdateActionResult { accepted: boolean; completed: boolean; state: DesktopUpdateState }

type DesktopTextCatalog = Parameters<typeof relocalizeDesktopText>[2];
type RestartSnapshot = NonNullable<DesktopUpdateState["restart"]>;

/** The live running-work count when the port can refresh it (null when that fails or answers nonsense), else its cached count. */
export async function refreshRunningWork(port: { count(): number; refresh?(): Promise<number> }): Promise<number | null> {
  if (typeof port.refresh !== "function") return port.count();
  try {
    const refreshed = await port.refresh();
    return Number.isInteger(refreshed) && refreshed >= 0 ? refreshed : null;
  } catch {
    return null;
  }
}

export function isSameHostCore(a: DesktopHostCoreState | null, b: DesktopHostCoreState | null): boolean {
  if (a === null || b === null) return a === b;
  return a.runningVersion === b.runningVersion && a.shippedVersion === b.shippedVersion &&
    a.replaceQueued === b.replaceQueued && a.busyThreads === b.busyThreads;
}

export const INSTALLATION_NOTICE_IDS = [
  "updateInstallTranslocated",
  "updateInstallReadOnly",
  "updateInstallNeedsAdmin",
  "updateInstallWindowsCustomFolder",
  "updateInstallLinuxFlatpak",
  "updateInstallLinuxSnap",
  "updateInstallLinuxNix",
  "updateInstallLinuxReadOnly",
] as const;

export type InstallationNoticeId = (typeof INSTALLATION_NOTICE_IDS)[number];

const DOWNLOAD_BLOCKED_NOTICE_IDS: ReadonlySet<InstallationNoticeId> = new Set([
  "updateInstallTranslocated",
  "updateInstallReadOnly",
  "updateInstallWindowsCustomFolder",
  "updateInstallLinuxFlatpak",
  "updateInstallLinuxSnap",
  "updateInstallLinuxNix",
  "updateInstallLinuxReadOnly",
]);

export function isDownloadBlockedNoticeId(noticeId: InstallationNoticeId | undefined): boolean {
  return noticeId !== undefined && DOWNLOAD_BLOCKED_NOTICE_IDS.has(noticeId);
}

export function buildBlockedInstallationDownloadPatch(
  noticeId: InstallationNoticeId,
  message: string,
  manualDownloadVersion: string,
): Partial<DesktopUpdateState> {
  return {
    status: "error_translocated_or_readonly",
    stagingPhase: null,
    stagedVersion: null,
    preStaged: false,
    downloadPercent: null,
    progress: null,
    message,
    errorContext: "download",
    errorDetail: { context: "environment", code: noticeId, message, manualDownloadVersion },
    canRetry: false,
  };
}

const RELOCALIZABLE_UPDATE_TEXT_IDS = [
  "updateArtifactSwap",
  "updateBackgroundError",
  "updateRestoreFailed",
  "updateRefreshFailed",
  "updateConfirmFailed",
  "updateCheckReason",
  "updateAccessDenied",
  "updateReadOnly",
  "updateDownloadStopped",
  "updateDownloadFailed",
] as const;

export function resolveInstallationNoticeId(
  notice: string | undefined,
  translate: (id: InstallationNoticeId) => string = desktopText,
): InstallationNoticeId | undefined {
  if (!notice) return undefined;
  return INSTALLATION_NOTICE_IDS.find((id) => DESKTOP_TEXT_EN[id] === notice || translate(id) === notice);
}

export function relocalizeUpdateMessage(
  message: string | null,
  retainedDiagnostic: { value: string; render: () => string } | null,
  previous: DesktopTextCatalog,
): string | null {
  if (message === null) return null;
  if (retainedDiagnostic && message === retainedDiagnostic.value) {
    const next = retainedDiagnostic.render();
    retainedDiagnostic.value = next;
    return next;
  }
  return relocalizeDesktopText(message, RELOCALIZABLE_UPDATE_TEXT_IDS, previous);
}

export function renderInstallationNotice(
  noticeId: InstallationNoticeId | undefined,
  current: string | undefined,
): string | undefined {
  return noticeId ? desktopText(noticeId) : current;
}

export function parseUpdateInfo(value: unknown): UpdateInfo | null {
  if (!value || typeof value !== "object") return null;
  const data = value as Record<string, unknown>;
  if (typeof data.version !== "string" || !data.version) return null;
  return {
    version: data.version,
    releaseNotes: data.releaseNotes,
    ...(typeof data.releaseName === "string" ? { releaseName: data.releaseName } : {}),
    ...(typeof data.releaseDate === "string" ? { releaseDate: data.releaseDate } : {}),
    ...(typeof data.downloadedFile === "string" ? { downloadedFile: data.downloadedFile } : {}),
  };
}

export function isRetryableUpdateErrorStatus(status: DesktopUpdateState["status"]): boolean {
  return (
    status === "error_disk_space" ||
    status === "error_permission" ||
    status === "error_retryable" ||
    status === "timeout_stalled"
  );
}

export function parseDownloadProgress(raw: unknown): {
  percent: number;
  progress: NonNullable<DesktopUpdateState["progress"]>;
} | null {
  if (!raw || typeof raw !== "object") return null;
  const payload = raw as {
    percent?: unknown;
    transferred?: unknown;
    bytesTransferred?: unknown;
    total?: unknown;
    bytesPerSecond?: unknown;
  };
  const percent = payload.percent;
  if (typeof percent !== "number" || !Number.isFinite(percent) || percent < 0 || percent > 100) return null;
  const transferred = payload.transferred ?? payload.bytesTransferred;
  return {
    percent,
    progress: {
      percent,
      ...(typeof transferred === "number" && Number.isFinite(transferred) && transferred >= 0
        ? { transferredBytes: transferred }
        : {}),
      ...(typeof payload.total === "number" && Number.isFinite(payload.total) && payload.total >= 0
        ? { totalBytes: payload.total }
        : {}),
      ...(typeof payload.bytesPerSecond === "number" && Number.isFinite(payload.bytesPerSecond) && payload.bytesPerSecond >= 0
        ? { bytesPerSecond: payload.bytesPerSecond }
        : {}),
    },
  };
}

export function buildRestartSnapshot(options: {
  attemptId: string;
  startedAtMs: number;
  stallMs: number;
  activeWorkCount: number | null;
  preStaged: boolean;
  stoppingStep?: RestartSnapshot["stoppingStep"];
  uiOnlyAvailable?: boolean;
}): RestartSnapshot {
  return {
    attemptId: options.attemptId,
    startedAtMs: options.startedAtMs,
    deadlineMs: options.startedAtMs + options.stallMs,
    activeWorkCount: options.activeWorkCount,
    preStaged: options.preStaged,
    ...(options.stoppingStep !== undefined ? { stoppingStep: options.stoppingStep } : {}),
    ...(options.uiOnlyAvailable !== undefined ? { uiOnlyAvailable: options.uiOnlyAvailable } : {}),
  };
}

export function buildDownloadReadyPatch(options: {
  status: "staging" | "ready" | "downloaded";
  version: string;
  preStaged: boolean;
  pending: NonNullable<DesktopUpdateState["pendingUpdate"]>;
  pendingRestartReason: DesktopUpdateState["pendingRestartReason"];
}): Partial<DesktopUpdateState> {
  return {
    status: options.status,
    availableVersion: options.version,
    downloadedVersion: options.version,
    stagedVersion: options.status === "ready" ? options.version : null,
    stagingPhase: options.status === "staging" ? "mounting" : null,
    preStaged: options.preStaged,
    pendingUpdate: options.pending,
    recoveryStatus: null,
    downloadPercent: 100,
    progress: { percent: 100 },
    message: null,
    errorContext: null,
    errorDetail: null,
    canRetry: options.status !== "staging",
    pendingRestartReason: options.pendingRestartReason,
  };
}

export function buildRefreshFailedPatch(message: string): Partial<DesktopUpdateState> {
  return { restart: null, message, errorContext: "install", canRetry: true };
}

/** A stall of the stop is no license to interrupt a swap an installer helper owns. */
export function buildSwappingPatch(restart: DesktopUpdateState["restart"], escapeHatch: boolean): Partial<DesktopUpdateState> {
  return {
    status: "restarting_swapping",
    restart: restart ? { ...restart, stoppingStep: "swapping", ...(escapeHatch ? {} : { stalled: false }) } : null,
  };
}

export function buildUnlinkedBundlePatch(updateLogPath?: string): Partial<DesktopUpdateState> {
  const message = desktopText("updateArtifactSwap");
  return {
    status: "unlinked_bundle_restart_required",
    restart: null,
    stagingPhase: null,
    message,
    errorContext: "install",
    errorDetail: {
      context: "environment",
      code: "ENOENT",
      message,
      ...(updateLogPath ? { logPath: updateLogPath } : {}),
    },
    canRetry: false,
  };
}

export function buildBundleSwapResetPatch(): Partial<DesktopUpdateState> {
  return {
    status: "available",
    downloadedVersion: null,
    stagedVersion: null,
    preStaged: false,
    restart: null,
    message: desktopText("updateArtifactSwap"),
    errorContext: "install",
    canRetry: true,
  };
}

export function buildDownloadStartPatch(): Partial<DesktopUpdateState> {
  return {
    status: "downloading",
    downloadedVersion: null,
    stagedVersion: null,
    stagingPhase: null,
    preStaged: false,
    downloadPercent: 0,
    progress: { percent: 0 },
    message: null,
    errorContext: null,
    errorDetail: null,
    canRetry: false,
  };
}

export function readyTarget(state: DesktopUpdateState, snooze?: import("./readySnooze.ts").ReadySnooze | null): ReadyUpdateTarget | null {
  const version = state.stagedVersion ?? state.downloadedVersion;
  if (!state.enabled || !isReadyUpdateStatus(state.status) || !version || state.pendingRestartReason ||
    state.hostCore || state.errorContext || state.lastInstallFailure || state.notAppliedVersion ||
    state.installPolicy === "paused" || isDownloadBlockedNoticeId(resolveInstallationNoticeId(state.installationNotice)) ||
    (snooze?.version === version && snooze.untilMs > Date.now())) return null;
  return { epoch: state.epoch, seq: state.seq, version };
}

export function matchesReadyTarget(expected: ReadyUpdateTarget, target: ReadyUpdateTarget | null) {
  return !!target && expected.epoch === target.epoch && expected.seq === target.seq && expected.version === target.version;
}

export function watchRestartStall(stallMs: number, attemptId: string, read: () => DesktopUpdateState | null,
  swapEscapeHatch: boolean, publish: (state: DesktopUpdateState) => void) {
  const timer = setTimeout(() => {
    const state = read();
    if (!state?.restart || state.restart.attemptId !== attemptId) return;
    if (state.status === "restarting_stopping_work" || (state.status === "restarting_swapping" && swapEscapeHatch)) {
      publish({ ...state, restart: { ...state.restart, stalled: true } });
    }
  }, stallMs);
  timer.unref?.();
  return timer;
}
