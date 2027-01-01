import { compareSemverVersions } from "@goat2/client/semver";
import { randomUUID } from "node:crypto";
import { UpdateCheckTimeout, UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { desktopText, subscribeDesktopUiStrings } from "../i18n/desktopText.ts";
// Adapted from apps/desktop/src/updates/DesktopUpdates.ts:291-510,750-930,970-1219,1298-1456 @ 916b5ccc1b2.
import type { UpdateStoragePort } from "./UpdateStoragePort.ts";
import { downloadWithNetworkRetry } from "./automaticDownloadRetry.ts";
import { checkFailureMessage, classifyTypedUpdateError, describeUpdateErrorCause, downloadFailureMessage, installFailureMessage } from "./updateFailures.ts";
import { normalizeDesktopUpdateReleaseNotes, releaseNotesOfOfferedVersion } from "./releaseNotes.ts";
import { isDesktopVersionTransitionAllowed, isNightlyDesktopVersion, resolveDefaultDesktopUpdateChannel, type DesktopUpdateChannel } from "./updateChannels.ts";
import {
  buildBlockedInstallationDownloadPatch, buildBundleSwapResetPatch, buildDownloadReadyPatch,
  buildDownloadStartPatch, buildRefreshFailedPatch, buildRestartSnapshot, buildSwappingPatch, buildUnlinkedBundlePatch,
  isDownloadBlockedNoticeId, isRetryableUpdateErrorStatus, isSameHostCore, parseDownloadProgress, parseUpdateInfo, refreshRunningWork,
  matchesReadyTarget, readyTarget, watchRestartStall, relocalizeUpdateMessage, renderInstallationNotice, resolveInstallationNoticeId,
  type DesktopUpdateInstallPolicy, type DesktopUpdatesOptions, type InstallChoice,
  type InstallationNoticeId, type RunningWorkPort, type UpdateActionResult,
} from "./desktopUpdatesHelpers.ts";
import {
  available, checkFailure, checkStart, downloadFailure, initialState, isReadyUpdateStatus, noUpdate,
  type AppliedDesktopUpdateInfo, type DesktopHostCoreState, type DesktopUpdateInstallRequest, type DesktopUpdateState, type StagingSubPhase,
} from "./updateMachine.ts";
import type { UpdateHostIdentity, UpdateInfo, UpdaterEvent, UpdaterListener } from "./UpdaterPort.ts";
import { isPersonAway } from "./updatePresence.ts";
import { readUpdateReadiness } from "./updateReadinessGate.ts";

export type { DesktopUpdateInstallPolicy, DesktopUpdatesOptions, InstallChoice, RunningWorkPort, UpdateActionResult };

type InstallOrigin = "policy" | "explicit" | "confirmed";
const DEFAULT_RESTART_STALL_TIMEOUT_MS = 15_000;

export class DesktopUpdates {
  private state: DesktopUpdateState;
  private readonly epoch: string;
  private seq = 0;
  private action: "check" | "download" | "stage" | "install" | "channel" | null = null;
  private checkInFlight: Promise<{ checked: boolean; state: DesktopUpdateState }> | null = null;
  private listeners = new Set<(state: DesktopUpdateState) => void>();
  private handlers: Array<[UpdaterEvent, UpdaterListener]> = [];
  private timers: ReturnType<typeof setTimeout>[] = [];
  private idleInstallTimer: ReturnType<typeof setTimeout> | undefined;
  private restartStallTimer: ReturnType<typeof setTimeout> | undefined;
  private waitingForAway = false;
  private stopWork: (() => void) | undefined;
  private deferredVersion: string | null = null;
  private deferredOrigin: InstallOrigin | null = null;
  private activeDownload: { version: string; channel: DesktopUpdateChannel; received: boolean; file?: string } | null = null;
  private downloadedFile: string | undefined;
  private lastProgressEmitMs = 0;
  private restartCancelled = false;
  private confirmedAttempt: string | null = null;
  private ready: Promise<void> = Promise.resolve();
  private checkOffer: UpdateInfo | "none" | null = null;
  private configured = false;
  private disposed = false;
  private readonly options: DesktopUpdatesOptions;
  private readonly stopLocale: (() => void) | undefined;
  private readonly installationNoticeId: InstallationNoticeId | undefined;
  private hostCore: DesktopHostCoreState | null = null;
  private retainedDiagnostic: { value: string; render: () => string } | null = null;

  constructor(options: DesktopUpdatesOptions) {
    this.options = options;
    this.epoch = randomUUID();
    const noticeId = resolveInstallationNoticeId(options.installationNotice);
    this.installationNoticeId = noticeId;
    const renderedNotice = renderInstallationNotice(noticeId, options.installationNotice);
    this.state = {
      ...initialState(options.currentVersion, options.channel, this.epoch),
      ...(options.installPolicy !== undefined ? { installPolicy: options.installPolicy } : {}),
      ...options.runtimeInfo,
      ...(renderedNotice ? { installationNotice: renderedNotice } : {}),
    };
    this.stopLocale = subscribeDesktopUiStrings((previous) => {
      if (this.disposed) return;
      const installationNotice = renderInstallationNotice(noticeId, this.state.installationNotice);
      const message = relocalizeUpdateMessage(this.state.message, this.retainedDiagnostic, previous);
      if (this.state.installationNotice !== installationNotice || this.state.message !== message) {
        this.set({ ...this.state, ...(installationNotice === undefined ? {} : { installationNotice }), message });
      }
    });
  }

  getState(): DesktopUpdateState { return this.state; }
  subscribe(listener: (state: DesktopUpdateState) => void): () => void {
    this.listeners.add(listener); return () => this.listeners.delete(listener);
  }
  private set(state: DesktopUpdateState) {
    // The app on disk was replaced: its restart warning stays until the relaunch; late check/restore results never hide it.
    if (this.isBundleUnlinked() && state.status !== "unlinked_bundle_restart_required" && state.status !== "relaunching") {
      state = { ...state, ...buildUnlinkedBundlePatch(this.options.updateLogPath) };
    }
    if (this.retainedDiagnostic && state.message !== this.retainedDiagnostic.value) this.retainedDiagnostic = null;
    if (state.installationNotice === undefined && this.state.installationNotice !== undefined) state = { ...state, installationNotice: this.state.installationNotice };
    this.seq += 1;
    const stamped: DesktopUpdateState = { ...state, hostCore: this.hostCore, epoch: this.epoch, seq: this.seq };
    this.state = stamped;
    for (const listener of this.listeners) listener(stamped);
  }
  private clearLastInstallFailure(): void {
    if (this.state.lastInstallFailure === undefined) return;
    const { lastInstallFailure: _previous, ...rest } = this.state;
    this.set(rest);
  }
  private clearRestartStallTimer(): void {
    if (this.restartStallTimer !== undefined) { clearTimeout(this.restartStallTimer); this.restartStallTimer = undefined; }
  }
  private failureMessage(error: unknown, render: () => string): string {
    const value = render();
    this.retainedDiagnostic = error instanceof UpdateDiagnostic ? { value, render } : null;
    return value;
  }
  private timestamp() { return (this.options.now?.() ?? new Date()).toISOString(); }
  private nowMs() { return (this.options.now?.() ?? new Date()).getTime(); }
  private result(accepted: boolean, completed = false): UpdateActionResult { return { accepted, completed, state: this.state }; }
  private attach(event: UpdaterEvent, handler: UpdaterListener) { this.options.updater.on(event, handler); this.handlers.push([event, handler]); }
  private applyChannel(channel: Exclude<DesktopUpdateChannel, "dev">) {
    const port = this.options.updater;
    port.channel = channel; port.allowPrerelease = channel === "nightly"; port.allowDowngrade = false;
    port.autoDownload = false; port.autoInstallOnAppQuit = this.state.installPolicy === "install-on-quit";
  }
  private clearIdleInstallSchedule(): void {
    if (this.idleInstallTimer !== undefined) { clearTimeout(this.idleInstallTimer); this.idleInstallTimer = undefined; }
    this.deferredVersion = null; this.deferredOrigin = null; this.stopWork?.(); this.stopWork = undefined;
  }
  private isFailedInstallVersion(version: string | null): boolean { return version !== null && this.state.notAppliedVersion === version; }
  private awayRecheckDelay(): number { return Math.max(1, this.options.awayRecheckMs ?? 60_000); }
  private readyStatusName(): "ready" | "downloaded" { return this.state.stagedVersion !== null ? "ready" : "downloaded"; }
  private readyVersion(): string | null { return this.state.stagedVersion ?? this.state.downloadedVersion; }

  noteAppliedUpdate(applied: AppliedDesktopUpdateInfo): void {
    if (this.disposed) return;
    this.set({ ...this.state, lastAppliedUpdate: applied });
  }

  /** The attached goat2-host is older than the one this app ships (hostCoreStatus.ts); null once it is not. */
  setHostCore(hostCore: DesktopHostCoreState | null): void {
    if (this.disposed || isSameHostCore(this.hostCore, hostCore)) return;
    this.hostCore = hostCore;
    this.set(this.state);
  }

  dismissPostUpdate(): DesktopUpdateState {
    if (this.state.lastAppliedUpdate === undefined) return this.state;
    const { lastAppliedUpdate: _dismissed, ...rest } = this.state;
    this.set(rest);
    return this.state;
  }

  noteCancelledHandoff(): void {
    if (this.disposed || this.state.status === "unlinked_bundle_restart_required") return;
    this.restartCancelled = true;
    this.clearRestartStallTimer();
    this.set({ ...this.state, status: this.readyStatusName(), restart: null, canRetry: true });
  }

  markBundleUnlinked(): void {
    if (this.disposed || this.state.status === "unlinked_bundle_restart_required") return;
    this.clearIdleInstallSchedule();
    this.clearRestartStallTimer();
    void this.options.updater.invalidatePreparedUpdate?.().catch(() => undefined);
    this.set({ ...this.state, ...buildUnlinkedBundlePatch(this.options.updateLogPath) });
  }

  private scheduleRestartWhenIdle(delayOverrideMs?: number): void {
    const version = this.readyVersion();
    const eligible = () => !this.disposed && this.state.installPolicy === "restart-when-idle" && isReadyUpdateStatus(this.state.status);
    if (!eligible() || !version || (this.deferredVersion && this.deferredOrigin !== "policy") || this.isFailedInstallVersion(version)) return;
    if (this.options.runningWork.count() > 0) {
      this.deferInstall("policy");
      return;
    }
    if (this.idleInstallTimer !== undefined) clearTimeout(this.idleInstallTimer);
    const delayMs = Math.max(1, delayOverrideMs ?? this.options.idleInstallDelayMs ?? 60_000);
    const timer = setTimeout(() => {
      this.idleInstallTimer = undefined;
      if (!eligible() || this.action || this.readyVersion() !== version) return;
      if (this.options.runningWork.count() > 0) {
        this.deferInstall("policy");
        return;
      }
      void this.performInstall({ interactive: false, deferOrigin: "policy" });
    }, delayMs);
    timer.unref?.();
    this.idleInstallTimer = timer;
  }

  setInstallPolicy(policy: DesktopUpdateInstallPolicy): DesktopUpdateState {
    if (this.state.installPolicy === policy) return this.state;
    const previousPolicy = this.state.installPolicy;
    if (this.configured && this.state.channel !== "dev") {
      this.options.updater.autoInstallOnAppQuit = policy === "install-on-quit";
    }
    let pendingRestartReason = this.state.pendingRestartReason;
    if (policy === "paused") {
      this.clearIdleInstallSchedule();
      pendingRestartReason = isReadyUpdateStatus(this.state.status) ? "paused" : null;
    } else if (policy === "install-on-quit") {
      this.clearIdleInstallSchedule();
      pendingRestartReason = null;
    } else if (pendingRestartReason === "paused") {
      pendingRestartReason = null;
    }
    this.set({ ...this.state, installPolicy: policy, pendingRestartReason });
    if (policy === "restart-when-idle" && isReadyUpdateStatus(this.state.status)) {
      this.scheduleRestartWhenIdle();
    }
    if (previousPolicy === "paused" && this.wantsAutomaticDownload()) void this.automaticDownload();
    return this.state;
  }

  /** The downloaded version a quit installs, or null. */
  installOnQuitVersion(): string | null {
    const version = this.readyVersion();
    const blocked = this.disposed || !this.configured || this.action !== null || this.state.channel === "dev" ||
      this.state.installPolicy !== "install-on-quit" || !isReadyUpdateStatus(this.state.status) || !this.downloadedFile || this.isFailedInstallVersion(version);
    return version && !blocked && this.isVersionTransitionAllowed(version) ? version : null;
  }

  async installOnQuit(): Promise<boolean> {
    const version = this.installOnQuitVersion();
    const downloadedFile = this.downloadedFile;
    if (!version || !downloadedFile) return false;
    this.action = "install";
    try {
      if (!(await this.options.storage.downloadedFileExists(downloadedFile))) return false;
      if (await this.hasBundleSwap(downloadedFile)) {
        await this.options.storage.removeInstallRecord().catch(() => undefined);
        await this.options.updater.invalidatePreparedUpdate?.().catch(() => undefined);
        this.downloadedFile = undefined;
        this.set({ ...this.state, ...buildBundleSwapResetPatch() });
        return false;
      }
      await this.options.storage.writeInstallRecord(version, this.state.releaseNotes, true);
      this.clearLastInstallFailure();
      await this.options.updater.quitAndInstall();
      return true;
    } catch {
      await this.options.storage.removeInstallRecord().catch(() => undefined);
      return false;
    } finally {
      this.action = null;
    }
  }

  configure(): void {
    if (this.configured || this.disposed || this.state.channel === "dev") return;
    this.configured = true;
    this.ready = this.restore();
    void this.ready.catch(() => {});
    this.applyChannel(this.state.channel);
    this.attach("checking-for-update", () => {});
    this.attach("update-available", (raw) => {
      if (this.action === "check" || this.action === "channel" || this.action === "install" || this.action === "download") {
        this.checkOffer = parseUpdateInfo(raw);
      }
    });
    this.attach("update-not-available", () => {
      if (this.action === "check" || this.action === "channel" || this.action === "install" || this.action === "download") {
        this.checkOffer = "none";
      }
    });
    this.attach("download-progress", (raw) => {
      if (!this.activeDownload || this.state.status !== "downloading") return;
      const parsed = parseDownloadProgress(raw);
      if (!parsed) return;
      const now = this.nowMs();
      if (parsed.percent < 100 && now - this.lastProgressEmitMs < 100 && this.state.downloadPercent !== null) {
        return;
      }
      this.lastProgressEmitMs = now;
      this.set({ ...this.state, downloadPercent: parsed.percent, progress: parsed.progress });
    });
    this.attach("update-downloaded", (raw) => {
      const info = parseUpdateInfo(raw); const attempt = this.activeDownload;
      if (!attempt || !info || attempt.channel !== this.state.channel || info.version !== attempt.version || this.state.availableVersion !== info.version) return;
      const file = (info as UpdateInfo & { downloadedFile?: string }).downloadedFile;
      if (!file || attempt.received) return;
      attempt.received = true; attempt.file = file;
    });
    this.attach("error", (error, detail) => {
      if (this.action || (typeof detail === "string" && detail.startsWith("Cannot check for updates"))) return;
      const msg = this.failureMessage(error, () => desktopText("updateBackgroundError", { error: describeUpdateErrorCause(error) }));
      this.set({
        ...this.state,
        status: "error_retryable",
        message: msg,
        errorDetail: { context: "check", code: null, message: msg },
        checkedAt: this.timestamp(),
        downloadPercent: null,
        progress: null,
      });
    });
    const schedule = (check: () => void, delay: number) => {
      const timer = setTimeout(check, delay);
      timer.unref?.();
      this.timers.push(timer);
    };
    const pollInterval = 4 * 60 * 60_000;
    const poll = () => {
      if (this.disposed) return;
      void this.check("poll");
      schedule(poll, pollInterval);
    };
    schedule(() => { void this.check("startup"); }, 15_000);
    schedule(poll, pollInterval);
  }

  private isVersionTransitionAllowed(targetVersion: string): boolean {
    return isDesktopVersionTransitionAllowed(this.state.currentVersion, this.state.channel, targetVersion);
  }
  private refreshRunningWorkCount(): Promise<number | null> { return refreshRunningWork(this.options.runningWork); }
  private async hasBundleSwap(downloadedFile: string): Promise<boolean> {
    if (typeof this.options.detectBundleSwap === "function") {
      if (await this.options.detectBundleSwap(downloadedFile)) return true;
    }
    if (typeof this.options.updater.detectBundleSwap === "function") {
      if (await this.options.updater.detectBundleSwap()) return true;
    }
    return false;
  }

  private async restore(): Promise<void> {
    try {
      const [pending, notApplied, installerFailure] = await Promise.all([
        this.options.storage.readPendingUpdate(),
        this.options.storage.readNotAppliedInstallVersion(),
        this.options.storage.readInstallerFailure?.() ?? Promise.resolve(null),
      ]);
      let usable = pending;
      if (pending && (pending.channel !== this.state.channel || !this.isVersionTransitionAllowed(pending.version))) {
        await this.options.storage.writePendingUpdate(null); usable = null;
      }
      const lastInstallFailure = notApplied && installerFailure ? { version: notApplied, ...installerFailure } : null;
      this.set({
        ...this.state,
        pendingUpdate: usable,
        recoveryStatus: usable ? "restoring" : null,
        ...(notApplied ? { notAppliedVersion: notApplied } : {}),
        ...(lastInstallFailure ? { lastInstallFailure } : {}),
      });
    } catch (error) {
      const msg = this.failureMessage(error, () => desktopText("updateRestoreFailed", { error: describeUpdateErrorCause(error) }));
      this.set({ ...this.state, status: "error_retryable", message: msg, errorContext: "check", errorDetail: { context: "check", code: null, message: msg }, canRetry: true });
      throw error;
    }
  }

  dispose(): void {
    this.disposed = true;
    this.retainedDiagnostic = null;
    this.stopLocale?.();
    for (const timer of this.timers) clearTimeout(timer);
    this.timers = [];
    this.clearIdleInstallSchedule();
    this.clearRestartStallTimer();
    void this.options.updater.invalidatePreparedUpdate?.().catch(() => undefined);
    for (const [event, handler] of this.handlers) this.options.updater.off(event, handler);
    this.handlers = []; this.configured = false;
  }

  private async checkFeed(): Promise<void> {
    this.checkOffer = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const prevAllowDowngrade = this.options.updater.allowDowngrade;
    const permitNightlyToLatest = this.state.channel === "latest" && isNightlyDesktopVersion(this.state.currentVersion);
    if (permitNightlyToLatest) this.options.updater.allowDowngrade = true;
    try {
      await Promise.race([
        this.options.updater.checkForUpdates(),
        new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new UpdateCheckTimeout()), this.options.checkTimeoutMs ?? 120_000); }),
      ]);
      // The app on disk was replaced while the feed answered: its restart warning outranks any check result.
      if (this.disposed || this.isBundleUnlinked()) return;
      const offer = this.checkOffer as UpdateInfo | "none" | null;
      if (offer === "none") {
        if (this.state.pendingUpdate && !this.readyVersion()) await this.options.storage.writePendingUpdate(null);
        this.set({ ...noUpdate(this.state, this.timestamp()), ...(this.readyVersion() ? {} : { pendingUpdate: null, recoveryStatus: null, pendingRestartReason: null }) });
      } else if (offer) {
        if (resolveDefaultDesktopUpdateChannel(offer.version) !== this.state.channel) throw new UpdateDiagnostic("updateChannelMismatch");
        if (!this.isVersionTransitionAllowed(offer.version)) {
          this.set(noUpdate(this.state, this.timestamp())); return;
        }
        // Terra P1 #3: A newer offer invalidates any older staged handle before switching to "available".
        if (this.state.stagedVersion !== null && this.state.stagedVersion !== offer.version) {
          await this.options.updater.invalidatePreparedUpdate?.().catch(() => undefined);
        }
        const notes = normalizeDesktopUpdateReleaseNotes(releaseNotesOfOfferedVersion(offer), offer.version, this.state.channel, offer.releaseDate);
        this.set(available(this.state, offer.version, this.timestamp(), notes.releaseNotes, notes.omittedReleaseCount));
      } else throw new UpdateDiagnostic("updateFeedNoOffer");
    } finally {
      this.options.updater.allowDowngrade = prevAllowDowngrade;
      if (timer) clearTimeout(timer);
    }
  }

  async check(reason: "startup" | "poll" | "manual/ipc" | "menu" = "manual/ipc"): Promise<{ checked: boolean; state: DesktopUpdateState }> {
    try { await this.ready; } catch { if (!(await this.retryRestore())) return { checked: false, state: this.state }; }
    if (this.action === "check" && this.checkInFlight) return this.checkInFlight;
    // An answered or open question about running work outranks a check, which would close it.
    const restarting = this.state.status === "relaunching" || (this.state.status.startsWith("restarting_") && this.options.hasLiveWindow?.() !== false);
    if (!this.configured || this.disposed || this.state.channel === "dev" || this.action || restarting || this.state.status === "unlinked_bundle_restart_required") {
      return { checked: false, state: this.state };
    }
    this.action = "check";
    // A check asked for meanwhile joins this one (single flight) until the feed answers; the download stays with this caller.
    const flight = Promise.resolve().then(() => this.runCheck(reason));
    this.checkInFlight = flight;
    try { await flight; } finally { if (this.checkInFlight === flight) this.checkInFlight = null; }
    if (this.wantsAutomaticDownload()) {
      const download = this.automaticDownload();
      // The menu answers the feed check. Background completion is a separate event.
      if (reason === "menu") return flight;
      await download;
    }
    return { checked: true, state: this.state };
  }
  private async runCheck(reason: "startup" | "poll" | "manual/ipc" | "menu"): Promise<{ checked: boolean; state: DesktopUpdateState }> {
    this.options.log?.(`updates: checking for updates (${reason})`);
    this.set(checkStart(this.state, this.timestamp()));
    try { await this.checkFeed(); }
    catch (error) {
      if (!this.isBundleUnlinked()) this.set({ ...checkFailure(this.state, this.failureMessage(error, () => checkFailureMessage(describeUpdateErrorCause(error))), this.timestamp()), recoveryStatus: this.state.pendingUpdate ? "needs-network" : null });
    } finally { this.action = null; }
    return { checked: true, state: this.state };
  }
  private isBundleUnlinked(): boolean { return this.state.status === "unlinked_bundle_restart_required"; }
  /** A startup restore that failed (a transient storage error) runs again once per failure; concurrent callers share it. */
  private async retryRestore(): Promise<boolean> {
    if (!this.configured || this.disposed) return false;
    const failed = this.ready;
    try { await failed; return true; } catch { /* rerun below */ }
    if (this.ready === failed) { this.ready = this.restore(); void this.ready.catch(() => {}); }
    try { await this.ready; return true; } catch { return false; }
  }

  async setChannel(channel: DesktopUpdateChannel): Promise<DesktopUpdateState> {
    await this.ready;
    if (this.action) throw new UpdateDiagnostic("updateChannelBusy", { action: this.action });
    if (this.state.channel === channel) return this.state;
    // Reserved before the first await: a download, install or check started meanwhile would act on the old channel.
    this.action = "channel";
    try {
      this.clearIdleInstallSchedule();
      this.clearRestartStallTimer();
      await this.options.updater.invalidatePreparedUpdate?.().catch(() => undefined);
      await this.options.storage.writePendingUpdate(null);
      this.downloadedFile = undefined;
      const { notAppliedVersion, lastInstallFailure } = this.state;
      this.set({
        ...initialState(this.options.currentVersion, channel, this.epoch),
        installPolicy: this.state.installPolicy,
        ...this.options.runtimeInfo,
        ...(notAppliedVersion !== undefined ? { notAppliedVersion } : {}),
        ...(lastInstallFailure !== undefined ? { lastInstallFailure } : {}),
      });
      if (channel === "dev") { if (this.configured) this.detach(); return this.state; }
      if (!this.configured) { this.configure(); await this.ready; } else this.applyChannel(channel);
      this.options.updater.allowDowngrade = true;
      try { this.options.log?.("updates: checking for updates (manual/ipc)"); this.set(checkStart(this.state, this.timestamp())); await this.checkFeed(); }
      catch (error) { if (!this.isBundleUnlinked()) this.set(checkFailure(this.state, this.failureMessage(error, () => checkFailureMessage(describeUpdateErrorCause(error))), this.timestamp())); }
      finally { this.options.updater.allowDowngrade = false; }
    } finally { this.action = null; }
    if (this.wantsAutomaticDownload()) await this.automaticDownload();
    return this.state;
  }

  private wantsAutomaticDownload(): boolean {
    if (!this.configured || this.disposed || this.state.status !== "available" || this.state.installPolicy === "paused") return false;
    return this.options.autoDownload !== false || this.state.recoveryStatus === "restoring";
  }
  private detach() {
    for (const timer of this.timers) clearTimeout(timer); this.timers = [];
    for (const [event, handler] of this.handlers) this.options.updater.off(event, handler);
    this.handlers = []; this.configured = false;
  }

  async download(retryOf?: DesktopUpdateState): Promise<UpdateActionResult> {
    try { await this.ready; } catch { return this.result(false); }
    const retryableError = isRetryableUpdateErrorStatus(this.state.status) && this.state.canRetry;
    if (!this.configured || this.disposed || this.action || (this.state.status !== "available" && !retryableError) || !this.state.availableVersion || (retryOf && this.state !== retryOf)) {
      return this.result(false);
    }
    const version = this.state.availableVersion;
    if (!this.isVersionTransitionAllowed(version)) return this.result(false);
    if (isDownloadBlockedNoticeId(this.installationNoticeId) && this.installationNoticeId !== undefined) {
      const msg = this.state.installationNotice ?? desktopText(this.installationNoticeId);
      this.set({ ...this.state, ...buildBlockedInstallationDownloadPatch(this.installationNoticeId, msg, version) });
      return this.result(true, false);
    }
    // Retry pre-staging directly when the verified artifact is already on disk instead of re-downloading.
    const cachedFile = retryableError && typeof this.options.updater.prepareUpdate === "function" ? this.downloadedFile : null;
    if (cachedFile) {
      const channel = this.state.channel, retryStatus = this.state.status;
      this.action = "stage";
      let releaseAction = true;
      try {
        const exists = await this.options.storage.downloadedFileExists(cachedFile);
        if (this.disposed || !this.configured || this.state.status !== retryStatus || this.state.channel !== channel || this.state.availableVersion !== version || this.downloadedFile !== cachedFile) {
          return this.result(false);
        }
        if (exists) {
          const pending = this.state.pendingUpdate ?? { version, channel, downloadedAt: this.timestamp() };
          const pendingRestartReason = this.deferredVersion ? "running-work" : this.state.installPolicy === "paused" ? "paused" : this.state.pendingRestartReason;
          return await this.stageDownloaded(version, cachedFile, pending, pendingRestartReason);
        }
        this.action = "download";
        releaseAction = false;
        return await this.downloadReserved(version);
      } finally {
        if (releaseAction) {
          this.action = null;
          if (!this.disposed && this.deferredVersion) { if (this.options.runningWork.count() === 0) void this.installWhenIdle(); }
          else if (!this.disposed && isReadyUpdateStatus(this.state.status) && this.state.installPolicy === "restart-when-idle") this.scheduleRestartWhenIdle();
        }
      }
    }
    this.action = "download";
    return this.downloadReserved(version);
  }

  private async stageDownloaded(
    version: string,
    file: string,
    pending: NonNullable<DesktopUpdateState["pendingUpdate"]>,
    pendingRestartReason: DesktopUpdateState["pendingRestartReason"],
  ): Promise<UpdateActionResult> {
    const prepareUpdate = this.options.updater.prepareUpdate;
    if (!prepareUpdate) return this.result(true, false);
    this.action = "stage";
    this.set({ ...this.state, ...buildDownloadReadyPatch({ status: "staging", version, preStaged: false, pending, pendingRestartReason }) });
    try {
      const prepared = await prepareUpdate(file, version, (phase: StagingSubPhase) => {
        if (!this.disposed && this.state.status === "staging") this.set({ ...this.state, stagingPhase: phase });
      });
      if (this.disposed || this.state.status === "unlinked_bundle_restart_required") return this.result(true, false);
      this.set({ ...this.state, ...buildDownloadReadyPatch({ status: "ready", version, preStaged: prepared.preStaged, pending, pendingRestartReason }) });
      return this.result(true, true);
    } catch (stageError) {
      if (this.disposed || this.state.status === "unlinked_bundle_restart_required") return this.result(true, false);
      const msg = this.failureMessage(stageError, () => installFailureMessage(stageError, describeUpdateErrorCause(stageError)));
      const typed = classifyTypedUpdateError(stageError, "stage", msg, {
        ...(this.options.updateLogPath ? { logPath: this.options.updateLogPath } : {}),
        manualDownloadVersion: version,
      });
      this.set({
        ...this.state, status: typed.status, stagingPhase: null, stagedVersion: null, preStaged: false,
        message: msg, errorContext: "install", errorDetail: typed.detail, canRetry: typed.status !== "error_translocated_or_readonly",
      });
      return this.result(true, false);
    }
  }

  private async downloadReserved(version: string, releaseAction = true): Promise<UpdateActionResult> {
    const attempt: { version: string; channel: DesktopUpdateChannel; received: boolean; file?: string } = { version, channel: this.state.channel, received: false };
    this.activeDownload = attempt;
    this.lastProgressEmitMs = 0;
    this.set({ ...this.state, ...buildDownloadStartPatch() });
    try {
      const files = await this.options.updater.downloadUpdate();
      if (!attempt.received || !attempt.file || !files.includes(attempt.file)) throw new UpdateDiagnostic("updateConfirmFailed");
      const pending = { version, channel: this.state.channel, downloadedAt: this.timestamp() };
      await this.options.storage.writePendingUpdate(pending);
      this.downloadedFile = attempt.file;
      if (this.disposed || this.state.status === "unlinked_bundle_restart_required") return this.result(true, false);
      const pendingRestartReason = this.deferredVersion ? "running-work" : this.state.installPolicy === "paused" ? "paused" : this.state.pendingRestartReason;
      if (typeof this.options.updater.prepareUpdate === "function") {
        return await this.stageDownloaded(version, attempt.file, pending, pendingRestartReason);
      }
      this.set({ ...this.state, ...buildDownloadReadyPatch({ status: "downloaded", version, preStaged: false, pending, pendingRestartReason }) });
      return this.result(true, true);
    } catch (error) {
      if (this.disposed || this.state.status === "unlinked_bundle_restart_required") return this.result(true, false);
      this.set(downloadFailure(this.state, this.failureMessage(error, () => downloadFailureMessage(error))));
      return this.result(true);
    } finally {
      this.activeDownload = null;
      if (releaseAction) {
        this.action = null;
        if (this.deferredVersion) {
          if (this.options.runningWork.count() === 0) void this.installWhenIdle();
        } else if (isReadyUpdateStatus(this.state.status) && this.state.installPolicy === "restart-when-idle") {
          this.scheduleRestartWhenIdle();
        }
      }
    }
  }

  async automaticDownload(): Promise<void> {
    await downloadWithNetworkRetry<DesktopUpdateState>((state) => this.downloadAutomatically(state), this.options.sleep);
  }
  private async downloadAutomatically(retryOf?: DesktopUpdateState): Promise<UpdateActionResult> {
    try { await this.ready; } catch { return this.result(false); }
    if (this.state.installPolicy === "paused") return this.result(false);
    return this.download(retryOf);
  }

  async forceQuitAndRelaunch(): Promise<UpdateActionResult> {
    if (this.disposed) return this.result(false);
    const allowed =
      this.state.status === "unlinked_bundle_restart_required" ||
      (this.state.restart?.stalled === true && (this.state.status !== "restarting_swapping" || this.options.swapEscapeHatch === true)) ||
      this.state.status === "timeout_stalled";
    if (!allowed) return this.result(false);
    this.clearRestartStallTimer();
    this.set({
      ...this.state,
      status: "relaunching",
      restart: this.state.restart ? { ...this.state.restart, stoppingStep: "swapping" } : null,
    });
    await this.options.forceQuitAndRelaunch?.();
    return this.result(true, true);
  }

  async install(request?: DesktopUpdateInstallRequest): Promise<UpdateActionResult> {
    const mode = request?.mode ?? "interactive";
    if (request?.attemptId && request.attemptId !== this.state.restart?.attemptId) return this.result(false);
    const answering = this.state.status === "restarting_confirm_active" && this.state.restart?.attemptId === this.confirmedAttempt;
    const deferOrigin = request?.expectedReady || answering ? "confirmed" : "explicit";

    if (mode === "cancel") {
      if (
        this.state.status === "restarting_confirm_active" ||
        (this.state.status === "restarting_stopping_work" && this.state.restart?.stoppingStep !== "closing_helpers")
      ) {
        this.restartCancelled = true;
        this.clearRestartStallTimer();
        await this.options.cancelHandOff?.().catch(() => undefined);
        this.set({ ...this.state, status: this.readyStatusName(), restart: null });
        this.scheduleRestartWhenIdle();
        return this.result(true, true);
      }
      return this.result(false);
    }

    if (mode === "when-work-finishes") {
      if (this.state.status === "restarting_confirm_active" || isReadyUpdateStatus(this.state.status)) {
        this.clearRestartStallTimer();
        this.set({ ...this.state, status: this.readyStatusName(), restart: null });
        // An answer still being checked is taken back.
        if (this.action === "install") this.restartCancelled = true;
        if (this.action !== null || this.options.runningWork.count() > 0) {
          this.waitForWork(deferOrigin);
          return this.result(true, false);
        }
        return this.performInstall({ interactive: false, deferOrigin });
      }
      return this.result(false);
    }

    const force = mode === "force", uiOnly = mode === "ui-only";
    // Both answer the open question; without one there is nothing to answer.
    if ((force || uiOnly) && this.state.status !== "restarting_confirm_active") return this.result(false);
    return this.performInstall({ interactive: true, deferOrigin, expectedReady: request?.expectedReady, force, bypassReadiness: force || uiOnly, uiOnly });
  }

  /** The running host when the staged app proves it can use it. A failed proof only removes the app-only choice. */
  private async retainableHost(version: string): Promise<UpdateHostIdentity | null> {
    if (!this.downloadedFile) return null;
    try {
      return (await this.options.liveHostForUpdate?.(version, this.downloadedFile)) ?? null;
    } catch (error) {
      this.options.log?.("updates: the running host cannot be kept: " + describeUpdateErrorCause(error));
      return null;
    }
  }

  /** Asks what happens to running work: "confirm" leaves the question open in the app's own dialog. */
  private async askAboutRunningWork(
    origin: InstallOrigin, activeWorkCount: number | null, uiOnlyAvailable: boolean, preStaged: boolean, attemptId: string = randomUUID(),
  ): Promise<InstallChoice | "confirm"> {
    if (this.options.hasLiveWindow?.() !== true) return this.options.askInstall({ uiOnlyAvailable });
    this.clearRestartStallTimer();
    const stallMs = this.options.restartStallTimeoutMs ?? DEFAULT_RESTART_STALL_TIMEOUT_MS;
    const restart = buildRestartSnapshot({ attemptId, startedAtMs: this.nowMs(), stallMs, activeWorkCount, preStaged, uiOnlyAvailable });
    this.confirmedAttempt = origin === "confirmed" ? attemptId : null;
    this.set({ ...this.state, status: "restarting_confirm_active", pendingRestartReason: null, restart });
    return "confirm";
  }

  private installsByItself(force: boolean): boolean { return this.state.installPolicy === "restart-when-idle" || (force && this.state.installPolicy !== "paused"); }

  /** The person's update window is open: installs without waiting for running work. True once that was tried, also when it failed. */
  async installInWindow(): Promise<boolean> {
    if (this.deferredVersion && this.deferredOrigin !== "policy") return false;
    await this.performInstall({ interactive: false, deferOrigin: "policy", force: true });
    return this.state.status === "relaunching" || this.state.errorContext === "install";
  }

  private async refreshInstallTarget(version: string): Promise<string | null> {
    const before = this.state;
    try { await this.checkFeed(); }
    catch (error) {
      if (this.restartCancelled) return null;
      if (error instanceof UpdateCheckTimeout) {
        this.clearRestartStallTimer();
        this.set({
          ...before, status: this.readyStatusName(), installPolicy: this.state.installPolicy,
          ...buildRefreshFailedPatch(this.failureMessage(error, () => desktopText("updateRefreshFailed", { error: describeUpdateErrorCause(error) }))),
        });
        return null;
      }
      this.set({ ...before, installPolicy: this.state.installPolicy });
      return version;
    }
    if (this.restartCancelled) return null;
    const feedTarget = this.state.availableVersion;
    if (feedTarget && compareSemverVersions(feedTarget, version) > 0) return feedTarget;
    this.set({ ...before, installPolicy: this.state.installPolicy });
    return version;
  }

  private async performInstall({
    interactive,
    deferOrigin,
    expectedReady, force = false, bypassReadiness = false, uiOnly = false,
  }: {
    interactive: boolean;
    deferOrigin: InstallOrigin;
    expectedReady?: DesktopUpdateInstallRequest["expectedReady"];
    force?: boolean;
    bypassReadiness?: boolean;
    /** The person chose to keep the running host; proven again before anything restarts. */
    uiOnly?: boolean;
  }): Promise<UpdateActionResult> {
    try { await this.ready; } catch { return this.result(false); }
    const expired = () => expectedReady && !matchesReadyTarget(expectedReady, readyTarget(this.state));
    if (expired()) return this.result(false);
    const fromConfirm = (force || uiOnly) && this.state.status === "restarting_confirm_active";
    const fromRetryableError = interactive && isRetryableUpdateErrorStatus(this.state.status) && this.state.canRetry;
    const version = this.readyVersion() ?? (fromRetryableError ? this.state.availableVersion : null);
    if (!this.configured || this.disposed || this.action || (!isReadyUpdateStatus(this.state.status) && !fromConfirm && !fromRetryableError) || !version) {
      return this.result(false);
    }
    if (!interactive && deferOrigin === "policy" && !this.installsByItself(force)) return this.result(false);
    const automatic = !interactive && deferOrigin === "policy";
    if (automatic && this.isFailedInstallVersion(version)) {
      this.options.log?.("updates: not restarting on its own for " + version + ": its last install failed");
      return this.result(false);
    }
    if (automatic && !isPersonAway(this.options.presence)) {
      if (!this.waitingForAway) this.options.log?.("updates: the automatic restart waits until this computer has been idle for a while");
      this.waitingForAway = true;
      this.scheduleRestartWhenIdle(this.awayRecheckDelay());
      return this.result(false);
    }
    this.waitingForAway = false;
    if (!this.isVersionTransitionAllowed(version)) return this.result(false);
    const readiness = bypassReadiness ? { ready: true } : readUpdateReadiness();
    if (!readiness.ready) {
      this.options.log?.("updates: install waiting: " + (readiness.reason ?? "not ready"));
      if (automatic) this.scheduleRestartWhenIdle(this.awayRecheckDelay());
      else this.holdInstall(deferOrigin, interactive, force);
      return this.result(false);
    }

    this.clearIdleInstallSchedule();
    this.restartCancelled = false;
    this.action = "install";
    let deferCountAtRefresh = 0;
    let answered: "now" | "ui-only" | null = null;
    const preStaged = this.state.preStaged || this.state.stagedVersion === version;

    try {
      const initialWorkRaw = await this.refreshRunningWorkCount();
      if (expired()) return this.result(false);
      // Set only by the person's answer while work runs: an idle update always replaces the host with the app.
      let retained: UpdateHostIdentity | null = null;
      let approvedWorkCount = 0;
      let stopWork = force;

      if (initialWorkRaw !== 0 && !force) {
        if (!interactive) {
          deferCountAtRefresh = this.options.runningWork.count();
          this.deferInstall(deferOrigin);
          return this.result(true);
        }
        const host = await this.retainableHost(version);
        if (this.restartCancelled) return this.result(true, false);
        const choice = uiOnly && host ? "ui-only" : await this.askAboutRunningWork(deferOrigin, initialWorkRaw, host !== null, preStaged);
        if (choice === "now") {
          stopWork = true;
          approvedWorkCount = initialWorkRaw ?? Math.max(1, this.options.runningWork.count());
        } else if (choice === "ui-only" && host) {
          retained = host;
        } else if (choice !== "when-work-finishes") {
          if (choice === "later") this.scheduleRestartWhenIdle();
          return this.result(true, false);
        } else if (((await this.refreshRunningWorkCount()) ?? 1) > 0) {
          deferCountAtRefresh = this.options.runningWork.count();
          this.deferInstall(deferOrigin);
          return this.result(true);
        } else interactive = false;
      }

      if (this.restartCancelled) return this.result(true, false);
      const attemptId = this.state.restart?.attemptId ?? randomUUID();
      const stallMs = this.options.restartStallTimeoutMs ?? DEFAULT_RESTART_STALL_TIMEOUT_MS;
      this.set({
        ...this.state,
        status: "restarting_stopping_work",
        pendingRestartReason: null, message: null, errorContext: null, errorDetail: null,
        restart: buildRestartSnapshot({
          attemptId, startedAtMs: this.nowMs(), stallMs, activeWorkCount: initialWorkRaw, preStaged,
          stoppingStep: retained ? "flushing_threads" : "pausing_runs",
        }),
      });
      this.clearRestartStallTimer();
      this.restartStallTimer = watchRestartStall(stallMs, attemptId, () => this.disposed ? null : this.state,
        this.options.swapEscapeHatch === true, state => this.set(state));

      const target = preStaged ? version : await this.refreshInstallTarget(version);
      if (!target || this.restartCancelled) return this.result(true, false);
      if (deferOrigin === "confirmed" && target === version && this.state.installPolicy === "paused") {
        this.clearRestartStallTimer();
        this.set({ ...this.state, status: this.readyStatusName(), restart: null, pendingRestartReason: "paused" });
        return this.result(false);
      }
      const missing = this.downloadedFile === undefined || !(await this.options.storage.downloadedFileExists(this.downloadedFile));
      if (target !== version || missing) {
        this.clearRestartStallTimer();
        this.set({ ...this.state, status: "available", availableVersion: target, downloadedVersion: null, stagedVersion: null, preStaged: false, restart: null, downloadPercent: null, progress: null });
        if (deferOrigin === "confirmed" && target !== version) return this.result(false);
        const downloaded = await this.downloadReserved(target, false);
        if (!downloaded.completed) return downloaded;
        this.action = "install";
        // A new download has a different compatibility proof. Never reuse the old target's.
        retained = null;
      }
      if (!this.downloadedFile || !(await this.options.storage.downloadedFileExists(this.downloadedFile))) {
        this.clearRestartStallTimer();
        this.set({ ...this.state, status: this.readyStatusName(), restart: null, message: desktopText("updateConfirmFailed"), errorContext: "install", canRetry: true });
        return this.result(true);
      }

      if (this.state.restart) {
        this.set({ ...this.state, restart: { ...this.state.restart, stoppingStep: "flushing_threads" } });
      }
      if (this.restartCancelled) return this.result(true, false);

      // Reads the work again before each step that cannot be taken back. False: this install does not go on.
      const recheckWork = async (beforeAsking?: () => Promise<void>): Promise<boolean> => {
        const workRaw = await this.refreshRunningWorkCount();
        if (this.restartCancelled) return false;
        if (workRaw === 0) retained = null;
        const running = workRaw ?? Math.max(1, this.options.runningWork.count());
        if (force || retained || running <= approvedWorkCount) return true;
        const countAtRefresh = this.options.runningWork.count();
        await beforeAsking?.();
        let choice: InstallChoice | "confirm" = "when-work-finishes";
        if (interactive) {
          const host = await this.retainableHost(target);
          if (this.restartCancelled) return false;
          choice = await this.askAboutRunningWork(deferOrigin, workRaw, host !== null, preStaged, attemptId);
          if (choice === "confirm") return false;
          if (choice === "ui-only") retained = host;
          if (choice === "now") { stopWork = true; approvedWorkCount = running; }
          if (choice === "now" || retained) return !this.restartCancelled;
        }
        this.clearRestartStallTimer();
        this.set({ ...this.state, status: this.readyStatusName(), restart: null });
        if (choice === "when-work-finishes") {
          deferCountAtRefresh = countAtRefresh;
          this.deferInstall(deferOrigin);
        }
        return false;
      };

      if (!(await recheckWork())) return this.result(true, false);

      if (this.disposed || this.restartCancelled || (automatic && !this.installsByItself(force))) {
        this.clearRestartStallTimer();
        if (!this.restartCancelled) this.set({ ...this.state, status: this.readyStatusName(), restart: null });
        return this.result(true, false);
      }

      if (await this.hasBundleSwap(this.downloadedFile)) {
        this.clearRestartStallTimer();
        await this.options.updater.invalidatePreparedUpdate?.().catch(() => undefined);
        this.downloadedFile = undefined;
        this.set({ ...this.state, ...buildBundleSwapResetPatch() });
        return this.result(true);
      }
      if (this.restartCancelled) return this.result(true, false);

      if (this.state.restart) {
        this.set({ ...this.state, restart: { ...this.state.restart, stoppingStep: "closing_helpers" } });
      }
      await this.options.storage.writeInstallRecord(target, this.state.releaseNotes);
      if (this.restartCancelled) {
        await this.options.storage.removeInstallRecord().catch(() => undefined);
        return this.result(true, false);
      }
      this.clearLastInstallFailure();

      // Re-verify running work right after persisting the install record (before quitting)
      // so work starting during disk I/O cleanly removes the record and re-defers/confirms.
      let recorded = true;
      const unrecord = async () => { recorded = false; await this.options.storage.removeInstallRecord(); };
      if (!(await recheckWork(unrecord))) {
        if (recorded) await unrecord().catch(() => undefined);
        return this.result(true, false);
      }
      if (!recorded) await this.options.storage.writeInstallRecord(target, this.state.releaseNotes);

      this.set({ ...this.state, ...buildSwappingPatch(this.state.restart, this.options.swapEscapeHatch === true) });

      const outcome = await this.options.updater.quitAndInstall(
        retained ? { preserveHost: retained } : automatic ? { automatic: true, ...(force ? { force } : {}) } : stopWork ? { force: true } : interactive ? undefined : { waited: true },
      );
      if (this.restartCancelled && outcome === undefined) return this.result(true);
      if (outcome !== undefined) {
        this.clearRestartStallTimer();
        await this.options.storage.removeInstallRecord();
        this.set({ ...this.state, status: this.readyStatusName(), restart: null });
        const choice = interactive && outcome !== "deferred"
          ? await this.askAboutRunningWork(deferOrigin, outcome.busy, (await this.retainableHost(target)) !== null, false)
          : "when-work-finishes";
        if (choice === "now" || choice === "ui-only") answered = choice;
        else if (choice === "when-work-finishes" && deferOrigin !== "policy") this.waitForWork(deferOrigin);
        else if (choice !== "confirm") this.scheduleRestartWhenIdle(this.awayRecheckDelay());
        return this.result(true);
      }
      this.clearRestartStallTimer();
      this.set({ ...this.state, status: "relaunching" });
      return this.result(true, true);
    } catch (error) {
      this.clearRestartStallTimer();
      try {
        await this.options.storage.removeInstallRecord();
      } catch (cleanupError) {
        this.options.log?.(`updates: removing install record failed: ${describeUpdateErrorCause(cleanupError)}`);
      }
      const msg = this.failureMessage(error, () => installFailureMessage(error, describeUpdateErrorCause(error)));
      const typed = classifyTypedUpdateError(error, "restart", msg, {
        ...(this.options.updateLogPath ? { logPath: this.options.updateLogPath } : {}),
        manualDownloadVersion: version,
      });
      this.set({
        ...this.state, status: "downloaded", stagedVersion: null, preStaged: false, restart: null,
        message: msg, errorContext: "install", errorDetail: typed.detail, canRetry: true,
      });
      return this.result(true);
    } finally {
      this.action = null;
      if (answered) void this.performInstall({ interactive: true, deferOrigin, force: answered === "now", bypassReadiness: true, uiOnly: answered === "ui-only" });
      if (this.deferredVersion && deferCountAtRefresh > 0 && this.options.runningWork.count() === 0) {
        void this.installWhenIdle();
      }
    }
  }

  private holdInstall(deferOrigin: InstallOrigin, interactive: boolean, force: boolean) {
    if (deferOrigin === "confirmed") {
      if (!interactive) this.waitForWork(deferOrigin);
      return;
    }
    this.timers.push(setTimeout(() => void this.performInstall({ interactive, deferOrigin, force }), this.awayRecheckDelay()));
  }

  /** The person chose to wait. The host can refuse while no thread is counted, and then nothing announces idle: look again. */
  private waitForWork(origin: InstallOrigin): void {
    this.deferInstall(origin);
    const look = () => void (this.deferredVersion && this.action ? lookLater() : this.installWhenIdle());
    const lookLater = () => this.timers.push(setTimeout(look, this.awayRecheckDelay())); lookLater();
  }

  private deferInstall(origin: InstallOrigin): void {
    if (origin === "policy" && this.state.installPolicy !== "restart-when-idle") return;
    if (this.idleInstallTimer !== undefined) { clearTimeout(this.idleInstallTimer); this.idleInstallTimer = undefined; }
    this.deferredVersion = this.readyVersion();
    if (!this.deferredVersion) { this.deferredOrigin = null; return; }
    this.deferredOrigin = origin;
    const work = this.options.runningWork;
    const updateCount = () => {
      const count = work.reportedCount ? work.reportedCount() : work.count();
      if (this.state.pendingRestartReason !== "running-work" || this.state.pendingRestartWorkCount !== count) {
        this.set({ ...this.state, pendingRestartReason: "running-work", pendingRestartWorkCount: count });
      }
    };
    updateCount();
    this.stopWork?.();
    this.stopWork = work.subscribe(() => { updateCount(); void this.installWhenIdle(); });
  }

  private async installWhenIdle(): Promise<void> {
    const version = this.deferredVersion, origin = this.deferredOrigin;
    if (!version || !origin || this.action || this.disposed || (origin === "policy" && this.state.installPolicy !== "restart-when-idle") || this.options.runningWork.count() !== 0 || !this.readyVersion()) return;
    this.clearIdleInstallSchedule();
    this.set({ ...this.state, pendingRestartReason: null, pendingRestartWorkCount: null });
    if (origin !== "confirmed" || version === this.readyVersion()) await this.performInstall({ interactive: false, deferOrigin: origin });
  }
}
