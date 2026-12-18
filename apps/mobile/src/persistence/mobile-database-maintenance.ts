import type { SQLiteDatabase } from "expo-sqlite";

/** WAL bytes SQLite keeps after a checkpoint resets the log (per connection, so every one sets it). */
export const CLIENT_DATABASE_JOURNAL_SIZE_LIMIT_BYTES = 4 * 1024 * 1024;
/** Free pages one trim returns to the file system (4 MiB at 4 KiB pages). */
export const INCREMENTAL_VACUUM_MAX_PAGES = 1024;
/** A file without incremental auto-vacuum is rebuilt once this much of it is free pages. */
export const AUTO_VACUUM_CONVERSION_MIN_FREE_BYTES = 16 * 1024 * 1024;

// Settings of one connection. expo-sqlite opens a new connection for every exclusive transaction,
// so each of those sets them again (a WAL reset by a connection without the limit keeps its size).
export const CONNECTION_PRAGMAS = `PRAGMA journal_size_limit = ${CLIENT_DATABASE_JOURNAL_SIZE_LIMIT_BYTES}; PRAGMA cache_size = -2000; PRAGMA busy_timeout = 5000;`;

export function withWriterTransaction(
  database: SQLiteDatabase,
  task: (transaction: SQLiteDatabase) => Promise<void>,
): Promise<void> {
  return database.withExclusiveTransactionAsync(async (transaction) => {
    await transaction.execAsync(CONNECTION_PRAGMAS);
    await task(transaction);
  });
}

export interface TrimStorageOptions {
  /**
   * Also rebuild a file that predates incremental auto-vacuum once it is mostly free pages (one
   * VACUUM; it switches the file to incremental mode). Never on the way to the background.
   */
  readonly convertAutoVacuum?: boolean;
}

export interface TrimStorageResult {
  readonly checkpointBusy: boolean;
  readonly vacuumedPages: number;
  readonly convertedAutoVacuum: boolean;
}

/**
 * Gives freed pages back (bounded incremental vacuum, or one VACUUM that converts an older file),
 * folds the WAL into the file and truncates it, and releases SQLite's page cache.
 */
export async function trimClientDatabase(
  database: SQLiteDatabase,
  options?: TrimStorageOptions,
): Promise<TrimStorageResult> {
  const pages = await database.getFirstAsync<{
    readonly autoVacuum: number;
    readonly freePages: number;
    readonly pageSize: number;
  }>(
    `SELECT (SELECT auto_vacuum FROM pragma_auto_vacuum) AS autoVacuum,
            (SELECT freelist_count FROM pragma_freelist_count) AS freePages,
            (SELECT page_size FROM pragma_page_size) AS pageSize`,
  );
  let vacuumedPages = 0;
  let convertedAutoVacuum = false;
  if (pages !== null && pages.freePages > 0) {
    if (pages.autoVacuum === 2) {
      vacuumedPages = Math.min(pages.freePages, INCREMENTAL_VACUUM_MAX_PAGES);
      await database.execAsync(`PRAGMA incremental_vacuum(${vacuumedPages});`);
    } else if (
      options?.convertAutoVacuum === true &&
      pages.freePages * pages.pageSize >= AUTO_VACUUM_CONVERSION_MIN_FREE_BYTES
    ) {
      // The PRAGMA on open recorded INCREMENTAL; one VACUUM applies it and drops the free pages.
      await database.execAsync("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;");
      vacuumedPages = pages.freePages;
      convertedAutoVacuum = true;
    }
  }
  const checkpoint = await database.getFirstAsync<{ readonly busy: number }>(
    "PRAGMA wal_checkpoint(TRUNCATE)",
  );
  await database.execAsync("PRAGMA shrink_memory;");
  return {
    // A reader on another connection keeps part of the WAL until the next trim.
    checkpointBusy: checkpoint?.busy !== 0,
    vacuumedPages,
    convertedAutoVacuum,
  };
}
