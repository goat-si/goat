import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { desktopText, DESKTOP_TEXT_EN, relocalizeDesktopText, subscribeDesktopUiStrings } from "../i18n/desktopText.ts";
// Adapted from apps/desktop/src/updates/DesktopUpdates.ts:291-510,750-930,970-1219,1298-1456 @ 916b5ccc1b2.
import { compareSemverVersions } from "./semver.ts";
import type { UpdateStoragePort } from "./UpdateStoragePort.ts";
import { downloadWithNetworkRetry } from "./automaticDownloadRetry.ts";
import { checkFailureMessage, describeUpdateErrorCause, downloadFailureMessage, installFailureMessage } from "./updateFailures.ts";
import { normalizeDesktopUpdateReleaseNotes, releaseNotesOfOfferedVersion } from "./releaseNotes.ts";
import { isNightlyDesktopVersion, resolveDefaultDesktopUpdateChannel, type DesktopUpdateChannel } from "./updateChannels.ts";
import { available, checkFailure, checkStart, downloadFailure, initialState, noUpdate, type DesktopUpdateState } from "./updateMachine.ts";
import type { UpdateInfo, UpdaterEvent, UpdaterListener, UpdaterPort } from "./UpdaterPort.ts";
import { isPersonAway, type PresencePort } from "./updatePresence.ts";

export interface RunningWorkPort {
  count(): number;
  subscribe(listener: () => void): () => void;
  refresh?(): Promise<number>;
}
export type InstallChoice = "now" | "when-work-finishes" | "later";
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
  askInstall: () => Promise<InstallChoice>;
  detectBundleSwap?: (downloadedFile: string) => Promise<boolean> | boolean;
  sleep?: (ms: number) => Promise<void>;
  now?: () => Date;
  checkTimeoutMs?: number;
  idleInstallDelayMs?: number;
  /** How long the person has been away; an automatic restart waits for AUTO_RESTART_AWAY_SECONDS (updatePresence.ts). */
  presence?: PresencePort;
  /** Delay before an automatic restart that found the person present tries again (default 60 s). */
  awayRecheckMs?: number;
  autoDownload?: boolean;
  log?: (line: string) => void;
}
export interface UpdateActionResult { accepted: boolean; completed: boolean; state: DesktopUpdateState }
class UpdateCheckTimeout extends UpdateDiagnostic { constructor() { super("updateServerTimeout"); } }
const STARTUP_DELAY = 15_000;
const POLL_INTERVAL = 4 * 60 * 60_000;
const DEFAULT_IDLE_INSTALL_DELAY_MS = 60_000;
const DEFAULT_AWAY_RECHECK_MS = 60_000;

function updateInfo(value: unknown): UpdateInfo | null {
  if (!value || typeof value !== "object") return null;
  const data = value as Record<string, unknown>;
  if (typeof data.version !== "string" || !data.version) return null;
  return { version: data.version, releaseNotes: data.releaseNotes,
    ...(typeof data.releaseName === "string" ? { releaseName: data.releaseName } : {}),
    ...(typeof data.releaseDate === "string" ? { releaseDate: data.releaseDate } : {}),
    ...(typeof data.downloadedFile === "string" ? { downloadedFile: data.downloadedFile } : {}) };
}

export class DesktopUpdates {
  private state: DesktopUpdateState;
  private action: "check" | "download" | "install" | "channel" | null = null;
  private listeners = new Set<(state: DesktopUpdateState) => void>();
  private handlers: Array<[UpdaterEvent, UpdaterListener]> = [];
  private timers: ReturnType<typeof setTimeout>[] = [];
  private idleInstallTimer: ReturnType<typeof setTimeout> | undefined;
  private waitingForAway = false;
  private stopWork: (() => void) | undefined;
  private deferredVersion: string | null = null;
  private deferredOrigin: "policy" | "explicit" | null = null;
  private activeDownload: { version: string; channel: DesktopUpdateChannel; received: boolean; file?: string } | null = null;
  private downloadedFile: string | undefined;
  private ready: Promise<void> = Promise.resolve();
  private checkOffer: UpdateInfo | "none" | null = null;
  private configured = false;
  private disposed = false;
  private readonly options: DesktopUpdatesOptions;
  private readonly stopLocale: (() => void) | undefined;
  private retainedDiagnostic: { value: string; render: () => string } | null = null;
  constructor(options: DesktopUpdatesOptions) {
    this.options = options;
    const noticeIds = ["updateInstallTranslocated", "updateInstallReadOnly", "updateInstallNeedsAdmin", "updateInstallWindowsCustomFolder"] as const;
    const noticeId = noticeIds.find((id) => DESKTOP_TEXT_EN[id] === options.installationNotice);
    this.state = {
      ...initialState(options.currentVersion, options.channel),
      ...(options.installPolicy !== undefined ? { installPolicy: options.installPolicy } : {}),
      ...options.runtimeInfo,
      ...(options.installationNotice ? { installationNotice: noticeId ? desktopText(noticeId) : options.installationNotice } : {}),
    };
    this.stopLocale = subscribeDesktopUiStrings((previous) => {
      if (this.disposed) return;
      const installationNotice = noticeId ? desktopText(noticeId) : this.state.installationNotice;
      const message = this.state.message === null ? null : this.retainedDiagnostic && this.state.message === this.retainedDiagnostic.value
        ? this.retainedDiagnostic.render() : relocalizeDesktopText(this.state.message, [
        "updateArtifactSwap", "updateBackgroundError", "updateRestoreFailed", "updateRefreshFailed", "updateConfirmFailed",
        "updateCheckReason", "updateAccessDenied", "updateReadOnly", "updateDownloadStopped", "updateDownloadFailed",
      ], previous);
      if (this.retainedDiagnostic && message !== null && this.state.message === this.retainedDiagnostic.value) this.retainedDiagnostic.value = message;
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
    if (this.retainedDiagnostic && state.message !== this.retainedDiagnostic.value) this.retainedDiagnostic = null;
    this.state = state;
    for (const listener of this.listeners) listener(state);
  }
  /** A new install attempt replaces what the last one said. */
  private clearLastInstallFailure(): void {
    if (this.state.lastInstallFailure === undefined) return;
    const { lastInstallFailure: _previous, ...rest } = this.state;
    this.set(rest);
  }
  private failureMessage(error: unknown, render: () => string): string {
    const value = render();
    this.retainedDiagnostic = error instanceof UpdateDiagnostic ? { value, render } : null;
    return value;
  }
  private timestamp() { return (this.options.now?.() ?? new Date()).toISOString(); }
  private result(accepted: boolean, completed = false): UpdateActionResult { return { accepted, completed, state: this.state }; }
  private attach(event: UpdaterEvent, handler: UpdaterListener) { this.options.updater.on(event, handler); this.handlers.push([event, handler]); }
  private applyChannel(channel: Exclude<DesktopUpdateChannel, "dev">) {
    const port = this.options.updater;
    port.channel = channel; port.allowPrerelease = channel === "nightly"; port.allowDowngrade = false;
    port.autoDownload = false; port.autoInstallOnAppQuit = this.state.installPolicy === "install-on-quit";
  }
  private clearIdleInstallSchedule(): void {
    if (this.idleInstallTimer !== undefined) {
      clearTimeout(this.idleInstallTimer);
      this.idleInstallTimer = undefined;
    }
    this.deferredVersion = null;
    this.deferredOrigin = null;
    this.stopWork?.();
    this.stopWork = undefined;
  }
  /**
   * The downloaded version is the one whose install just failed: this app is the previous version the update helper
   * started again. Restarting for it on its own would run the same failing install again and again, so only the
   * person's own "Restart to update" (after reading why it failed) or a newer version installs.
   */
  private isFailedInstallVersion(version: string | null): boolean {
    return version !== null && this.state.notAppliedVersion === version;
  }
  /** Delay before an automatic restart that found the person present, or a deferred handoff, tries again. */
  private awayRecheckDelay(): number {
    return Math.max(1, this.options.awayRecheckMs ?? DEFAULT_AWAY_RECHECK_MS);
  }
  private scheduleRestartWhenIdle(delayOverrideMs?: number): void {
    if (
      this.disposed ||
      this.state.installPolicy !== "restart-when-idle" ||
      this.state.status !== "downloaded" ||
      !this.state.downloadedVersion ||
      (this.deferredVersion && this.deferredOrigin === "explicit") ||
      this.isFailedInstallVersion(this.state.downloadedVersion)
    ) {
      return;
    }
    if (this.options.runningWork.count() > 0) {
      this.deferInstall("policy");
      return;
    }
    if (this.idleInstallTimer !== undefined) {
      clearTimeout(this.idleInstallTimer);
      this.idleInstallTimer = undefined;
    }
    const version = this.state.downloadedVersion;
    const delayMs = Math.max(1, delayOverrideMs ?? this.options.idleInstallDelayMs ?? DEFAULT_IDLE_INSTALL_DELAY_MS);
    const timer = setTimeout(() => {
      this.idleInstallTimer = undefined;
      if (
        this.disposed ||
        this.action ||
        this.state.installPolicy !== "restart-when-idle" ||
        this.state.status !== "downloaded" ||
        this.state.downloadedVersion !== version
      ) {
        return;
      }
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
      pendingRestartReason = this.state.status === "downloaded" ? "paused" : null;
    } else if (policy === "install-on-quit") {
      this.clearIdleInstallSchedule();
      pendingRestartReason = null;
    } else if (pendingRestartReason === "paused") {
      pendingRestartReason = null;
    }
    this.set({ ...this.state, installPolicy: policy, pendingRestartReason });
    if (policy === "restart-when-idle" && this.state.status === "downloaded") {
      this.scheduleRestartWhenIdle();
    }
    // GOAT 1 resumes the automatic update when installs are turned back on (v1 DesktopUpdates.ts:1366-1371 @ 916b5ccc1b2).
    if (previousPolicy === "paused" && this.wantsAutomaticDownload()) void this.automaticDownload();
    return this.state;
  }
  async installOnQuit(): Promise<boolean> {
    if (
      this.disposed ||
      !this.configured ||
      this.action ||
      this.state.channel === "dev" ||
      this.state.installPolicy !== "install-on-quit" ||
      this.state.status !== "downloaded" ||
      !this.state.downloadedVersion ||
      !this.downloadedFile ||
      this.isFailedInstallVersion(this.state.downloadedVersion)
    ) {
      return false;
    }
    const version = this.state.downloadedVersion;
    const downloadedFile = this.downloadedFile;
    if (!this.isVersionTransitionAllowed(version)) {
      return false;
    }
    this.action = "install";
    try {
      if (!(await this.options.storage.downloadedFileExists(downloadedFile))) {
        return false;
      }
      if (await this.hasBundleSwap(downloadedFile)) {
        await this.options.storage.removeInstallRecord().catch(() => undefined);
        this.downloadedFile = undefined;
        this.set({
          ...this.state,
          status: "available",
          downloadedVersion: null,
          message: desktopText("updateArtifactSwap"),
          errorContext: "install",
          canRetry: true,
        });
        return false;
      }
      await this.options.storage.writeInstallRecord(version);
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
    this.attach("update-available", (raw) => { if (this.action === "check" || this.action === "channel" || this.action === "install" || this.action === "download") this.checkOffer = updateInfo(raw); });
    this.attach("update-not-available", () => { if (this.action === "check" || this.action === "channel" || this.action === "install" || this.action === "download") this.checkOffer = "none"; });
    this.attach("download-progress", (raw) => {
      if (!this.activeDownload || this.state.status !== "downloading" || !raw || typeof raw !== "object") return;
      const percent = (raw as { percent?: unknown }).percent;
      if (typeof percent === "number" && Number.isFinite(percent) && percent >= 0 && percent <= 100)
        this.set({ ...this.state, downloadPercent: percent });
    });
    this.attach("update-downloaded", (raw) => {
      const info = updateInfo(raw); const attempt = this.activeDownload;
      if (!attempt || !info || attempt.channel !== this.state.channel || info.version !== attempt.version || this.state.availableVersion !== info.version) return;
      const file = (info as UpdateInfo & { downloadedFile?: string }).downloadedFile;
      if (!file || attempt.received) return;
      attempt.received = true; attempt.file = file;
    });
    this.attach("error", (error, detail) => {
      if (this.action || (typeof detail === "string" && detail.startsWith("Cannot check for updates"))) return;
      this.set({ ...this.state, status: "error", message: this.failureMessage(error, () => desktopText("updateBackgroundError", { error: describeUpdateErrorCause(error) })), checkedAt: this.timestamp(), downloadPercent: null });
    });
    this.timers.push(setTimeout(() => { void this.check("startup"); }, STARTUP_DELAY));
    const poll = () => { if (this.disposed) return; void this.check("poll"); this.timers.push(setTimeout(poll, POLL_INTERVAL)); };
    this.timers.push(setTimeout(poll, POLL_INTERVAL));
  }
  private isNightlyToLatestSwitch(targetVersion: string): boolean {
    return (
      this.state.channel === "latest" &&
      isNightlyDesktopVersion(this.state.currentVersion) &&
      resolveDefaultDesktopUpdateChannel(targetVersion) === "latest"
    );
  }
  private isVersionTransitionAllowed(targetVersion: string): boolean {
    const cmp = compareSemverVersions(targetVersion, this.state.currentVersion);
    if (cmp > 0) return true;
    if (cmp === 0) return false;
    return this.isNightlyToLatestSwitch(targetVersion);
  }
  private async refreshRunningWorkCount(): Promise<number> {
    if (typeof this.options.runningWork.refresh === "function") {
      try {
        const refreshed = await this.options.runningWork.refresh();
        if (Number.isInteger(refreshed) && refreshed >= 0) return refreshed;
        return Math.max(1, this.options.runningWork.count());
      } catch {
        return Math.max(1, this.options.runningWork.count());
      }
    }
    return this.options.runningWork.count();
  }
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
      // The update did not apply and the Windows installer said why (#4262): Settings and the Update dialog show it.
      const lastInstallFailure = notApplied && installerFailure ? { version: notApplied, ...installerFailure } : null;
      this.set({
        ...this.state,
        pendingUpdate: usable,
        recoveryStatus: usable ? "restoring" : null,
        ...(notApplied ? { notAppliedVersion: notApplied } : {}),
        ...(lastInstallFailure ? { lastInstallFailure } : {}),
      });
    } catch (error) {
      this.set({ ...this.state, status: "error", message: this.failureMessage(error, () => desktopText("updateRestoreFailed", { error: describeUpdateErrorCause(error) })), errorContext: "check", canRetry: true });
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
    for (const [event, handler] of this.handlers) this.options.updater.off(event, handler);
    this.handlers = []; this.configured = false;
  }
  private async checkFeed(): Promise<void> {
    this.checkOffer = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const prevAllowDowngrade = this.options.updater.allowDowngrade;
    const permitNightlyToLatest = this.state.channel === "latest" && isNightlyDesktopVersion(this.state.currentVersion);
    if (permitNightlyToLatest) {
      this.options.updater.allowDowngrade = true;
    }
    try {
      await Promise.race([
        this.options.updater.checkForUpdates(),
        new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new UpdateCheckTimeout()), this.options.checkTimeoutMs ?? 120_000); }),
      ]);
      const offer = this.checkOffer as UpdateInfo | "none" | null;
      if (offer === "none") {
        if (this.state.pendingUpdate && !this.state.downloadedVersion) await this.options.storage.writePendingUpdate(null);
        this.set({ ...noUpdate(this.state, this.timestamp()), ...(this.state.downloadedVersion ? {} : { pendingUpdate: null, recoveryStatus: null, pendingRestartReason: null }) });
      }
      else if (offer) {
        if (resolveDefaultDesktopUpdateChannel(offer.version) !== this.state.channel) throw new UpdateDiagnostic("updateChannelMismatch");
        if (!this.isVersionTransitionAllowed(offer.version)) {
          this.set(noUpdate(this.state, this.timestamp())); return;
        }
        const notes = normalizeDesktopUpdateReleaseNotes(releaseNotesOfOfferedVersion(offer), offer.version, this.state.channel, offer.releaseDate);
        this.set(available(this.state, offer.version, this.timestamp(), notes.releaseNotes, notes.omittedReleaseCount));
      } else throw new UpdateDiagnostic("updateFeedNoOffer");
    } finally {
      this.options.updater.allowDowngrade = prevAllowDowngrade;
      if (timer) clearTimeout(timer);
    }
  }
  async check(reason: "startup" | "poll" | "manual/ipc" = "manual/ipc"): Promise<{ checked: boolean; state: DesktopUpdateState }> {
    try { await this.ready; } catch { return { checked: false, state: this.state }; }
    if (!this.configured || this.disposed || this.state.channel === "dev" || this.action) return { checked: false, state: this.state };
    this.action = "check";
    this.options.log?.(`updates: checking for updates (${reason})`);
    this.set(checkStart(this.state, this.timestamp()));
    try { await this.checkFeed(); }
    catch (error) { this.set({ ...checkFailure(this.state, this.failureMessage(error, () => checkFailureMessage(describeUpdateErrorCause(error))), this.timestamp()), recoveryStatus: this.state.pendingUpdate ? "needs-network" : null }); }
    finally { this.action = null; }
    if (this.wantsAutomaticDownload()) await this.automaticDownload();
    return { checked: true, state: this.state };
  }
  async setChannel(channel: DesktopUpdateChannel): Promise<DesktopUpdateState> {
    await this.ready;
    if (this.action) throw new UpdateDiagnostic("updateChannelBusy", { action: this.action });
    if (this.state.channel === channel) return this.state;
    this.clearIdleInstallSchedule();
    await this.options.storage.writePendingUpdate(null);
    this.downloadedFile = undefined;
    // The install record on disk still names the version that did not install: a switch away and back must not
    // restart for it on its own, and the reason stays shown.
    const { notAppliedVersion, lastInstallFailure } = this.state;
    this.set({
      ...initialState(this.options.currentVersion, channel),
      installPolicy: this.state.installPolicy,
      ...this.options.runtimeInfo,
      ...(notAppliedVersion !== undefined ? { notAppliedVersion } : {}),
      ...(lastInstallFailure !== undefined ? { lastInstallFailure } : {}),
    });
    if (channel === "dev") { if (this.configured) this.detach(); return this.state; }
    if (!this.configured) { this.configure(); await this.ready; } else this.applyChannel(channel);
    this.action = "channel"; this.options.updater.allowDowngrade = true;
    try { this.options.log?.("updates: checking for updates (manual/ipc)"); this.set(checkStart(this.state, this.timestamp())); await this.checkFeed(); }
    catch (error) { this.set(checkFailure(this.state, this.failureMessage(error, () => checkFailureMessage(describeUpdateErrorCause(error))), this.timestamp())); }
    finally { this.options.updater.allowDowngrade = false; this.action = null; }
    if (this.wantsAutomaticDownload()) await this.automaticDownload();
    return this.state;
  }
  /**
   * An offered update downloads on its own (GOAT 1 autoDownload), except while installs are paused: GOAT 1 refuses
   * automatic downloads under a paused policy (v1 DesktopUpdates.ts:552-557 @ 916b5ccc1b2); the person can still
   * download by hand.
   */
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
    if (!this.configured || this.disposed || this.action || this.state.status !== "available" || !this.state.availableVersion || (retryOf && this.state !== retryOf)) return this.result(false);
    const version = this.state.availableVersion;
    if (!this.isVersionTransitionAllowed(version)) return this.result(false);
    this.action = "download";
    return this.downloadReserved(version);
  }
  private async downloadReserved(version: string, releaseAction = true): Promise<UpdateActionResult> {
    const attempt: { version: string; channel: DesktopUpdateChannel; received: boolean; file?: string } = { version, channel: this.state.channel, received: false }; this.activeDownload = attempt;
    this.set({ ...this.state, status: "downloading", downloadedVersion: null, downloadPercent: 0, message: null, errorContext: null, canRetry: false });
    try {
      const files = await this.options.updater.downloadUpdate();
      if (!attempt.received || !attempt.file || !files.includes(attempt.file)) throw new UpdateDiagnostic("updateConfirmFailed");
      const pending = { version, channel: this.state.channel, downloadedAt: this.timestamp() };
      await this.options.storage.writePendingUpdate(pending);
      this.downloadedFile = attempt.file;
      this.set({
        ...this.state,
        status: "downloaded",
        availableVersion: version,
        downloadedVersion: version,
        pendingUpdate: pending,
        recoveryStatus: null,
        downloadPercent: 100,
        message: null,
        errorContext: null,
        canRetry: true,
        pendingRestartReason: this.deferredVersion
          ? "running-work"
          : this.state.installPolicy === "paused"
            ? "paused"
            : this.state.pendingRestartReason,
      });
      return this.result(true, true);
    } catch (error) {
      this.set(downloadFailure(this.state, this.failureMessage(error, () => downloadFailureMessage(error))));
      return this.result(true);
    } finally {
      this.activeDownload = null;
      if (releaseAction) {
        this.action = null;
        if (this.deferredVersion) {
          if (this.options.runningWork.count() === 0) {
            void this.installWhenIdle();
          }
        } else if (
          this.state.status === "downloaded" &&
          this.state.installPolicy === "restart-when-idle"
        ) {
          this.scheduleRestartWhenIdle();
        }
      }
    }
  }
  async automaticDownload(): Promise<void> { await downloadWithNetworkRetry<DesktopUpdateState>((state) => this.downloadAutomatically(state), this.options.sleep); }
  /** Each automatic attempt, retries too, rechecks the policy as it starts (v1 DesktopUpdates.ts:552-557 @ 916b5ccc1b2). */
  private async downloadAutomatically(retryOf?: DesktopUpdateState): Promise<UpdateActionResult> {
    try { await this.ready; } catch { return this.result(false); }
    if (this.state.installPolicy === "paused") return this.result(false);
    return this.download(retryOf);
  }
  async install(): Promise<UpdateActionResult> {
    return this.performInstall({ interactive: true, deferOrigin: "explicit" });
  }
  private async performInstall({
    interactive,
    deferOrigin,
  }: {
    interactive: boolean;
    deferOrigin: "policy" | "explicit";
  }): Promise<UpdateActionResult> {
    try { await this.ready; } catch { return this.result(false); }
    if (!this.configured || this.disposed || this.action || this.state.status !== "downloaded" || !this.state.downloadedVersion) return this.result(false);
    if (!interactive && deferOrigin === "policy" && this.state.installPolicy !== "restart-when-idle") return this.result(false);
    // An install the app starts on its own never quits under a person using the computer
    // (docs/design/macos-first-run-update.md S2); the backend checks again right before its handoff.
    const automatic = !interactive && deferOrigin === "policy";
    if (automatic && this.isFailedInstallVersion(this.state.downloadedVersion)) {
      this.options.log?.("updates: not restarting on its own for " + this.state.downloadedVersion + ": its last install failed");
      return this.result(false);
    }
    if (automatic && !isPersonAway(this.options.presence)) {
      if (!this.waitingForAway) this.options.log?.("updates: the automatic restart waits until this computer has been idle for a while");
      this.waitingForAway = true;
      this.scheduleRestartWhenIdle(this.awayRecheckDelay());
      return this.result(false);
    }
    this.waitingForAway = false;
    const version = this.state.downloadedVersion;
    if (!this.isVersionTransitionAllowed(version)) return this.result(false);
    this.clearIdleInstallSchedule();
    this.set({ ...this.state, pendingRestartReason: null });
    this.action = "install";
    let deferCountAtRefresh = 0;
    try {
      const initialWork = await this.refreshRunningWorkCount();
      const initiallyIdle = initialWork === 0;
      if (!interactive && !initiallyIdle) {
        deferCountAtRefresh = this.options.runningWork.count();
        this.deferInstall(deferOrigin);
        return this.result(true);
      }
      const choice = initiallyIdle ? "now" : await this.options.askInstall();
      if (choice === "later") return this.result(true);
      if (choice === "when-work-finishes" && (await this.refreshRunningWorkCount()) > 0) {
        deferCountAtRefresh = this.options.runningWork.count();
        this.deferInstall(deferOrigin);
        return this.result(true);
      }
      let approvedWorkCount = initiallyIdle ? 0 : initialWork;
      const retained = this.state;
      try { await this.checkFeed(); }
      catch (error) {
        if (error instanceof UpdateCheckTimeout) {
          this.set({ ...retained, installPolicy: this.state.installPolicy, message: this.failureMessage(error, () => desktopText("updateRefreshFailed", { error: describeUpdateErrorCause(error) })), errorContext: "install", canRetry: true });
          return this.result(true);
        }
        this.set({ ...retained, installPolicy: this.state.installPolicy });
      }
      let target = this.state.availableVersion;
      if (!target || compareSemverVersions(target, version) <= 0) {
        this.set({ ...retained, installPolicy: this.state.installPolicy }); target = version;
      }
      const missing = this.downloadedFile === undefined || !(await this.options.storage.downloadedFileExists(this.downloadedFile));
      if (target !== version || missing) {
        this.set({ ...this.state, status: "available", availableVersion: target, downloadedVersion: null, downloadPercent: null });
        const downloaded = await this.downloadReserved(target, false);
        if (!downloaded.completed) return downloaded;
        this.action = "install";
      }
      if (!this.downloadedFile || !(await this.options.storage.downloadedFileExists(this.downloadedFile))) {
        this.set({ ...this.state, message: desktopText("updateConfirmFailed"), errorContext: "install", canRetry: true });
        return this.result(true);
      }
      const postDownloadWork = await this.refreshRunningWorkCount();
      if (postDownloadWork > approvedWorkCount) {
        const countAtRefresh = this.options.runningWork.count();
        if (!interactive) {
          deferCountAtRefresh = countAtRefresh;
          this.deferInstall(deferOrigin);
          return this.result(true);
        }
        const next = await this.options.askInstall();
        if (next !== "now") {
          if (next === "when-work-finishes") {
            deferCountAtRefresh = countAtRefresh;
            this.deferInstall(deferOrigin);
          }
          return this.result(true);
        }
        approvedWorkCount = postDownloadWork;
      }
      if (this.disposed || (!interactive && deferOrigin === "policy" && this.state.installPolicy !== "restart-when-idle")) {
        return this.result(true);
      }
      await this.options.storage.writeInstallRecord(target);
      this.clearLastInstallFailure();
      const finalWork = await this.refreshRunningWorkCount();
      if (finalWork > approvedWorkCount) {
        const countAtRefresh = this.options.runningWork.count();
        if (!interactive) {
          await this.options.storage.removeInstallRecord();
          deferCountAtRefresh = countAtRefresh;
          this.deferInstall(deferOrigin);
          return this.result(true);
        }
        const next = await this.options.askInstall();
        if (next !== "now") {
          await this.options.storage.removeInstallRecord();
          if (next === "when-work-finishes") {
            deferCountAtRefresh = countAtRefresh;
            this.deferInstall(deferOrigin);
          }
          return this.result(true);
        }
      }
      if (this.disposed || (!interactive && deferOrigin === "policy" && this.state.installPolicy !== "restart-when-idle")) {
        await this.options.storage.removeInstallRecord();
        return this.result(true);
      }
      if (await this.hasBundleSwap(this.downloadedFile)) {
        await this.options.storage.removeInstallRecord();
        this.downloadedFile = undefined;
        this.set({
          ...this.state,
          status: "available",
          downloadedVersion: null,
          message: desktopText("updateArtifactSwap"),
          errorContext: "install",
          canRetry: true,
        });
        return this.result(true);
      }
      const outcome = await this.options.updater.quitAndInstall(automatic ? { automatic: true } : undefined);
      if (outcome === "deferred") {
        // The person came back while the update was staged: nothing quit, so try again later.
        await this.options.storage.removeInstallRecord();
        this.scheduleRestartWhenIdle(this.awayRecheckDelay());
        return this.result(true);
      }
      return this.result(true, true);
    } catch (error) {
      try { await this.options.storage.removeInstallRecord(); } catch (cleanupError) { this.set({ ...this.state, message: this.failureMessage(cleanupError, () => describeUpdateErrorCause(cleanupError)), errorContext: "install", canRetry: true }); return this.result(true); }
      this.set({ ...this.state, status: "downloaded", message: this.failureMessage(error, () => installFailureMessage(error, describeUpdateErrorCause(error))), errorContext: "install", canRetry: true });
      return this.result(true);
    } finally {
      this.action = null;
      if (this.deferredVersion && deferCountAtRefresh > 0 && this.options.runningWork.count() === 0) {
        void this.installWhenIdle();
      }
    }
  }
  private deferInstall(origin: "policy" | "explicit"): void {
    if (origin === "policy" && this.state.installPolicy !== "restart-when-idle") {
      return;
    }
    if (this.idleInstallTimer !== undefined) {
      clearTimeout(this.idleInstallTimer);
      this.idleInstallTimer = undefined;
    }
    this.deferredVersion = this.state.downloadedVersion;
    if (!this.deferredVersion) {
      this.deferredOrigin = null;
      return;
    }
    this.deferredOrigin = origin;
    this.set({ ...this.state, pendingRestartReason: "running-work" });
    this.stopWork?.();
    this.stopWork = this.options.runningWork.subscribe(() => { void this.installWhenIdle(); });
  }
  private async installWhenIdle(): Promise<void> {
    const version = this.deferredVersion;
    const origin = this.deferredOrigin;
    if (
      !version ||
      !origin ||
      this.action ||
      this.disposed ||
      (origin === "policy" && this.state.installPolicy !== "restart-when-idle") ||
      this.options.runningWork.count() !== 0 ||
      !this.state.downloadedVersion
    ) {
      return;
    }
    this.deferredVersion = null;
    this.deferredOrigin = null;
    this.stopWork?.();
    this.stopWork = undefined;
    this.set({ ...this.state, pendingRestartReason: null });
    await this.performInstall({ interactive: false, deferOrigin: origin });
  }
}
