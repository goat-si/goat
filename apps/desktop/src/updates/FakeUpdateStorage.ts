// Adapted from apps/desktop/src/updates/updatesTestHarness.ts @ 916b5ccc1b2.
import type { DesktopUpdateReleaseNote } from "./releaseNotes.ts";
import type { ConfirmUpdateWorkspaceResult } from "./updateMachine.ts";
import type { PendingUpdate, UpdateStoragePort } from "./UpdateStoragePort.ts";
import type { WindowsInstallResult } from "./windowsUpdateInstaller.ts";

export class FakeUpdateStorage implements UpdateStoragePort {
  pending: PendingUpdate | null = null;
  notApplied: string | null = null;
  installerFailure: WindowsInstallResult | null = null;
  installTarget: string | null = null;
  installReleaseNotes: readonly DesktopUpdateReleaseNote[] = [];
  files = new Set<string>(["/update.zip"]);
  async readPendingUpdate() { return this.pending; }
  async writePendingUpdate(record: PendingUpdate | null) { this.pending = record; }
  async downloadedFileExists(path: string) { return this.files.has(path); }
  async readNotAppliedInstallVersion() { return this.notApplied; }
  async readInstallerFailure() { return this.installerFailure; }
  async writeInstallRecord(targetVersion: string, releaseNotes?: readonly DesktopUpdateReleaseNote[]) {
    this.installTarget = targetVersion;
    this.installReleaseNotes = releaseNotes ?? [];
  }
  async removeInstallRecord() { this.installTarget = null; this.installReleaseNotes = []; }
  async confirmWorkspaceMounted(): Promise<ConfirmUpdateWorkspaceResult> { return { confirmed: false }; }
}
