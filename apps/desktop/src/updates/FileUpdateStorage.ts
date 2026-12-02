import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { mkdir, readFile, rename, rm, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { DesktopUpdateChannel } from "./updateChannels.ts";
import type { DesktopUpdateState } from "./updateMachine.ts";
import { makeUpdateInstallRecord, type InstallRecordPort } from "./updateInstallRecord.ts";
import type { PendingUpdate, UpdateStoragePort } from "./UpdateStoragePort.ts";

export type DesktopUpdateInstallPolicy = DesktopUpdateState["installPolicy"];

export const PENDING_DESKTOP_UPDATE_FILE = "pending-desktop-update.json";
export const DESKTOP_UPDATE_CHANNEL_FILE = "desktop-update-channel.json";
export const DESKTOP_UPDATE_INSTALL_POLICY_FILE = "desktop-update-install-policy.json";

const VALID_CHANNELS: ReadonlySet<string> = new Set(["latest", "nightly", "dev"]);
const VALID_INSTALL_POLICIES: ReadonlySet<string> = new Set([
  "restart-when-idle",
  "install-on-quit",
  "paused",
]);

export function isDesktopUpdateChannel(value: unknown): value is DesktopUpdateChannel {
  return typeof value === "string" && VALID_CHANNELS.has(value);
}

export function isDesktopUpdateInstallPolicy(value: unknown): value is DesktopUpdateInstallPolicy {
  return typeof value === "string" && VALID_INSTALL_POLICIES.has(value);
}

function isNonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

function parsePendingUpdate(raw: unknown): PendingUpdate | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  const candidate = raw as Record<string, unknown>;
  const version = candidate["version"];
  const channel = candidate["channel"];
  const downloadedAt = candidate["downloadedAt"];
  if (!isNonEmptyString(version) || !isDesktopUpdateChannel(channel) || !isNonEmptyString(downloadedAt)) {
    return null;
  }
  return { version, channel, downloadedAt };
}

function getErrnoCode(error: unknown): string | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const code = (error as NodeJS.ErrnoException).code;
  return typeof code === "string" ? code : undefined;
}

async function writeFileAtomically(directory: string, filename: string, content: string): Promise<void> {
  await mkdir(directory, { recursive: true });
  const targetPath = join(directory, filename);
  const tempPath = join(directory, `.${filename}.${process.pid}.${randomUUID()}.tmp`);
  try {
    await writeFile(tempPath, content, { encoding: "utf8", mode: 0o600 });
    await rename(tempPath, targetPath);
  } catch (error) {
    await rm(tempPath, { force: true }).catch(() => undefined);
    throw error;
  }
}

export class FileUpdateStorage implements UpdateStoragePort {
  private readonly directory: string;
  private readonly pendingPath: string;
  private readonly channelPath: string;
  private readonly installPolicyPath: string;
  private readonly installRecord: InstallRecordPort;

  constructor(directory: string, appVersion: string) {
    this.directory = directory;
    this.pendingPath = join(directory, PENDING_DESKTOP_UPDATE_FILE);
    this.channelPath = join(directory, DESKTOP_UPDATE_CHANNEL_FILE);
    this.installPolicyPath = join(directory, DESKTOP_UPDATE_INSTALL_POLICY_FILE);
    this.installRecord = makeUpdateInstallRecord(directory, appVersion);
  }

  async readPendingUpdate(): Promise<PendingUpdate | null> {
    let text: string;
    try {
      text = await readFile(this.pendingPath, "utf8");
    } catch (error) {
      if (getErrnoCode(error) === "ENOENT") return null;
      throw error;
    }

    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch (error) {
      if (error instanceof SyntaxError) {
        await rm(this.pendingPath, { force: true });
        return null;
      }
      throw error;
    }

    const validated = parsePendingUpdate(parsed);
    if (validated === null) {
      await rm(this.pendingPath, { force: true });
      return null;
    }
    return validated;
  }

  async writePendingUpdate(record: PendingUpdate | null): Promise<void> {
    if (record === null) {
      await rm(this.pendingPath, { force: true });
      return;
    }
    const validated = parsePendingUpdate(record);
    if (validated === null) {
      throw new Error("Invalid pending desktop update record.");
    }
    await writeFileAtomically(this.directory, PENDING_DESKTOP_UPDATE_FILE, `${JSON.stringify(validated)}\n`);
  }

  async downloadedFileExists(filePath: string): Promise<boolean> {
    if (typeof filePath !== "string" || filePath.trim().length === 0) return false;
    try {
      const info = await stat(filePath);
      return info.isFile();
    } catch (error) {
      const code = getErrnoCode(error);
      if (code === "ENOENT" || code === "ENOTDIR" || code === "ENAMETOOLONG" || code === "ELOOP") {
        return false;
      }
      throw error;
    }
  }

  async readNotAppliedInstallVersion(): Promise<string | null> {
    return this.installRecord.readNotAppliedInstallVersion();
  }

  async writeInstallRecord(targetVersion: string): Promise<void> {
    await mkdir(this.directory, { recursive: true });
    await this.installRecord.writeInstallRecord(targetVersion);
  }

  async removeInstallRecord(): Promise<void> {
    await this.installRecord.removeInstallRecord();
  }

  async readSavedChannel(): Promise<DesktopUpdateChannel | null> {
    let text: string;
    try {
      text = await readFile(this.channelPath, "utf8");
    } catch (error) {
      if (getErrnoCode(error) === "ENOENT") return null;
      throw error;
    }

    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch (error) {
      if (error instanceof SyntaxError) {
        await rm(this.channelPath, { force: true });
        return null;
      }
      throw error;
    }

    if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
      const channel = (parsed as Record<string, unknown>)["channel"];
      if (isDesktopUpdateChannel(channel)) return channel;
    }
    await rm(this.channelPath, { force: true });
    return null;
  }

  async writeSavedChannel(channel: DesktopUpdateChannel): Promise<void> {
    if (!isDesktopUpdateChannel(channel)) {
      throw new Error(`Invalid desktop update channel: ${String(channel)}`);
    }
    await writeFileAtomically(this.directory, DESKTOP_UPDATE_CHANNEL_FILE, `${JSON.stringify({ channel })}\n`);
  }

  async readSavedInstallPolicy(): Promise<DesktopUpdateInstallPolicy | null> {
    let text: string;
    try {
      text = await readFile(this.installPolicyPath, "utf8");
    } catch (error) {
      if (getErrnoCode(error) === "ENOENT") return null;
      throw error;
    }

    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch (error) {
      if (error instanceof SyntaxError) {
        await rm(this.installPolicyPath, { force: true });
        return null;
      }
      throw error;
    }

    if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
      const installPolicy = (parsed as Record<string, unknown>)["installPolicy"];
      if (isDesktopUpdateInstallPolicy(installPolicy)) return installPolicy;
    }
    await rm(this.installPolicyPath, { force: true });
    return null;
  }

  async writeSavedInstallPolicy(installPolicy: DesktopUpdateInstallPolicy): Promise<void> {
    if (!isDesktopUpdateInstallPolicy(installPolicy)) {
      throw new Error(`Invalid desktop update install policy: ${String(installPolicy)}`);
    }
    await writeFileAtomically(
      this.directory,
      DESKTOP_UPDATE_INSTALL_POLICY_FILE,
      `${JSON.stringify({ installPolicy })}\n`,
    );
  }
}

export function readSavedChannelSync(directory: string): DesktopUpdateChannel | null {
  try {
    const parsed: unknown = JSON.parse(readFileSync(join(directory, DESKTOP_UPDATE_CHANNEL_FILE), "utf8"));
    if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
      const channel = (parsed as Record<string, unknown>)["channel"];
      if (isDesktopUpdateChannel(channel)) return channel;
    }
    return null;
  } catch {
    return null;
  }
}

export function readSavedInstallPolicySync(directory: string): DesktopUpdateInstallPolicy | null {
  try {
    const parsed: unknown = JSON.parse(
      readFileSync(join(directory, DESKTOP_UPDATE_INSTALL_POLICY_FILE), "utf8"),
    );
    if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
      const installPolicy = (parsed as Record<string, unknown>)["installPolicy"];
      if (isDesktopUpdateInstallPolicy(installPolicy)) return installPolicy;
    }
    return null;
  } catch {
    return null;
  }
}

export function createFileUpdateStorage(directory: string, appVersion: string): FileUpdateStorage {
  return new FileUpdateStorage(directory, appVersion);
}
