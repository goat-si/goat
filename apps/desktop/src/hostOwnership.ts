// Ownership proof before replacing an attached goat2-host; detached hosts keep ownerId, service-started hosts have none.
import { execFile } from "node:child_process";
import { readFileSync, realpathSync } from "node:fs";
import { join, resolve } from "node:path";

import { healthOf, processAlive, readHostRecordState, type HostRecord } from "./hostAttach.ts";

// Uses LC_ALL=C and TZ=UTC so ps lstart matches goat2-host regardless of Finder vs login-shell locale.
export function processIdentity(pid: number): Promise<string | null> {
  return new Promise((resolveIdentity) => {
    execFile(
      "ps",
      ["-o", "lstart=", "-o", "comm=", "-p", String(pid)],
      { encoding: "utf8", timeout: 2_000, windowsHide: true, env: { ...process.env, LC_ALL: "C", TZ: "UTC" } },
      (error, stdout) => {
        const line = error ? "" : stdout.trim();
        resolveIdentity(line === "" ? null : line);
      },
    );
  });
}

export interface OwnerGeneration {
  readonly generation: number;
  readonly owner: string;
  readonly instance: string;
  readonly pid: number;
  readonly started_at_ms: number;
}

export function lastOwnerGeneration(dataDir: string): OwnerGeneration | null {
  let text: string;
  try {
    text = readFileSync(join(dataDir, "server-owner.log"), "utf8");
  } catch {
    return null;
  }
  const lines = text.split("\n");
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    try {
      const line = lines[i];
      if (line === undefined) continue;
      const value = JSON.parse(line) as Record<string, unknown>;
      if (
        typeof value.generation === "number" &&
        typeof value.owner === "string" &&
        typeof value.instance === "string" &&
        typeof value.pid === "number" &&
        typeof value.started_at_ms === "number"
      ) {
        return value as unknown as OwnerGeneration;
      }
    } catch {
    }
  }
  return null;
}

export function sameDirectory(a: string, b: string, platform: NodeJS.Platform = process.platform): boolean {
  const real = (p: string) => {
    try {
      return realpathSync(p);
    } catch {
      return resolve(p);
    }
  };
  if (platform !== "win32") return real(a) === real(b);
  const key = (p: string) => real(p).replace(/[\\/]+/gu, "\\").replace(/\\$/u, "").toLowerCase();
  return key(a) === key(b);
}

export type ProvenHostRecord = HostRecord & { readonly pgid: number };

export type ReplaceProof =
  | { readonly kind: "proven"; readonly record: ProvenHostRecord }
  | { readonly kind: "busy"; readonly record: ProvenHostRecord; readonly busyThreads: number }
  | { readonly kind: "refused"; readonly reason: string; readonly transient?: true };

export async function proveReplaceable(options: {
  readonly dataDir: string;
  readonly ownerId: string;
  readonly platform?: NodeJS.Platform;
  readonly timeoutMs?: number;
}): Promise<ReplaceProof> {
  const { dataDir, ownerId } = options;
  const platform = options.platform ?? process.platform;
  const timeoutMs = options.timeoutMs ?? 2_000;
  const refused = (reason: string): ReplaceProof => ({ kind: "refused", reason });
  const unanswered = (reason: string): ReplaceProof => ({ kind: "refused", reason, transient: true });
  const read = readHostRecordState(dataDir);
  if (read.kind !== "record") return unanswered("its host.json cannot be read, so nothing proves who started it.");
  const record = read.record;
  if (record.owner === "service" && record.ownerId === null) return refused("it runs on its own as this machine's background host.");
  if (record.legacy || record.ownerId === null || record.startedAtMs === null) {
    return refused("it was started without an app owner record (by hand, or by an earlier GOAT 2 build).");
  }
  if (record.owner === null) return refused("it runs on its own as this machine's background host.");
  if (record.ownerId !== ownerId) return refused("another GOAT 2 app started it.");
  if (record.token === null) return refused("its host.json gives no token.");
  if (platform === "win32" || record.pgid === null || record.pgid !== record.pid) {
    return refused("its process group cannot be proven on this platform.");
  }
  const proven: ProvenHostRecord = { ...record, pgid: record.pgid };
  // Verify pid identity (start time + comm) so a reused pid cannot spoof a dead host.
  const identity = processAlive(record.pid) && record.identity !== null ? await processIdentity(record.pid) : undefined;
  if (identity !== record.identity) {
    return (identity === null ? unanswered : refused)("the process its host.json names is not running as recorded.");
  }
  const last = lastOwnerGeneration(dataDir);
  if (
    last === null ||
    last.owner !== `app:${ownerId}` ||
    last.instance !== record.instance ||
    last.generation !== record.generation ||
    last.pid !== record.pid ||
    last.started_at_ms !== record.startedAtMs
  ) {
    return refused("the data dir's owner log names another server start.");
  }
  const health = await healthOf(record, timeoutMs);
  if (
    health === null ||
    health.version !== record.version ||
    health.ownerId !== ownerId ||
    health.owner !== record.owner ||
    health.pgid !== record.pgid ||
    health.startedAtMs !== record.startedAtMs ||
    typeof health.dataDir !== "string" ||
    !sameDirectory(health.dataDir, dataDir, platform)
  ) {
    return (health === null ? unanswered : refused)("the server on its port does not report the start its records name.");
  }
  const { readBusyThreads } = await import("./hostLifecycleClient.ts");
  const work = await readBusyThreads(record.port, record.token, timeoutMs);
  if (!work) return unanswered("it did not say whether work is running.");
  if (work.busyThreads > 0) return { kind: "busy", record: proven, busyThreads: work.busyThreads };
  return { kind: "proven", record: proven };
}
