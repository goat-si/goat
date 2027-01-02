import type { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import type { DesktopUpdates, InstallChoice, RunningWorkPort } from "./DesktopUpdates.ts";
import type { DesktopUpdaterIpcController, UpdaterBroadcastTarget, UpdaterIpcEvent, UpdaterIpcMain } from "./DesktopUpdaterIpc.ts";
import type { ElectronUpdaterAdapter } from "./ElectronUpdaterAdapter.ts";
import type { InPlaceUpdateDeps } from "./applyVerifiedUpdate.ts";
import type { FileUpdateStorage } from "./FileUpdateStorage.ts";
import type { DetectedUpdateEnvironment } from "./detectUpdateEnvironment.ts";
import type { DesktopUpdateChannel } from "./updateChannels.ts";
import type { PresencePort } from "./updatePresence.ts";
import type { UpdateQuitLimit } from "./updateQuitLimit.ts";
import type { UpdateHostIdentity } from "./UpdaterPort.ts";
import type { UpdateFetch } from "./updateFetch.ts";
import type { HostStopResult, ReplaceOutcome } from "../hostSupervisorContract.ts";
import type { HostCoreSource } from "./hostCoreStatus.ts";
import type { InstallQuestion } from "./desktopUpdatesHelpers.ts";

export interface ResolveDesktopReleasePublicKeysInput {
  readonly isPackaged?: boolean;
  readonly resourcesPath?: string | undefined;
  readonly env?: Readonly<Record<string, string | undefined>>;
}

export type ReleasePublicKeyResolution =
  | {
      readonly ok: true;
      readonly source: "bundled" | "env-path" | "env-inline";
      readonly keysPem: readonly string[];
    }
  | {
      readonly ok: false;
      readonly reason: string;
      readonly diagnostic?: UpdateDiagnostic;
    };

export interface ResolveDesktopBundlePathInput {
  readonly platform?: NodeJS.Platform;
  readonly isPackaged?: boolean;
  readonly execPath?: string;
  readonly appPath?: string;
}

export interface CreateDesktopUpdaterBackendOptions<
  TEvent extends UpdaterIpcEvent = UpdaterIpcEvent,
> {
  readonly appVersion: string;
  readonly isPackaged: boolean;
  readonly isDevChannel: boolean;
  /** CFBundleIdentifier of a channel build (apps/desktop/src/app/desktopChannel.ts); Nightly locks its channel. */
  readonly bundleId?: string;
  readonly userDataDir: string;
  readonly relaunchDataDir?: string;
  readonly execPath: string;
  readonly appPath?: string;
  readonly resourcesPath?: string;
  readonly platform?: NodeJS.Platform;
  readonly arch?: string;
  readonly runningUnderARM64Translation?: boolean;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly packagedFeedBaseUrl?: string | null;
  /** The proxy-aware client of updateFetch.ts (main process: Electron net). */
  readonly fetch: UpdateFetch;
  readonly runningWork: RunningWorkPort & { dispose?: () => void };
  readonly ipcMain: UpdaterIpcMain<TEvent>;
  readonly isTrustedInvoke: (event: TEvent) => boolean;
  readonly getBroadcastTargets: () => Iterable<UpdaterBroadcastTarget>;
  readonly askInstall: (question: InstallQuestion) => Promise<InstallChoice>;
  /** Launches a verified update installer on the host OS; empty string indicates success. */
  readonly openVerifiedArtifact: (downloadedFile: string) => Promise<string>;
  /** Opens or reveals the update helper log file. */
  readonly openUpdateLog?: (logPath: string) => Promise<boolean>;
  /** True when at least one trusted renderer window can display the in-app restart dialog. */
  readonly hasLiveWindow?: () => boolean;
  /** Escape hatch: forces immediate quit & relaunch on stalled restart or unlinked bundle. */
  readonly forceQuitAndRelaunch?: () => Promise<void> | void;
  readonly quitApp: () => void;
  /** Ends the app when the quit of an unattended update hangs. */
  readonly quitLimit?: UpdateQuitLimit;
  /**
   * Programs the in-place updater runs (ditto, hdiutil, plutil, codesign, tar) and the detached swap helper.
   * Defaults to the real argv-only execFile/spawn; tests inject fakes.
   */
  readonly inPlaceUpdateDeps?: InPlaceUpdateDeps;
  /** PID the swap helper waits on before replacing the app; defaults to process.pid. */
  readonly processId?: number;
  /** The goat2-host this app started and still owns, if any (the Windows update helper waits for it to exit). */
  readonly hostProcessId?: () => number | null;
  /** Flush draft state and freeze trusted windows until handoff commits or is cancelled. */
  readonly rendererRestart?: {
    /** An automatic update asks nothing. It waits for whoever has something unsaved. */
    prepare(automatic: boolean): Promise<boolean>;
    cancel(): Promise<void>;
  };
  /** The current host identity is distinct from the owned PID an installer waits for. */
  readonly hostHandoff?: {
    currentPid(): number | null;
    compatible(stagedPath: string, targetVersion: string, expectedPid: number): Promise<UpdateHostIdentity | null>;
    release(identity: UpdateHostIdentity): Promise<boolean>;
    /** Stops the host for a full update. Without force the host itself decides idle. Unattended: it refuses while it installs something. */
    stop(targetVersion: string, force: boolean, unattended: boolean): Promise<HostStopResult>;
    /** The update did not go on after the stop: the app stays open and needs its host again. */
    resume(): Promise<void>;
  };
  /** A host older than the one this app ships, and the person's "Restart host now". */
  readonly hostCore?: HostCoreSource & { restart(force: boolean): Promise<ReplaceOutcome> };
  readonly autoDownload?: boolean;
  readonly checkTimeoutMs?: number;
  readonly idleInstallDelayMs?: number;
  /** How soon an install that has to wait looks again. */
  readonly awayRecheckMs?: number;
  /**
   * How long the person has been away (main.ts: powerMonitor.getSystemIdleTime). An automatic install quits only once
   * they have been away AUTO_RESTART_AWAY_SECONDS, checked again right before the swap helper takes over.
   */
  readonly presence?: PresencePort;
  /** The date the update window that is open now began on (updateWindow.ts), or null while there is none. */
  readonly updateWindowDate?: () => string | null;
  readonly log?: (line: string) => void;
}

export interface DesktopUpdaterBackend {
  readonly updates: DesktopUpdates;
  readonly adapter: ElectronUpdaterAdapter;
  readonly ipc: DesktopUpdaterIpcController;
  readonly storage: FileUpdateStorage;
  readonly environment: DetectedUpdateEnvironment;
  readonly buildDefaultChannel: DesktopUpdateChannel;
  /** False when this build has no update feed: nothing checks or downloads, and no menu item offers it. */
  readonly hasUpdateFeed: boolean;
  readonly bundlePath: string | undefined;
  readonly releaseKeyResolution: ReleasePublicKeyResolution;
  configure(): void;
  isQuittingForUpdate(): boolean;
  preservedHost(): UpdateHostIdentity | null;
  /** The host's state changed (attached, replaced, queued). */
  hostChanged(): void;
  /** The downloaded version a normal quit installs, or null. */
  installOnQuitVersion(): string | null;
  clearQuittingForUpdate(): void;
  /**
   * The app keeps running after a quit that would have installed a handed-off update (the person cancelled it, or
   * the host did not detach): the waiting swap helper is told to give up, and a newer update may stage again.
   * A successful quit calls clearQuittingForUpdate only. Hand-offs with no cancel channel (installers, Windows) stay.
   */
  cancelHandOff(): Promise<void>;
  /**
   * Runs at quit (main.ts will-quit). Waits for an install still staging, so the app never exits with an update
   * disk image attached inside a staging folder; an install already handed to its helper counts as done; otherwise
   * installs a downloaded update when the policy is install-on-quit.
   */
  installOnQuit(): Promise<boolean>;
  /**
   * Cleans what earlier update attempts left on disk: disk images attached from the update cache or inside the
   * updates folder (macOS), orphaned staging folders, and cached downloads nobody will install. configure() starts
   * it; a call while one runs joins it.
   */
  sweepLeftovers(): Promise<UpdateLeftoverSweep>;
  /** Checks whether the running bundle/executable on disk was unlinked or replaced since boot. */
  checkBundleUnlinked(): boolean;
  stopOwnedEngineGroups(dataDir: string | undefined, ownedPid: number): Promise<void>;
  dispose(): void;
}

export interface UpdateLeftoverSweep {
  readonly ejected: readonly string[];
  readonly stuck: readonly string[];
  readonly removedStaging: readonly string[];
  readonly prunedCache: readonly string[];
}
