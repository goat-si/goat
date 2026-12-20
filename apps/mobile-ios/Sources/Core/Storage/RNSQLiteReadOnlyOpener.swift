import Foundation
import SQLite3

/// Opens an RN `expo-sqlite` database for reading without ever changing its main file.
///
/// A read-write connection with `PRAGMA query_only = ON` still checkpoints the WAL into the main file and deletes
/// the sidecars when it closes as the last connection, so it is not used here. Instead:
/// - when a `-wal` file exists, the database opens with `SQLITE_OPEN_READONLY`, which reads frames still in the WAL
///   and never checkpoints (SQLite may create a missing `-shm` index next to it);
/// - when there is no `-wal` file and no hot `-journal`, it opens as `immutable=1`, which reads the main file and
///   creates or changes no file at all;
/// - a non-empty `-journal` without a `-wal` may be an interrupted rollback-journal write (RN publishes the copied
///   database in DELETE journal mode), which only a writer can roll back, so the open fails and the caller retries.
enum RNSQLiteReadOnlyOpener {
    struct OpenFailure: Error, Equatable {
        let sqliteCode: Int32
    }

    static func open(path: String, fileManager: FileManager = .default) throws -> OpaquePointer {
        let hasWAL = fileManager.fileExists(atPath: path + "-wal")
        if let size = (try? fileManager.attributesOfItem(atPath: path + "-journal"))?[.size] as? NSNumber,
           size.intValue > 0 {
            throw OpenFailure(sqliteCode: SQLITE_BUSY)
        }
        let encoded = path.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? path
        let uri = hasWAL ? "file:\(encoded)?mode=ro" : "file:\(encoded)?immutable=1"
        var db: OpaquePointer?
        let result = sqlite3_open_v2(uri, &db, SQLITE_OPEN_READONLY | SQLITE_OPEN_URI | SQLITE_OPEN_NOMUTEX, nil)
        guard result == SQLITE_OK, let opened = db else {
            if let db { sqlite3_close_v2(db) }
            throw OpenFailure(sqliteCode: result)
        }
        var statement: OpaquePointer?
        defer { sqlite3_finalize(statement) }
        guard sqlite3_db_readonly(opened, "main") == 1,
              sqlite3_exec(opened, "PRAGMA query_only=ON", nil, nil, nil) == SQLITE_OK,
              sqlite3_prepare_v2(opened, "PRAGMA query_only", -1, &statement, nil) == SQLITE_OK,
              sqlite3_step(statement) == SQLITE_ROW, sqlite3_column_int(statement, 0) == 1 else {
            sqlite3_close_v2(opened)
            throw OpenFailure(sqliteCode: SQLITE_READONLY)
        }
        return opened
    }
}
