// Adapted from apps/desktop/src/updates/updateMachine.ts:1-243 @ 916b5ccc1b2.
import type { DesktopUpdateChannel } from "./updateChannels.ts";
import type { DesktopUpdateReleaseNote } from "./releaseNotes.ts";
import type { PendingUpdate } from "./UpdateStoragePort.ts";
import type { WindowsInstallResult } from "./windowsUpdateInstaller.ts";

/**
 * The last update that did not install on Windows and why: the installer's exit code and the folder its message
 * names, or the update helper's own reason (the process that kept the install folder busy, or its error).
 */
export interface DesktopInstallFailure extends WindowsInstallResult {
  readonly version: string;
}

export type DesktopUpdateStatus =
  | "disabled"
  | "idle"
  | "checking"
  | "up-to-date"
  | "up_to_date"
  | "available"
  | "downloading"
  | "staging"
  | "ready"
  | "downloaded"
  | "restarting_confirm_active"
  | "restarting_stopping_work"
  | "restarting_swapping"
  | "relaunching"
  | "error"
  | "error_retryable"
  | "error_permission"
  | "error_disk_space"
  | "error_translocated_or_readonly"
  | "timeout_stalled"
  | "unlinked_bundle_restart_required";

export type StagingSubPhase =
  | "mounting"
  | "extracting"
  | "verifying_signature"
  | "preplacing"
  | "cleaning";

export interface DesktopUpdateProgress {
  readonly percent: number | null;
  readonly transferredBytes?: number;
  readonly totalBytes?: number;
  readonly bytesPerSecond?: number;
}

export type DesktopUpdateStoppingStep =
  | "pausing_runs"
  | "flushing_threads"
  | "closing_helpers"
  | "swapping";

export interface DesktopUpdateRestartPhase {
  readonly attemptId: string;
  readonly startedAtMs: number;
  readonly deadlineMs: number;
  readonly activeWorkCount: number | null;
  readonly activeWorkLabel?: string;
  readonly stoppingStep?: DesktopUpdateStoppingStep;
  readonly preStaged: boolean;
  readonly stalled?: boolean;
  /** Confirmation only: the running host is proven to work with the new app, so "app only" may be offered. */
  readonly uiOnlyAvailable?: boolean;
}

export interface DesktopUpdateErrorDetail {
  readonly context: "check" | "download" | "stage" | "restart" | "environment";
  readonly code: string | null;
  readonly message: string;
  readonly requiredBytes?: number;
  readonly availableBytes?: number;
  readonly logPath?: string;
  readonly manualDownloadVersion?: string;
}

export interface AppliedDesktopUpdateInfo {
  readonly fromVersion: string;
  readonly targetVersion: string;
  readonly releaseNotes: readonly DesktopUpdateReleaseNote[];
}

export interface ConfirmUpdateWorkspaceResult {
  readonly confirmed: boolean;
  readonly appliedUpdate?: AppliedDesktopUpdateInfo;
}

/** The attached goat2-host is older than the one this app ships and must restart to catch up. */
export interface DesktopHostCoreState {
  readonly runningVersion: string;
  readonly shippedVersion: string;
  /** The supervisor replaces it by itself once no work runs. */
  readonly replaceQueued: boolean;
  /** Threads that keep it waiting; null while unknown. */
  readonly busyThreads: number | null;
}

/** What "Restart host now" did: busy asks the person first, refused says why. */
export type RestartHostResult =
  | { readonly kind: "replaced" }
  | { readonly kind: "busy"; readonly busyThreads: number }
  | { readonly kind: "refused"; readonly reason: string };

/** force: stop work, update app and host. ui-only: keep the host (only from the confirmation, only when proven). */
export type DesktopUpdateInstallMode = "interactive" | "force" | "when-work-finishes" | "ui-only" | "cancel";

export interface ReadyUpdateTarget {
  readonly epoch: string;
  readonly seq: number;
  readonly version: string;
}

export interface DesktopUpdateInstallRequest {
  readonly expectedReady?: ReadyUpdateTarget;
  readonly mode?: DesktopUpdateInstallMode;
  readonly attemptId?: string;
}

export interface DesktopUpdateState {
  epoch: string;
  seq: number;
  installPolicy: "restart-when-idle" | "install-on-quit" | "paused";
  pendingUpdate: PendingUpdate | null;
  recoveryStatus: "restoring" | "needs-network" | null;
  hostArch: string;
  appArch: string;
  runningUnderArm64Translation: boolean;
  notAppliedVersion?: string;
  lastInstallFailure?: DesktopInstallFailure;
  installationNotice?: string;
  enabled: boolean;
  status: DesktopUpdateStatus;
  channel: DesktopUpdateChannel;
  currentVersion: string;
  availableVersion: string | null;
  downloadedVersion: string | null;
  stagedVersion: string | null;
  stagingPhase: StagingSubPhase | null;
  preStaged: boolean;
  progress: DesktopUpdateProgress | null;
  restart: DesktopUpdateRestartPhase | null;
  errorDetail: DesktopUpdateErrorDetail | null;
  lastAppliedUpdate?: AppliedDesktopUpdateInfo;
  hostCore?: DesktopHostCoreState | null;
  releaseNotes: readonly DesktopUpdateReleaseNote[];
  omittedReleaseCount: number;
  downloadPercent: number | null;
  checkedAt: string | null;
  message: string | null;
  errorContext: "check" | "download" | "install" | null;
  canRetry: boolean;
  pendingRestartWorkCount?: number | null;
  pendingRestartReason: "running-work" | "busy" | "unknown" | "paused" | null;
}

export function isReadyUpdateStatus(status: DesktopUpdateStatus): boolean {
  return status === "ready" || status === "downloaded";
}

function generateEpoch(): string {
  if (typeof globalThis.crypto?.randomUUID === "function") {
    return globalThis.crypto.randomUUID();
  }
  return `epoch-${Date.now()}-${Math.random().toString(16).slice(2)}`;
}

export function initialState(
  currentVersion: string,
  channel: DesktopUpdateChannel,
  epoch = generateEpoch(),
): DesktopUpdateState {
  return {
    epoch,
    seq: 0,
    installPolicy: "install-on-quit",
    pendingUpdate: null,
    recoveryStatus: null,
    hostArch: process.arch,
    appArch: process.arch,
    runningUnderArm64Translation: false,
    enabled: channel !== "dev",
    status: channel === "dev" ? "disabled" : "idle",
    channel,
    currentVersion,
    availableVersion: null,
    downloadedVersion: null,
    stagedVersion: null,
    stagingPhase: null,
    preStaged: false,
    progress: null,
    restart: null,
    errorDetail: null,
    releaseNotes: [],
    omittedReleaseCount: 0,
    downloadPercent: null,
    checkedAt: null,
    message: null,
    errorContext: null,
    canRetry: false,
    pendingRestartReason: null,
  };
}

export function checkStart(s: DesktopUpdateState, checkedAt: string): DesktopUpdateState {
  const ready = s.stagedVersion !== null || s.downloadedVersion !== null;
  return {
    ...s,
    status: "checking",
    checkedAt,
    releaseNotes: ready ? s.releaseNotes : [],
    omittedReleaseCount: ready ? s.omittedReleaseCount : 0,
    message: null,
    downloadPercent: ready ? 100 : null,
    progress: ready ? { percent: 100 } : null,
    errorContext: null,
    errorDetail: null,
    canRetry: false,
  };
}

export function checkFailure(s: DesktopUpdateState, message: string, checkedAt: string): DesktopUpdateState {
  if (s.stagedVersion !== null || s.downloadedVersion !== null) {
    return {
      ...s,
      status: s.stagedVersion !== null ? "ready" : "downloaded",
      message: null,
      checkedAt,
      downloadPercent: 100,
      progress: { percent: 100 },
      errorContext: null,
      errorDetail: null,
      canRetry: true,
    };
  }
  return {
    ...s,
    status: "error",
    message,
    checkedAt,
    downloadPercent: null,
    progress: null,
    errorContext: "check",
    errorDetail: { context: "check", code: null, message },
    canRetry: true,
  };
}

export function available(
  s: DesktopUpdateState,
  version: string,
  checkedAt: string,
  notes: readonly DesktopUpdateReleaseNote[],
  omitted: number,
): DesktopUpdateState {
  const readySameVersion = s.stagedVersion === version || s.downloadedVersion === version;
  const preserve = readySameVersion && notes.length === 0;
  return {
    ...s,
    status: readySameVersion ? (s.stagedVersion === version ? "ready" : "downloaded") : "available",
    availableVersion: version,
    downloadedVersion: readySameVersion ? version : null,
    stagedVersion: s.stagedVersion === version ? version : null,
    stagingPhase: null,
    preStaged: s.stagedVersion === version ? s.preStaged : false,
    releaseNotes: preserve ? s.releaseNotes : notes,
    omittedReleaseCount: preserve ? s.omittedReleaseCount : omitted,
    downloadPercent: readySameVersion ? 100 : null,
    progress: readySameVersion ? { percent: 100 } : null,
    checkedAt,
    message: null,
    errorContext: null,
    errorDetail: null,
    canRetry: readySameVersion,
  };
}

export function noUpdate(s: DesktopUpdateState, checkedAt: string): DesktopUpdateState {
  const readyVersion = s.stagedVersion ?? s.downloadedVersion;
  if (readyVersion !== null) {
    return {
      ...s,
      status: s.stagedVersion !== null ? "ready" : "downloaded",
      availableVersion: readyVersion,
      downloadPercent: 100,
      progress: { percent: 100 },
      checkedAt,
      message: null,
      errorContext: null,
      errorDetail: null,
      canRetry: true,
    };
  }
  return {
    ...s,
    status: "up-to-date",
    availableVersion: null,
    downloadedVersion: null,
    stagedVersion: null,
    stagingPhase: null,
    preStaged: false,
    releaseNotes: [],
    omittedReleaseCount: 0,
    downloadPercent: null,
    progress: null,
    checkedAt,
    message: null,
    errorContext: null,
    errorDetail: null,
    canRetry: false,
  };
}

export function downloadFailure(s: DesktopUpdateState, message: string): DesktopUpdateState {
  return {
    ...s,
    status: s.availableVersion ? "available" : "error_retryable",
    message,
    downloadPercent: null,
    progress: null,
    stagingPhase: null,
    errorContext: "download",
    errorDetail: {
      context: "download",
      code: null,
      message,
      ...(s.availableVersion ? { manualDownloadVersion: s.availableVersion } : {}),
    },
    canRetry: s.availableVersion !== null,
  };
}
