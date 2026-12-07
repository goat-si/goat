// Adapted test feed from apps/desktop/src/updates/updatesTestHarness.ts @ 916b5ccc1b2.
import type { QuitAndInstallOutcome, QuitAndInstallRequest, UpdaterEvent, UpdaterListener, UpdaterPort } from "./UpdaterPort.ts";
export class FakeUpdateFeed implements UpdaterPort {
  channel = "latest";
  allowPrerelease = false;
  allowDowngrade = false;
  autoDownload = true;
  autoInstallOnAppQuit = true;
  readonly calls: string[] = [];
  readonly listeners = new Map<UpdaterEvent, Set<UpdaterListener>>();
  check: () => Promise<unknown> = async () => undefined;
  download: () => Promise<unknown> = async () => undefined;
  install: () => QuitAndInstallOutcome | Promise<QuitAndInstallOutcome> = () => {};
  readonly installRequests: Array<QuitAndInstallRequest | undefined> = [];
  async checkForUpdates() { this.calls.push("check"); return this.check(); }
  async downloadUpdate(): Promise<readonly string[]> {
    this.calls.push("download");
    let file: string | undefined;
    const capture: UpdaterListener = (raw) => {
      if (raw && typeof raw === "object" && typeof (raw as { downloadedFile?: unknown }).downloadedFile === "string") file = (raw as { downloadedFile: string }).downloadedFile;
    };
    this.on("update-downloaded", capture);
    try { const result = await this.download(); return Array.isArray(result) ? result : file ? [file] : []; }
    finally { this.off("update-downloaded", capture); }
  }
  async quitAndInstall(request?: QuitAndInstallRequest) { this.calls.push("install"); this.installRequests.push(request); return this.install(); }
  on(event: UpdaterEvent, listener: UpdaterListener) {
    this.calls.push(`on:${event}`);
    const set = this.listeners.get(event) ?? new Set(); set.add(listener); this.listeners.set(event, set);
  }
  off(event: UpdaterEvent, listener: UpdaterListener) { this.calls.push(`off:${event}`); this.listeners.get(event)?.delete(listener); }
  emit(event: UpdaterEvent, ...args: unknown[]) { for (const listener of this.listeners.get(event) ?? []) listener(...args); }
}
