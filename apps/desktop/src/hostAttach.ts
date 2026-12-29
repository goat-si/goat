import { readFileSync } from "node:fs";
import { join } from "node:path";

export type HostOwner = "app" | "service";

export interface HostRecord {
  readonly pid: number;
  readonly pgid: number | null;
  readonly port: number;
  readonly generation: number;
  readonly token: string | null;
  readonly instance: string;
  readonly owner: HostOwner | null;
  readonly version: string;
  readonly identity: string | null;
  readonly legacy: boolean;
  readonly ownerId: string | null;
  readonly startedAtMs: number | null;
  readonly dataDir: string | null;
  // Secret relay credential for this server start, like token.
  readonly screenRelayCredential: string | null;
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
  // Legacy records lack instance and cannot prove server identity; never attach.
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
    ownerId: typeof value.ownerId === "string" && value.ownerId !== "" ? value.ownerId : null,
    startedAtMs: int(value.startedAtMs),
    dataDir: typeof value.dataDir === "string" && value.dataDir !== "" ? value.dataDir : null,
    screenRelayCredential:
      typeof value.screenRelayCredential === "string" && /^[A-Za-z0-9_-]{43}$/u.test(value.screenRelayCredential) ? value.screenRelayCredential : null,
  };
}

export function hostRecordPath(dataDir: string): string {
  return join(dataDir, "host.json");
}

// "unreadable" covers I/O or parse errors during atomic writes and never proves absence.
export type HostRecordRead =
  | { readonly kind: "missing" }
  | { readonly kind: "unreadable"; readonly error: string }
  | { readonly kind: "record"; readonly record: HostRecord };

export function readHostRecordState(dataDir: string): HostRecordRead {
  let text: string;
  try {
    text = readFileSync(hostRecordPath(dataDir), "utf8");
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "ENOENT"
      ? { kind: "missing" }
      : { kind: "unreadable", error: String(error) };
  }
  const record = parseHostRecord(text);
  return record === null ? { kind: "unreadable", error: "host.json does not parse" } : { kind: "record", record };
}

export function readHostRecord(dataDir: string): HostRecord | null {
  const read = readHostRecordState(dataDir);
  return read.kind === "record" ? read.record : null;
}

// EPERM means the process exists under another user.
export function processAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

export async function answersAs(record: HostRecord, timeoutMs = 2_000): Promise<boolean> {
  return (await healthOf(record, timeoutMs)) !== null;
}

// Returns /health body only when pid and instance match this exact server start.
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
  | { readonly kind: "none" }
  | { readonly kind: "dead"; readonly record: HostRecord }
  | { readonly kind: "silent"; readonly record: HostRecord }
  | { readonly kind: "legacy"; readonly record: HostRecord }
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
