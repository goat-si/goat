import Foundation
import SQLite3

/// Reads the authoritative local connection catalog metadata envelope written by RN's `catalog-store.ts`
/// and `hot-shell-store.ts` (`goat-hot-shell.db`, table `hot_shell_kv`, key `goat.catalog.metadata.v2`)
/// so cutover discovers sharded secrets and respects authoritative deletions without merging stale monolith blobs.
public protocol LocalCatalogMetadataProvider: Sendable {
    func readCatalogMetadataEnvelopeJSON() throws -> String?
}

/// Production read-only SQLite reader opening RN's `Documents/SQLite/goat-hot-shell.db` briefly via
/// `SQLITE_OPEN_READONLY` and closing immediately in `defer` (zero persistent handles across suspension).
public struct SQLiteHotShellCatalogMetadataProvider: LocalCatalogMetadataProvider {
    public static let databaseName = "goat-hot-shell.db"
    public static let catalogMetadataKey = "goat.catalog.metadata.v2"

    public let databasePath: String?

    public init(databasePath: String? = nil) {
        self.databasePath = databasePath
    }

    public func readCatalogMetadataEnvelopeJSON() throws -> String? {
        guard let resolvedPath = resolveDatabasePath(),
              FileManager.default.fileExists(atPath: resolvedPath) else {
            return nil
        }

        var db: OpaquePointer?
        let openFlags = SQLITE_OPEN_READONLY | SQLITE_OPEN_NOMUTEX
        let openResult = sqlite3_open_v2(resolvedPath, &db, openFlags, nil)
        defer {
            if let db {
                sqlite3_close_v2(db)
            }
        }
        guard openResult == SQLITE_OK, let db else {
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Could not open \(Self.databaseName) read-only (sqlite code \(openResult))."
            )
        }

        let sql = "SELECT value FROM hot_shell_kv WHERE key = ?1 LIMIT 1;"
        var stmt: OpaquePointer?
        let prepareResult = sqlite3_prepare_v2(db, sql, -1, &stmt, nil)
        defer {
            if let stmt {
                sqlite3_finalize(stmt)
            }
        }
        guard prepareResult == SQLITE_OK, let stmt else {
            // Table may not exist on a brand-new empty DB without hot_shell_kv.
            let errMsg = String(cString: sqlite3_errmsg(db))
            if errMsg.localizedCaseInsensitiveContains("no such table") {
                return nil
            }
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Could not query hot_shell_kv: \(errMsg)"
            )
        }

        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        sqlite3_bind_text(stmt, 1, Self.catalogMetadataKey, -1, transient)

        let stepResult = sqlite3_step(stmt)
        switch stepResult {
        case SQLITE_ROW:
            guard let cString = sqlite3_column_text(stmt, 0) else {
                return nil
            }
            let value = String(cString: cString)
            return value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : value
        case SQLITE_DONE:
            return nil
        default:
            let errMsg = String(cString: sqlite3_errmsg(db))
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Failed stepping hot_shell_kv query: \(errMsg)"
            )
        }
    }

    private func resolveDatabasePath() -> String? {
        if let databasePath {
            return databasePath
        }
        guard let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first else {
            return nil
        }
        return docs
            .appendingPathComponent("SQLite", isDirectory: true)
            .appendingPathComponent(Self.databaseName)
            .path
    }
}
