// Adapted from apps/desktop/src/updates/updateTransfer.ts:55-145 @ 916b5ccc1b2.
import type { DesktopUpdateChannel } from "./updateChannels.ts";
import type { InstallRecordPort } from "./updateInstallRecord.ts";
export interface PendingUpdate { readonly version: string; readonly channel: DesktopUpdateChannel; readonly downloadedAt: string }
export interface UpdateStoragePort extends InstallRecordPort {
  readPendingUpdate(): Promise<PendingUpdate | null>;
  writePendingUpdate(record: PendingUpdate | null): Promise<void>;
  downloadedFileExists(path: string): Promise<boolean>;
}
