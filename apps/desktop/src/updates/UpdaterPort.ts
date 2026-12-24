// Adapted from apps/desktop/src/updates/DesktopUpdates.ts:291-327,1298-1350 @ 916b5ccc1b2.
import type { StagingSubPhase } from "./updateMachine.ts";

export type UpdaterEvent = "checking-for-update" | "update-available" | "update-not-available" | "download-progress" | "update-downloaded" | "error";
export type UpdaterListener = (...args: unknown[]) => void;
/** automatic: an update the app started on its own (restart-when-idle), never one the person asked for. */
import type { UpdateHostIdentity } from "./stagedHostCompatibility.ts";
export type { UpdateHostIdentity };
export interface QuitAndInstallRequest {
  readonly automatic?: boolean;
  readonly force?: boolean;
  /** The person chose to wait until the work finishes: a host that refuses its stop is waited for as well. */
  readonly waited?: boolean;
  /** Internal proof captured for this verified target; never accepted from renderer IPC. */
  readonly preserveHost?: UpdateHostIdentity;
}
/** "deferred": an automatic install found the person back at the computer before the handoff; nothing quit.
 * busy: work began at the last moment, so the host refused its idle stop; nothing stopped and nothing quit. */
export type QuitAndInstallOutcome = void | "deferred" | { readonly busy: number };
export interface PrepareUpdateResult {
  readonly preStaged: boolean;
}
export interface UpdaterPort {
  channel: string;
  allowPrerelease: boolean;
  allowDowngrade: boolean;
  autoDownload: boolean;
  autoInstallOnAppQuit: boolean;
  checkForUpdates(): Promise<unknown>;
  downloadUpdate(): Promise<readonly string[]>;
  /** Optional Phase 1 background pre-staging right after download verification. */
  prepareUpdate?(
    downloadedFile: string,
    version: string,
    onPhase?: (phase: StagingSubPhase) => void,
  ): Promise<PrepareUpdateResult>;
  /** Optional invalidation of any background-prepared handle (channel switch, newer offer, dispose). */
  invalidatePreparedUpdate?(): Promise<void>;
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
