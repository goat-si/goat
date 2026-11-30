// Adapted from apps/desktop/src/updates/DesktopUpdates.ts:291-327,1298-1350 @ 916b5ccc1b2.
export type UpdaterEvent = "checking-for-update" | "update-available" | "update-not-available" | "download-progress" | "update-downloaded" | "error";
export type UpdaterListener = (...args: unknown[]) => void;
export interface UpdaterPort {
  channel: string;
  allowPrerelease: boolean;
  allowDowngrade: boolean;
  autoDownload: boolean;
  autoInstallOnAppQuit: boolean;
  checkForUpdates(): Promise<unknown>;
  downloadUpdate(): Promise<readonly string[]>;
  quitAndInstall(): void | Promise<void>;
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
