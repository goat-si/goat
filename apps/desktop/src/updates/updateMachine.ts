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
export interface DesktopUpdateState {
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
  status: "disabled" | "idle" | "checking" | "up-to-date" | "available" | "downloading" | "downloaded" | "error";
  channel: DesktopUpdateChannel;
  currentVersion: string;
  availableVersion: string | null;
  downloadedVersion: string | null;
  releaseNotes: readonly DesktopUpdateReleaseNote[];
  omittedReleaseCount: number;
  downloadPercent: number | null;
  checkedAt: string | null;
  message: string | null;
  errorContext: "check" | "download" | "install" | null;
  canRetry: boolean;
  pendingRestartReason: "running-work" | "busy" | "unknown" | "paused" | null;
}
export function initialState(currentVersion: string, channel: DesktopUpdateChannel): DesktopUpdateState {
  return { installPolicy: "restart-when-idle", pendingUpdate: null, recoveryStatus: null, hostArch: process.arch, appArch: process.arch, runningUnderArm64Translation: false, enabled: channel !== "dev", status: channel === "dev" ? "disabled" : "idle", channel, currentVersion, availableVersion: null, downloadedVersion: null, releaseNotes: [], omittedReleaseCount: 0, downloadPercent: null, checkedAt: null, message: null, errorContext: null, canRetry: false, pendingRestartReason: null };
}
export function checkStart(s: DesktopUpdateState, checkedAt: string): DesktopUpdateState {
  const downloaded = s.downloadedVersion !== null;
  return { ...s, status: "checking", checkedAt, releaseNotes: downloaded ? s.releaseNotes : [], omittedReleaseCount: downloaded ? s.omittedReleaseCount : 0, message: null, downloadPercent: downloaded ? 100 : null, errorContext: null, canRetry: false };
}
export function checkFailure(s: DesktopUpdateState, message: string, checkedAt: string): DesktopUpdateState {
  return s.downloadedVersion !== null ? { ...s, status: "downloaded", message: null, checkedAt, downloadPercent: 100, errorContext: null, canRetry: true } : { ...s, status: "error", message, checkedAt, downloadPercent: null, errorContext: "check", canRetry: true };
}
export function available(s: DesktopUpdateState, version: string, checkedAt: string, notes: readonly DesktopUpdateReleaseNote[], omitted: number): DesktopUpdateState {
  const downloaded = s.downloadedVersion === version;
  const preserve = downloaded && notes.length === 0;
  return { ...s, status: downloaded ? "downloaded" : "available", availableVersion: version, downloadedVersion: downloaded ? version : null, releaseNotes: preserve ? s.releaseNotes : notes, omittedReleaseCount: preserve ? s.omittedReleaseCount : omitted, downloadPercent: downloaded ? 100 : null, checkedAt, message: null, errorContext: null, canRetry: downloaded };
}
export function noUpdate(s: DesktopUpdateState, checkedAt: string): DesktopUpdateState {
  return s.downloadedVersion !== null ? { ...s, status: "downloaded", availableVersion: s.downloadedVersion, downloadPercent: 100, checkedAt, message: null, errorContext: null, canRetry: true } : { ...s, status: "up-to-date", availableVersion: null, downloadedVersion: null, releaseNotes: [], omittedReleaseCount: 0, downloadPercent: null, checkedAt, message: null, errorContext: null, canRetry: false };
}
export function downloadFailure(s: DesktopUpdateState, message: string): DesktopUpdateState {
  return { ...s, status: s.availableVersion ? "available" : "error", message, downloadPercent: null, errorContext: "download", canRetry: s.availableVersion !== null };
}
