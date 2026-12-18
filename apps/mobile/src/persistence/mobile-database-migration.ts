import { LEGACY_MOBILE_DATABASE_NAME } from "@goat2/contracts/legacyT3Names";

import { localFileUri } from "../lib/fileUri";
import { loadFileSystem, loadSqlite } from "../native/lazyNativeModules";

const DATABASE_NAME = "goat-client.db";
const PUBLISHING_NAME = `${DATABASE_NAME}.publishing`;
/**
 * Written once this version has published goat-client.db as a copy of the legacy database. Without
 * it nothing proves the legacy file was copied (an older version, or a goat-client.db made some
 * other way), so the legacy file is kept.
 */
const LEGACY_COPIED_NAME = `${DATABASE_NAME}.legacy-copied`;
/** The schema version MobileDatabase sets once a copied database opened and migrated completely. */
const VERIFIED_SCHEMA_VERSION = 2;

/**
 * Publish the new file only after SQLite's WAL-aware backup has completed and closed. The move may
 * fall back to copying (Android), so a record marks a publication until it has finished.
 */
export async function openMigratedMobileDatabase() {
  const [SQLite, { Directory, File }] = await Promise.all([loadSqlite(), loadFileSystem()]);
  const directory = new Directory(localFileUri(SQLite.defaultDatabaseDirectory));
  const target = new File(directory, DATABASE_NAME);
  const legacy = new File(directory, LEGACY_MOBILE_DATABASE_NAME);
  const publishing = new File(directory, PUBLISHING_NAME);
  const legacyCopied = new File(directory, LEGACY_COPIED_NAME);
  let copiedThisLaunch = false;
  if (publishing.exists) {
    // A target beside the record may be partial; it is rebuilt from the kept legacy database.
    if (legacy.exists) {
      for (const name of [DATABASE_NAME, `${DATABASE_NAME}-wal`, `${DATABASE_NAME}-shm`]) {
        const partial = new File(directory, name);
        if (partial.exists) partial.delete();
      }
    }
    publishing.delete();
  }
  if (!target.exists && legacy.exists) {
    const temporaryName = `${DATABASE_NAME}.migration`;
    const temporary = new File(directory, temporaryName);
    // A crash leaves only this unpublished copy; the legacy database stays intact.
    for (const name of [temporaryName, `${temporaryName}-wal`, `${temporaryName}-shm`]) {
      const unfinished = new File(directory, name);
      if (unfinished.exists) unfinished.delete();
    }
    const source = await SQLite.openDatabaseAsync(LEGACY_MOBILE_DATABASE_NAME);
    try {
      const destination = await SQLite.openDatabaseAsync(temporaryName);
      try {
        await SQLite.backupDatabaseAsync({ sourceDatabase: source, destDatabase: destination });
        await destination.execAsync(
          "PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode = DELETE;",
        );
      } finally {
        await destination.closeAsync();
      }
    } finally {
      await source.closeAsync();
    }
    publishing.create();
    await temporary.move(target);
    // Deleting throws on failure, so the target is opened only once the record is gone.
    publishing.delete();
    copiedThisLaunch = true;
    try {
      if (!legacyCopied.exists) legacyCopied.create();
    } catch (cause) {
      // Without the record the legacy file is only kept, never lost.
      console.warn("[mobile-database] could not record the legacy database copy", cause);
    }
  }
  const database = await SQLite.openDatabaseAsync(DATABASE_NAME);
  const legacyLeftovers = [`${LEGACY_MOBILE_DATABASE_NAME}-wal`, `${LEGACY_MOBILE_DATABASE_NAME}-shm`].map(
    (name) => new File(directory, name),
  );
  if (!copiedThisLaunch && !legacy.exists && legacyCopied.exists) {
    // A cleanup that removed the main file but failed on the rest finishes here.
    try {
      for (const file of legacyLeftovers) if (file.exists) file.delete();
      legacyCopied.delete();
    } catch (cause) {
      console.warn("[mobile-database] could not finish removing the legacy database", cause);
    }
  }
  if (!copiedThisLaunch && legacy.exists && legacyCopied.exists) {
    // This version copied the old database on an earlier launch and the app has since migrated
    // the copy completely: the old file (often tens of MB on a phone) is no longer the only copy.
    try {
      const schema = await database.getFirstAsync<{ readonly user_version: number }>(
        "PRAGMA user_version",
      );
      if ((schema?.user_version ?? 0) >= VERIFIED_SCHEMA_VERSION) {
        // The main file first: a WAL left behind on a failure is only space, a main file without
        // its WAL would lose committed pages.
        legacy.delete();
        for (const file of legacyLeftovers) if (file.exists) file.delete();
        legacyCopied.delete();
      }
    } catch (cause) {
      // Best effort: the old file only costs space, and the next launch tries again.
      console.warn("[mobile-database] could not remove the migrated legacy database", cause);
    }
  }
  return database;
}
