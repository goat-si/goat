// One goat2-host per machine and data dir (PRD /lifecycle, docs/DECISIONS.md 2026-11-29): before
// the app starts a host it looks at <dataDir>/host.json and attaches to the server named there if
// that server is alive and answers as itself. No Electron imports, so it runs under node --test.
//
// Adapted from GOAT v1 @ 916b5ccc1b2: the lookup shape of packages/ssh/src/appServer.ts:80-99
// (read the runtime record's pid and port, `kill -0` the pid, probe the loopback port), and the
// rule of apps/desktop/src/backend/DesktopHeadlessServer.ts:22-32 that only "the listener that
// reports the runtime record's own server start" is used, here the `instance` and pid in /health.
// Not repeated from v1: the Windows skip of that lookup (appServer.ts:71-75). Liveness is
// process.kill(pid, 0) plus an HTTP probe, both available on every platform.
import { readFileSync } from "node:fs";
import { join } from "node:path";

export type HostOwner = "app" | "service";

/** <dataDir>/host.json as goat2-host writes it (crates/goat2-host/src/server.rs HostJson). */
export interface HostRecord {
  readonly pid: number;
  /** The host's own process group; null when none was recorded (Windows writes 0). */
  readonly pgid: number | null;
  readonly port: number;
  readonly generation: number;
  readonly token: string | null;
  readonly instance: string;
  /** Only an explicit owner counts; a missing or unknown one is null (never treated as "app"). */
  readonly owner: HostOwner | null;
  readonly version: string;
  /** `ps -o lstart= -o comm=` of the host's group leader when it started (unix). */
  readonly identity: string | null;
  /** Written by a goat2-host from before instance/owner/version (cannot prove which server answers). */
  readonly legacy: boolean;
}

export function parseHostRecord(text: string): HostRecord | null {
  let value: Record<string, unknown>;
  try {
    value = JSON.parse(text) as Record<string, unknown>;
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null) return null;
  const int = (v: unknown) => (typeof v === "number" && Number.isSafeInteger(v) ? v : null);
  const pid = int(value.pid);
  const port = int(value.port);
  const generation = int(value.generation);
  if (pid === null || pid <= 0 || port === null || port < 1 || port > 65_535 || generation === null) return null;
  // A record without an instance is from an older goat2-host: it cannot prove which server
  // answers, so it is never attached (probeHost reports it as "legacy").
  const legacy = typeof value.instance !== "string" || value.instance === "";
  const pgid = int(value.pgid);
  return {
    pid,
    pgid: pgid !== null && pgid > 1 ? pgid : null,
    port,
    generation,
    token: typeof value.token === "string" && value.token !== "" ? value.token : null,
    instance: legacy ? "" : (value.instance as string),
    owner: !legacy && (value.owner === "app" || value.owner === "service") ? value.owner : null,
    version: typeof value.version === "string" ? value.version : "",
    identity: typeof value.identity === "string" && value.identity !== "" ? value.identity : null,
    legacy,
  };
}

export function hostRecordPath(dataDir: string): string {
  return join(dataDir, "host.json");
}

export function readHostRecord(dataDir: string): HostRecord | null {
  try {
    return parseHostRecord(readFileSync(hostRecordPath(dataDir), "utf8"));
  } catch {
    return null;
  }
}

/** True while the process exists (EPERM: it exists but belongs to someone else). */
export function processAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

/**
 * Whether 127.0.0.1:<port>/health is answered by exactly this record's server (same pid and
 * instance). Anything else on the port (a stray server, another data dir's host, GOAT v1) is not
 * it: talking to it would mean the wrong threads or a 401 for our token.
 */
export async function answersAs(record: HostRecord, timeoutMs = 2_000): Promise<boolean> {
  return (await healthOf(record, timeoutMs)) !== null;
}

/** The /health body when it is exactly this record's server (same pid and instance), else null. */
export async function healthOf(record: HostRecord, timeoutMs = 2_000): Promise<Record<string, unknown> | null> {
  if (record.legacy) return null;
  try {
    const response = await fetch(`http://127.0.0.1:${record.port}/health`, {
      redirect: "manual",
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (response.status !== 200) {
      await response.body?.cancel();
      return null;
    }
    const body = (await response.json()) as Record<string, unknown>;
    return body.instance === record.instance && body.pid === record.pid ? body : null;
  } catch {
    return null;
  }
}

export type HostProbe =
  /** No readable host.json: nothing runs for this data dir. */
  | { readonly kind: "none" }
  /** host.json names a process that is gone. */
  | { readonly kind: "dead"; readonly record: HostRecord }
  /** The process lives but its port does not answer as it (starting, hung, or the pid was reused). */
  | { readonly kind: "silent"; readonly record: HostRecord }
  /** An older goat2-host's record whose process is alive: never attached, replaced only if proven. */
  | { readonly kind: "legacy"; readonly record: HostRecord }
  /** Alive and answering as itself: attach. */
  | { readonly kind: "live"; readonly record: HostRecord };

export async function probeHost(
  dataDir: string,
  options: { readonly timeoutMs?: number; readonly isAlive?: (pid: number) => boolean } = {},
): Promise<HostProbe> {
  const record = readHostRecord(dataDir);
  if (record === null) return { kind: "none" };
  if (!(options.isAlive ?? processAlive)(record.pid)) return { kind: "dead", record };
  if (record.legacy) return { kind: "legacy", record };
  return (await answersAs(record, options.timeoutMs)) ? { kind: "live", record } : { kind: "silent", record };
}

/**
 * Whether this record's process may be ended by the app: a current record with an explicit
 * `owner: "app"`, whose group is the host's own (pgid = pid: goat2-host calls setpgid(0, 0)),
 * answering /health as itself with `owner: "app"`. An older (legacy) record never proves it: a
 * goat2-host from before instance/owner may have been started by hand, so it is never signalled.
 */
export async function provenHost(record: HostRecord): Promise<boolean> {
  if (record.legacy || record.owner !== "app" || record.pgid !== record.pid) return false;
  // The running server must say so too: an explicit "app" owner in /health (a detached or
  // service host answers "service").
  const health = await healthOf(record);
  return health !== null && health.owner === "app";
}
