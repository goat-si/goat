import { randomUUID } from "node:crypto";
import { chmod, link, lstat, mkdir, open, rm } from "node:fs/promises";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { normalizeUpdateChannelName } from "./updateIntegrity.ts";

export const DESKTOP_UPDATE_FEED_SERIAL_FILE = "desktop-update-feed-serial.sqlite";
const LOCK_WAIT_MS = 2_000;
const LOCK_RETRY_MS = 15;
const SQLITE_BUSY = 5;
const SQLITE_LOCKED = 6;

const INIT_SCHEMA_SQL = [
  "PRAGMA journal_mode = DELETE;",
  "CREATE TABLE feed_serials (",
  "  channel TEXT PRIMARY KEY NOT NULL,",
  "  serial INTEGER NOT NULL CHECK (typeof(serial) = 'integer' AND serial > 0)",
  ") STRICT;",
].join(" ");

/**
 * Process-wide serialization per resolved DB path.
 * POSIX fcntl locks are per-(process, inode), so two connections inside the same process must never
 * overlap on the same DB file; cross-process exclusion is enforced by the OS kernel via SQLite
 * `BEGIN IMMEDIATE` (fcntl / LockFileEx) with automatic release on process exit or crash.
 */
const inProcessChains = new Map<string, Promise<void>>();

export interface AdmitFeedSerialParams {
  readonly channel: string;
  readonly serial: unknown;
  readonly required?: boolean;
  readonly allowAdvance?: boolean;
}

export interface FeedSerialStore {
  readFeedSerial(channel: string): Promise<number | null>;
  writeFeedSerial(channel: string, serial: number): Promise<void>;
  /** Atomically validates `serial >= persistedFloor` under OS lock and advances the floor when `allowAdvance !== false`. */
  admitFeedSerial(params: AdmitFeedSerialParams): Promise<number | null>;
}

export interface FileFeedSerialStoreOptions {
  readonly lockWaitMs?: number;
}

/** Parses an optional positive safe integer `serial` from a signed update feed manifest. */
export function parseManifestSerial(raw: unknown): number | null {
  if (raw === undefined) return null;
  if (typeof raw !== "number" || !Number.isSafeInteger(raw) || raw <= 0) {
    throw new UpdateDiagnostic("updateFeedSerialInvalid");
  }
  return raw;
}

/**
 * Enforces monotonic feed serial anti-rollback per channel:
 * - If `serial` is present, it must be a valid positive safe integer.
 * - Once a channel has observed a verified `lastSeenSerial`, neither a lower serial nor a
 *   manifest with `serial` stripped is accepted.
 * - When `required` is true (packaged builds), even the first manifest must carry a valid `serial`.
 */
export function assertManifestSerialMonotonic(params: {
  readonly serial: unknown;
  readonly lastSeenSerial: number | null;
  readonly required?: boolean;
}): number | null {
  const parsed = parseManifestSerial(params.serial);
  if (parsed === null) {
    if (params.lastSeenSerial !== null) {
      throw new UpdateDiagnostic("updateFeedSerialRollback");
    }
    if (params.required === true) {
      throw new UpdateDiagnostic("updateFeedSerialInvalid");
    }
    return null;
  }
  if (params.lastSeenSerial !== null && parsed < params.lastSeenSerial) {
    throw new UpdateDiagnostic("updateFeedSerialRollback");
  }
  return parsed;
}

function getErrnoCode(error: unknown): string | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const code = (error as NodeJS.ErrnoException).code;
  return typeof code === "string" ? code : undefined;
}

function isSqliteBusyError(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  const rec = error as { readonly errcode?: unknown; readonly errstr?: unknown; readonly message?: unknown };
  if (rec.errcode === SQLITE_BUSY || rec.errcode === SQLITE_LOCKED) return true;
  const text = `${typeof rec.errstr === "string" ? rec.errstr : ""} ${typeof rec.message === "string" ? rec.message : ""}`.toLowerCase();
  return text.includes("database is locked") || text.includes("database is busy");
}

function serializeInProcess<T>(key: string, fn: () => Promise<T>): Promise<T> {
  const prev = inProcessChains.get(key) ?? Promise.resolve();
  const run = prev.then(fn, fn);
  const tail = run.then(() => undefined, () => undefined);
  inProcessChains.set(key, tail);
  void tail.finally(() => {
    if (inProcessChains.get(key) === tail) {
      inProcessChains.delete(key);
    }
  });
  return run;
}

async function assertNotSymlinkIfPresent(filePath: string): Promise<void> {
  let info: Awaited<ReturnType<typeof lstat>>;
  try {
    info = await lstat(filePath);
  } catch (error) {
    if (getErrnoCode(error) === "ENOENT") return;
    throw new UpdateDiagnostic("updateFeedSerialInvalid");
  }
  if (info.isSymbolicLink() || !info.isFile()) {
    throw new UpdateDiagnostic("updateFeedSerialInvalid");
  }
}

async function statExistingDbStrict(dbPath: string): Promise<boolean> {
  await assertNotSymlinkIfPresent(`${dbPath}-journal`);
  await assertNotSymlinkIfPresent(`${dbPath}-wal`);
  await assertNotSymlinkIfPresent(`${dbPath}-shm`);
  let info: Awaited<ReturnType<typeof lstat>>;
  try {
    info = await lstat(dbPath);
  } catch (error) {
    if (getErrnoCode(error) === "ENOENT") return false;
    throw new UpdateDiagnostic("updateFeedSerialInvalid");
  }
  // A legitimately initialized SQLite database is never empty; a 0-byte file fails closed.
  if (info.isSymbolicLink() || !info.isFile() || info.size === 0) {
    throw new UpdateDiagnostic("updateFeedSerialInvalid");
  }
  return true;
}

async function ensureDbFile(directory: string, dbPath: string): Promise<void> {
  if (await statExistingDbStrict(dbPath)) return;
  await mkdir(directory, { recursive: true });
  const tmpPath = join(directory, `.${DESKTOP_UPDATE_FEED_SERIAL_FILE}.${process.pid}.${randomUUID()}.tmp`);
  try {
    const handle = await open(tmpPath, "wx", 0o600);
    await handle.close();
    const initDb = new DatabaseSync(tmpPath);
    try {
      initDb.exec(INIT_SCHEMA_SQL);
    } finally {
      initDb.close();
    }
    if (process.platform !== "win32") {
      await chmod(tmpPath, 0o600);
    }
    try {
      // Atomic publish without overwriting an existing DB; never exposes a 0-byte file.
      await link(tmpPath, dbPath);
    } catch (error) {
      if (getErrnoCode(error) !== "EEXIST") throw error;
    }
  } finally {
    await rm(tmpPath, { force: true }).catch(() => undefined);
    await rm(`${tmpPath}-journal`, { force: true }).catch(() => undefined);
  }
  if (!(await statExistingDbStrict(dbPath))) {
    throw new UpdateDiagnostic("updateFeedSerialInvalid");
  }
}

function readAllSerialsStrict(db: DatabaseSync): Record<string, number> {
  const checkRows = db.prepare("PRAGMA quick_check").all() as ReadonlyArray<Record<string, unknown>>;
  if (checkRows.length !== 1 || checkRows[0]?.["quick_check"] !== "ok") {
    throw new UpdateDiagnostic("updateFeedSerialInvalid");
  }
  const tableRow = db
    .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'feed_serials'")
    .get() as Record<string, unknown> | undefined;
  if (tableRow?.["name"] !== "feed_serials") {
    throw new UpdateDiagnostic("updateFeedSerialInvalid");
  }
  const rows = db.prepare("SELECT channel, serial FROM feed_serials").all() as ReadonlyArray<Record<string, unknown>>;
  const out: Record<string, number> = {};
  for (const row of rows) {
    const channel = row["channel"];
    const serial = row["serial"];
    if (
      typeof channel !== "string" || channel.length === 0 ||
      typeof serial !== "number" || !Number.isSafeInteger(serial) || serial <= 0
    ) {
      throw new UpdateDiagnostic("updateFeedSerialInvalid");
    }
    const normalized = normalizeUpdateChannelName(channel);
    const prev = out[normalized] ?? 0;
    if (serial > prev) out[normalized] = serial;
  }
  return out;
}

async function withSqliteTransaction<T>(
  dbPath: string,
  mode: "DEFERRED" | "IMMEDIATE",
  waitMs: number,
  fn: (db: DatabaseSync) => T,
): Promise<T> {
  if (!(await statExistingDbStrict(dbPath))) {
    throw new UpdateDiagnostic("updateFeedSerialInvalid");
  }
  let db: DatabaseSync;
  try {
    db = new DatabaseSync(dbPath);
    db.exec("PRAGMA busy_timeout = 0;");
  } catch {
    throw new UpdateDiagnostic("updateFeedSerialInvalid");
  }

  let inTx = false;
  try {
    const deadline = Date.now() + waitMs;
    const maxAttempts = Math.max(1, Math.ceil(waitMs / LOCK_RETRY_MS)) + 2;
    let attempts = 0;
    for (;;) {
      try {
        db.exec(`BEGIN ${mode}`);
        inTx = true;
        const result = fn(db);
        db.exec("COMMIT");
        inTx = false;
        return result;
      } catch (error) {
        if (inTx) {
          try {
            db.exec("ROLLBACK");
          } catch {
            // Ignore rollback failure on corrupt/closed handle.
          }
          inTx = false;
        }
        if (error instanceof UpdateDiagnostic) throw error;
        if (!isSqliteBusyError(error)) {
          throw new UpdateDiagnostic("updateFeedSerialInvalid");
        }
        attempts += 1;
        if (Date.now() >= deadline || attempts >= maxAttempts) {
          throw new UpdateDiagnostic("updateFeedSerialInvalid");
        }
        await new Promise((r) => setTimeout(r, LOCK_RETRY_MS));
      }
    }
  } finally {
    try {
      db.close();
    } catch {
      // Ignore close failure.
    }
  }
}

/** Coordinates in-memory + persistent serial floor admission for ElectronUpdaterAdapter. */
export async function admitAdapterFeedSerial(params: {
  readonly channelKey: string;
  readonly rawSerial: unknown;
  readonly required: boolean;
  readonly canAdvance: boolean;
  readonly memMap: Map<string, number>;
  readonly admitFeedSerial?: (p: AdmitFeedSerialParams) => Promise<number | null>;
  readonly readFeedSerial?: (channel: string) => Promise<number | null>;
  readonly writeFeedSerial?: (channel: string, serial: number) => Promise<void>;
}): Promise<number | null> {
  const memSerial = params.memMap.get(params.channelKey) ?? null;
  assertManifestSerialMonotonic({ serial: params.rawSerial, lastSeenSerial: memSerial, required: params.required });
  let admitted: number | null;
  if (params.admitFeedSerial !== undefined) {
    admitted = await params.admitFeedSerial({
      channel: params.channelKey,
      serial: params.rawSerial,
      required: params.required,
      allowAdvance: params.canAdvance,
    });
  } else {
    const stored = (await params.readFeedSerial?.(params.channelKey)) ?? null;
    const lastSeen = stored !== null && memSerial !== null ? Math.max(stored, memSerial) : (stored ?? memSerial);
    admitted = assertManifestSerialMonotonic({ serial: params.rawSerial, lastSeenSerial: lastSeen, required: params.required });
    if (params.canAdvance && admitted !== null && (lastSeen === null || admitted > lastSeen)) {
      await params.writeFeedSerial?.(params.channelKey, admitted);
    }
  }
  if (params.canAdvance && admitted !== null && (memSerial === null || admitted > memSerial)) {
    params.memMap.set(params.channelKey, admitted);
  }
  return admitted;
}

export function createFileFeedSerialStore(
  directory: string,
  options: FileFeedSerialStoreOptions = {},
): FeedSerialStore {
  const dbPath = join(directory, DESKTOP_UPDATE_FEED_SERIAL_FILE);
  const chainKey = resolve(dbPath);
  const waitMs = options.lockWaitMs ?? LOCK_WAIT_MS;

  const upsertSerial = (db: DatabaseSync, channel: string, serial: number): void => {
    db.prepare(
      "INSERT INTO feed_serials (channel, serial) VALUES (?, ?) " +
        "ON CONFLICT(channel) DO UPDATE SET serial = excluded.serial WHERE excluded.serial > feed_serials.serial",
    ).run(channel, serial);
  };

  return {
    readFeedSerial(channel: string): Promise<number | null> {
      const key = normalizeUpdateChannelName(channel);
      return serializeInProcess(chainKey, async () => {
        if (!(await statExistingDbStrict(dbPath))) return null;
        return withSqliteTransaction(dbPath, "DEFERRED", waitMs, (db) => {
          const map = readAllSerialsStrict(db);
          return map[key] ?? null;
        });
      });
    },

    writeFeedSerial(channel: string, serial: number): Promise<void> {
      const validSerial = parseManifestSerial(serial);
      if (validSerial === null) {
        return Promise.reject(new UpdateDiagnostic("updateFeedSerialInvalid"));
      }
      const key = normalizeUpdateChannelName(channel);
      return serializeInProcess(chainKey, async () => {
        await ensureDbFile(directory, dbPath);
        await withSqliteTransaction(dbPath, "IMMEDIATE", waitMs, (db) => {
          const map = readAllSerialsStrict(db);
          const existing = map[key] ?? 0;
          if (validSerial <= existing) return;
          upsertSerial(db, key, validSerial);
        });
      });
    },

    admitFeedSerial(params: AdmitFeedSerialParams): Promise<number | null> {
      const key = normalizeUpdateChannelName(params.channel);
      return serializeInProcess(chainKey, async () => {
        await ensureDbFile(directory, dbPath);
        return withSqliteTransaction(dbPath, "IMMEDIATE", waitMs, (db) => {
          const map = readAllSerialsStrict(db);
          const current = map[key] ?? null;
          const verified = assertManifestSerialMonotonic({
            serial: params.serial,
            lastSeenSerial: current,
            ...(params.required !== undefined ? { required: params.required } : {}),
          });
          if (params.allowAdvance !== false && verified !== null && (current === null || verified > current)) {
            upsertSerial(db, key, verified);
          }
          return verified;
        });
      });
    },
  };
}
