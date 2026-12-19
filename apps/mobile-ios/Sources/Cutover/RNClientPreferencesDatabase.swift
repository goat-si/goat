import Foundation
import SQLite3

/// Reads RN's preference row from `goat-client.db` (`client_preferences`, mobile-database.ts:330-335,885-893).
struct RNClientPreferencesDatabase {
    struct Row: Equatable {
        let payload: String
        let updatedAt: Int64
    }

    enum ReadError: Error, Equatable {
        case unreadable
    }

    static let databaseName = "goat-client.db"

    /// Documents/SQLite/goat-client.db, expo-sqlite's default folder (the folder of goat-hot-shell.db).
    static func defaultPath(fileManager: FileManager = .default) -> String? {
        fileManager.urls(for: .documentDirectory, in: .userDomainMask).first?
            .appendingPathComponent("SQLite", isDirectory: true)
            .appendingPathComponent(databaseName)
            .path
    }

    /// nil when the file, the table or the row does not exist.
    static func readRow(path: String, fileManager: FileManager = .default) throws -> Row? {
        guard fileManager.fileExists(atPath: path) else { return nil }
        let db: OpaquePointer
        do {
            db = try RNSQLiteReadOnlyOpener.open(path: path, fileManager: fileManager)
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
            guard sqlite3_column_type(stmt, 0) == SQLITE_TEXT, let text = sqlite3_column_text(stmt, 0) else {
                throw ReadError.unreadable
            }
            return Row(payload: String(cString: text), updatedAt: sqlite3_column_int64(stmt, 1))
        case SQLITE_DONE:
            return nil
        default:
            throw ReadError.unreadable
        }
    }
}
