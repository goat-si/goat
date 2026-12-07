// Adapted from apps/desktop/src/updates/DesktopUpdates.ts:291-327,1298-1350 @ 916b5ccc1b2.
export type UpdaterEvent = "checking-for-update" | "update-available" | "update-not-available" | "download-progress" | "update-downloaded" | "error";
export type UpdaterListener = (...args: unknown[]) => void;
/** automatic: an update the app started on its own (restart-when-idle), never one the person asked for. */
export interface QuitAndInstallRequest { readonly automatic?: boolean }
/** "deferred": an automatic install found the person back at the computer before the handoff; nothing quit. */
export type QuitAndInstallOutcome = void | "deferred";
export interface UpdaterPort {
  channel: string;
  allowPrerelease: boolean;
  allowDowngrade: boolean;
  autoDownload: boolean;
  autoInstallOnAppQuit: boolean;
  checkForUpdates(): Promise<unknown>;
  downloadUpdate(): Promise<readonly string[]>;
  quitAndInstall(request?: QuitAndInstallRequest): QuitAndInstallOutcome | Promise<QuitAndInstallOutcome>;
  on(event: UpdaterEvent, listener: UpdaterListener): void;
  off(event: UpdaterEvent, listener: UpdaterListener): void;
}
export interface UpdateInfo {
  version: string;
  releaseNotes?: unknown;
  releaseName?: string | null;
  releaseDate?: string;
}
export interface DownloadedUpdateInfo extends UpdateInfo { downloadedFile: string }
