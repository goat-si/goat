// A signed and verified staging directory is supplied by the updater. Electron's filesystem
// reads build-info.json inside app.asar; unopened platform installers have no such directory.
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { healthOf, readHostRecord } from "../hostAttach.ts";
import { canReplaceHost, hostReleaseChannel } from "../hostReleaseOrder.ts";

export interface UpdateHostIdentity {
  readonly pid: number;
  readonly instance: string;
}

export async function compatibleHostForStagedApp(input: {
  readonly stagedPath: string;
  readonly platform: NodeJS.Platform;
  readonly dataDir: string;
  readonly expectedPid: number;
  readonly targetVersion: string;
}): Promise<UpdateHostIdentity | null> {
  if (input.platform !== "darwin" && input.platform !== "linux") return null;
  const record = readHostRecord(input.dataDir);
  if (!record || record.pid !== input.expectedPid || record.legacy || !record.token) return null;
  const target = `goat2-v${input.targetVersion}`;
  const channel = hostReleaseChannel(target);
  if (!channel || !canReplaceHost(record.version, target)) return null;
  const resources = input.platform === "darwin" ? "Contents/Resources" : "resources";
  try {
    const file = join(input.stagedPath, resources, "app.asar", "build-info.json");
    const info = JSON.parse(await readFile(file, "utf8"));
    if (info.hostVersion !== target || info.channel !== channel ||
        typeof info.desktopHostCompatibility !== "string" || !info.desktopHostCompatibility.trim()) return null;
    const health = await healthOf(record);
    return health?.version === record.version && health.desktopHostCompatibility === info.desktopHostCompatibility
      ? { pid: record.pid, instance: record.instance } : null;
  } catch {
    return null;
  }
}
