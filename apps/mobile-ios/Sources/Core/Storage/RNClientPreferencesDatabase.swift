import Foundation
import SQLite3

/// Reads RN's preference row (`client_preferences`, mobile-database.ts:330-335,885-893) from the database RN would
/// open next (mobile-database-migration.ts:21-60).
public struct RNClientPreferencesDatabase {
    public struct Row: Equatable, Sendable {
        public let payload: String
        public let updatedAt: Int64
    }

    public enum ReadError: Error, Equatable {
        case unreadable
    }

    static let databaseName = "goat-client.db"
    /// LEGACY_MOBILE_DATABASE_NAME (packages/contracts/src/legacyT3Names.ts:264).
    static let legacyDatabaseName = "t3code-client.db"
    static let publishingName = "goat-client.db.publishing"

    /// Documents/SQLite, expo-sqlite's default folder (the folder of goat-hot-shell.db).
    static func defaultDirectory(fileManager: FileManager = .default) -> URL? {
        fileManager.urls(for: .documentDirectory, in: .userDomainMask).first?.appendingPathComponent("SQLite", isDirectory: true)
    }

    /// The file RN's openMigratedMobileDatabase would read, without doing its writes: with an interrupted publication
    /// (`.publishing` beside a kept legacy file) the target may be partial and RN rebuilds it from the legacy file; with
    /// no target RN copies the legacy file. Otherwise the target. nil when none exists.
    static func databaseToRead(in directory: URL, fileManager: FileManager = .default) -> String? {
        let target = directory.appendingPathComponent(databaseName).path
        let legacy = directory.appendingPathComponent(legacyDatabaseName).path
        let publishing = directory.appendingPathComponent(publishingName).path
        let legacyExists = fileManager.fileExists(atPath: legacy)
        if legacyExists, fileManager.fileExists(atPath: publishing) { return legacy }
        if fileManager.fileExists(atPath: target) { return target }
        return legacyExists ? legacy : nil
    }

    /// nil when the table or the row does not exist.
    public static func readRow(path: String) throws -> Row? {
        let db: OpaquePointer
        do {
            db = try RNSQLiteReadOnlyOpener.open(path: path)
        } catch {
            throw ReadError.unreadable
        }
        defer { sqlite3_close_v2(db) }
        var stmt: OpaquePointer?
        let sql = "SELECT payload, updated_at FROM client_preferences WHERE singleton = 1 LIMIT 1;"
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK, let stmt else {
            let message = String(cString: sqlite3_errmsg(db))
            if let stmt { sqlite3_finalize(stmt) }
            if message.localizedCaseInsensitiveContains("no such table") { return nil }
            throw ReadError.unreadable
        }
        defer { sqlite3_finalize(stmt) }
        switch sqlite3_step(stmt) {
        case SQLITE_ROW:
            guard sqlite3_column_type(stmt, 0) == SQLITE_TEXT,
                  sqlite3_column_type(stmt, 1) == SQLITE_INTEGER,
                  sqlite3_column_int64(stmt, 1) >= 0,
                  sqlite3_column_bytes(stmt, 0) <= LegacyPreferencesCutover.maxPayloadBytes,
                  let text = sqlite3_column_text(stmt, 0),
                  let payload = String(bytes: UnsafeBufferPointer(start: text, count: Int(sqlite3_column_bytes(stmt, 0))), encoding: .utf8) else {
                throw ReadError.unreadable
            }
            return Row(payload: payload, updatedAt: sqlite3_column_int64(stmt, 1))
        case SQLITE_DONE:
            return nil
        default:
            throw ReadError.unreadable
        }
    }
}
