// Ownership proof before the app replaces a running goat2-host (owner rule 2026-11-29, R-L slice 1b):
// the app signals a host it did not start in this run only when the host is proven to be one this
// app started (its id is kept per data dir), and only while no run is in flight. No Electron imports (node --test).
//
// "Keep running in the background" (POST /lifecycle/detach) changes only the owner in host.json, to "service". The app's
// id stays there, in /health and in the owner log, so the host is still proven to be this app's (#7655). A host started
// with owner "service" (an installed service, goat2-host serve, goat2 host restart) records no app id (config.rs) and is refused.
//
// Lifted from GOAT v1 @ 916b5ccc1b2, not a new heuristic:
// - the owner generation log: apps/server/src/serverOwnerLockFile.ts:17-86 (every acquisition of the
//   ownership lock records its owner; the last generation names the holder) and owner tags
//   apps/server/src/serverOwnerLock.ts:57-94 (here "app:<ownerId>", "app", "service");
// - the runtime record fields: apps/server/src/serverRuntimeState.ts:14-30 (instanceId, pid, ownerId,
//   startedAt), here host.json's instance, pid, ownerId, startedAtMs, dataDir;
// - the listener check: apps/desktop/src/backend/DesktopHeadlessServer.ts:187-206 (the listener must
//   report the record's own instance before anything is sent to it) and sameDirectory :117-132.
import { execFile } from "node:child_process";
import { readFileSync, realpathSync } from "node:fs";
import { join, resolve } from "node:path";

import { healthOf, processAlive, readHostRecordState, type HostRecord } from "./hostAttach.ts";

/**
 * `ps -o lstart= -o comm=` of a live process: its start time and executable, as goat2-host records
 * its own group leader in host.json (server.rs process_identity). Null when it cannot be read.
 * Both sides run ps with LC_ALL=C and TZ=UTC: lstart follows the locale and time zone, which differ
 * between the host (the login shell's) and an app opened from Finder (none). Async: never blocks
 * Electron's main process.
 */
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

/** One line of <dataDir>/server-owner.log (crates/goat2-host/src/server.rs OwnerGeneration). */
export interface OwnerGeneration {
  readonly generation: number;
  readonly owner: string;
  readonly instance: string;
  readonly pid: number;
  readonly started_at_ms: number;
}

/** The newest readable line of the owner log, or null. */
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
      // Not a line (or a torn one): look further back.
    }
  }
  return null;
}

/** Whether two paths name one directory (v1 sameDirectory; symlinks resolved when possible). */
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

/** A host record whose process group was proven to be its own leader's (pgid === pid). */
export type ProvenHostRecord = HostRecord & { readonly pgid: number };

export type ReplaceProof =
  /** This app started it, it answers as that start, and no run is in flight. */
  | { readonly kind: "proven"; readonly record: ProvenHostRecord }
  /** Proven ours, but work is running: replace only after it finishes. */
  | { readonly kind: "busy"; readonly record: ProvenHostRecord; readonly busyThreads: number }
  /** Not provably ours: never signalled. `reason` says why, for the person. transient: a probe did not answer (a loaded
   * machine), so a later look may still prove it. */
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
  // The recorded process itself, by pid and identity (start time + executable), so a reused pid or a
  // listener replaying a dead host's /health is never taken for it.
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
