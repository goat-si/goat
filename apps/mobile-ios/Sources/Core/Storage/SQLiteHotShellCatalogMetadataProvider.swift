import Foundation
import SQLite3
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Reads the authoritative local connection catalog metadata envelope written by RN's `catalog-store.ts`
/// so cutover discovers sharded secrets and respects authoritative deletions without merging stale monolith blobs.
///
/// Storage locations across RN versions (in strict authoritative precedence order):
/// 1. Post-`#6443` RN unified Rust store: `Application Support/goat-conversation-cache/conversations.sqlite`,
///    table `kv_entries` (`key = 'goat.catalog.metadata.v2'`, `value` stored as UTF-8 `BLOB`).
/// 2. Sibling Rust shell store (post-`legacy_import`): `Application Support/goat-conversation-cache/shell-store.sqlite`,
///    table `kv_entries` (`namespace = 'catalog'`, `key = 'goat.catalog.metadata.v2'`, `value` stored as `TEXT`).
/// 3. Pre-`#6443` legacy `expo-sqlite` store: `Documents/SQLite/goat-hot-shell.db`,
///    table `hot_shell_kv` (`key = 'goat.catalog.metadata.v2'`, `value` stored as `TEXT`),
///    consulted ONLY when neither Rust DB has the key AND no `#6443` migration sentinel marks the legacy DB superseded.
public protocol LocalCatalogMetadataProvider: Sendable {
    func readCatalogMetadataEnvelopeJSON() throws -> String?
}

/// Production read-only SQLite reader opening RN's Rust store (`conversations.sqlite` / `shell-store.sqlite`)
/// and legacy `goat-hot-shell.db` briefly via `SQLITE_OPEN_READONLY` and closing immediately in `defer`
/// (zero persistent handles across suspension).
public struct SQLiteHotShellCatalogMetadataProvider: LocalCatalogMetadataProvider {
    public static let databaseName = "goat-hot-shell.db"
    public static let conversationsDatabaseName = "conversations.sqlite"
    public static let shellStoreDatabaseName = "shell-store.sqlite"
    public static let conversationCacheDirectoryName = "goat-conversation-cache"
    public static let catalogMetadataKey = "goat.catalog.metadata.v2"
    public static let shellStoreCatalogNamespace = "catalog"
    public static let rustMigrationSentinelKey = "goat2:legacy-hot-shell-migrated:v1"
    public static let legacyDatabaseMigratedMarkerKey = "goat2:legacy-migrated-to-rust:v1"
    internal static let defaultQueryOnlyPragmaSQL = "PRAGMA query_only = ON;"

    public let conversationsDatabasePath: String?
    public let shellStoreDatabasePath: String?
    public let databasePath: String?
    private let nowMs: @Sendable () -> Int64
    private let resolveDefaultPaths: Bool
    private let queryOnlyPragmaSQL: String
    private let onQueryOnlyVerificationFallback: (@Sendable () -> Void)?

    /// Initializes the metadata provider.
    /// - When all path arguments are `nil` (production default), resolves all three app-container paths:
    ///   `Application Support/goat-conversation-cache/{conversations,shell-store}.sqlite` and
    ///   `Documents/SQLite/goat-hot-shell.db`.
    /// - When any path argument is explicitly supplied (tests / custom containers), only the supplied
    ///   non-nil path(s) are queried so tests remain isolated from host directories.
    public init(
        conversationsDatabasePath: String? = nil,
        shellStoreDatabasePath: String? = nil,
        databasePath: String? = nil,
        nowMs: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000.0) }
    ) {
        self.init(
            conversationsDatabasePath: conversationsDatabasePath,
            shellStoreDatabasePath: shellStoreDatabasePath,
            databasePath: databasePath,
            nowMs: nowMs,
            queryOnlyPragmaSQL: Self.defaultQueryOnlyPragmaSQL,
            onQueryOnlyVerificationFallback: nil
        )
    }

    internal init(
        conversationsDatabasePath: String? = nil,
        shellStoreDatabasePath: String? = nil,
        databasePath: String? = nil,
        nowMs: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000.0) },
        queryOnlyPragmaSQL: String,
        onQueryOnlyVerificationFallback: (@Sendable () -> Void)? = nil
    ) {
        self.conversationsDatabasePath = conversationsDatabasePath
        self.shellStoreDatabasePath = shellStoreDatabasePath
        self.databasePath = databasePath
        self.nowMs = nowMs
        self.resolveDefaultPaths = (
            conversationsDatabasePath == nil &&
            shellStoreDatabasePath == nil &&
            databasePath == nil
        )
        self.queryOnlyPragmaSQL = queryOnlyPragmaSQL
        self.onQueryOnlyVerificationFallback = onQueryOnlyVerificationFallback
    }

    public func readCatalogMetadataEnvelopeJSON() throws -> String? {
        let now = nowMs()
        let convResult = try readConversationsKvEntry(nowMs: now)
        let shellResult = try readShellStoreKvEntry(nowMs: now)

        if let bestRust = pickNewerRustEntry(conversations: convResult.entry, shellStore: shellResult) {
            return bestRust.value
        }

        // If `#6443` migration already committed its completion sentinel in `conversations.sqlite`,
        // `goat-hot-shell.db` is superseded — an absent row in Rust means authoritative absence
        // (e.g. user cleared/signed out), so NEVER resurrect stale pre-`#6443` rows.
        if convResult.migrationSentinelPresent {
            return nil
        }

        return try readLegacyHotShellEntry()
    }

    // MARK: - Private SQLite Readers

    private struct TimestampedEntry {
        let value: String
        let updatedAtMs: Int64
    }

    private struct ConversationsReadResult {
        let entry: TimestampedEntry?
        let migrationSentinelPresent: Bool
    }

    private func pickNewerRustEntry(
        conversations: TimestampedEntry?,
        shellStore: TimestampedEntry?
    ) -> TimestampedEntry? {
        switch (conversations, shellStore) {
        case (let conv?, let shell?):
            return shell.updatedAtMs > conv.updatedAtMs ? shell : conv
        case (let conv?, nil):
            return conv
        case (nil, let shell?):
            return shell
        case (nil, nil):
            return nil
        }
    }

    private func readConversationsKvEntry(nowMs: Int64) throws -> ConversationsReadResult {
        guard let resolvedPath = resolveConversationsDatabasePath(),
              FileManager.default.fileExists(atPath: resolvedPath) else {
            return ConversationsReadResult(entry: nil, migrationSentinelPresent: false)
        }

        let db = try openReadOnly(path: resolvedPath, label: Self.conversationsDatabaseName)
        defer { sqlite3_close_v2(db) }

        let sql = """
        SELECT value, updated_at_ms
        FROM kv_entries
        WHERE key = ?1 AND (expires_at_ms IS NULL OR expires_at_ms > ?2)
        LIMIT 1;
        """
        let entry = try querySingleEntry(
            db: db,
            sql: sql,
            tableLabel: "conversations.sqlite kv_entries",
            ignoreMissingSchema: true
        ) { stmt in
            bindText(stmt, index: 1, value: Self.catalogMetadataKey)
            sqlite3_bind_int64(stmt, 2, nowMs)
        }

        let sentinelSQL = """
        SELECT 1
        FROM kv_entries
        WHERE key = ?1 AND (expires_at_ms IS NULL OR expires_at_ms > ?2)
        LIMIT 1;
        """
        let sentinelPresent = try queryRowExists(
            db: db,
            sql: sentinelSQL,
            tableLabel: "conversations.sqlite kv_entries",
            ignoreMissingSchema: true
        ) { stmt in
            bindText(stmt, index: 1, value: Self.rustMigrationSentinelKey)
            sqlite3_bind_int64(stmt, 2, nowMs)
        }

        return ConversationsReadResult(entry: entry, migrationSentinelPresent: sentinelPresent)
    }

    private func readShellStoreKvEntry(nowMs: Int64) throws -> TimestampedEntry? {
        guard let resolvedPath = resolveShellStoreDatabasePath(),
              FileManager.default.fileExists(atPath: resolvedPath) else {
            return nil
        }

        let db = try openReadOnly(path: resolvedPath, label: Self.shellStoreDatabaseName)
        defer { sqlite3_close_v2(db) }

        let sql = """
        SELECT value, updated_at_ms
        FROM kv_entries
        WHERE namespace = ?1 AND key = ?2 AND (expires_at_ms IS NULL OR expires_at_ms > ?3)
        LIMIT 1;
        """
        return try querySingleEntry(
            db: db,
            sql: sql,
            tableLabel: "shell-store.sqlite kv_entries",
            ignoreMissingSchema: true
        ) { stmt in
            bindText(stmt, index: 1, value: Self.shellStoreCatalogNamespace)
            bindText(stmt, index: 2, value: Self.catalogMetadataKey)
            sqlite3_bind_int64(stmt, 3, nowMs)
        }
    }

    private func readLegacyHotShellEntry() throws -> String? {
        guard let resolvedPath = resolveLegacyDatabasePath(),
              FileManager.default.fileExists(atPath: resolvedPath) else {
            return nil
        }

        let db = try openReadOnly(path: resolvedPath, label: Self.databaseName)
        defer { sqlite3_close_v2(db) }

        // If RN's `#6443` migration already stamped `goat2:legacy-migrated-to-rust:v1` into
        // `hot_shell_kv`, this legacy DB is superseded and must not be resurrected.
        let markerSQL = "SELECT value FROM hot_shell_kv WHERE key = ?1 LIMIT 1;"
        let marker = try querySingleValue(
            db: db,
            sql: markerSQL,
            tableLabel: "hot_shell_kv",
            ignoreMissingSchema: true,
            bind: { stmt in
                bindText(stmt, index: 1, value: Self.legacyDatabaseMigratedMarkerKey)
            }
        )
        if let marker, !marker.isEmpty {
            return nil
        }

        let sql = "SELECT value FROM hot_shell_kv WHERE key = ?1 LIMIT 1;"
        return try querySingleValue(
            db: db,
            sql: sql,
            tableLabel: "hot_shell_kv",
            ignoreMissingSchema: true
        ) { stmt in
            bindText(stmt, index: 1, value: Self.catalogMetadataKey)
        }
    }

    internal static func isQueryOnlyEnabled(_ db: OpaquePointer) -> Bool {
        var stmt: OpaquePointer?
        defer { if let stmt { sqlite3_finalize(stmt) } }
        guard sqlite3_prepare_v2(db, "PRAGMA query_only;", -1, &stmt, nil) == SQLITE_OK,
              let stmt,
              sqlite3_step(stmt) == SQLITE_ROW else {
            return false
        }
        return sqlite3_column_int(stmt, 0) == 1
    }

    internal func openReadOnly(path: String, label: String) throws -> OpaquePointer {
        // Apple's iOS libsqlite3 fails with `SQLITE_CANTOPEN` ("open(...-wal) - No such file or directory")
        // when opening a cleanly closed WAL-mode DB (`0x02 0x02` header, no `-wal`/`-shm` sidecars) with
        // `SQLITE_OPEN_READONLY`. Open existing files with `SQLITE_OPEN_READWRITE` (no `SQLITE_OPEN_CREATE`)
        // plus `PRAGMA query_only = ON` so WAL sidecars initialize cleanly while forbidding writes, read
        // `PRAGMA query_only` back and require `1`, and otherwise close the RW handle and fall back to
        // `SQLITE_OPEN_READONLY` (failing closed if read-only open also fails).
        var db: OpaquePointer?
        let rwFlags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_NOMUTEX
        let rwResult = sqlite3_open_v2(path, &db, rwFlags, nil)
        if rwResult == SQLITE_OK, let opened = db {
            if sqlite3_exec(opened, "PRAGMA busy_timeout = 1000;", nil, nil, nil) == SQLITE_OK,
               sqlite3_exec(opened, queryOnlyPragmaSQL, nil, nil, nil) == SQLITE_OK,
               Self.isQueryOnlyEnabled(opened) {
                return opened
            }
            sqlite3_close_v2(opened)
            onQueryOnlyVerificationFallback?()
        } else if let db {
            sqlite3_close_v2(db)
        }
        db = nil

        let openFlags = SQLITE_OPEN_READONLY | SQLITE_OPEN_NOMUTEX
        let openResult = sqlite3_open_v2(path, &db, openFlags, nil)
        guard openResult == SQLITE_OK, let opened = db else {
            if let db { sqlite3_close_v2(db) }
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Could not open \(label) read-only (sqlite code \(openResult))."
            )
        }
        return opened
    }

    private func querySingleEntry(
        db: OpaquePointer,
        sql: String,
        tableLabel: String,
        ignoreMissingSchema: Bool,
        bind: (OpaquePointer) -> Void
    ) throws -> TimestampedEntry? {
        var stmt: OpaquePointer?
        let prepareResult = sqlite3_prepare_v2(db, sql, -1, &stmt, nil)
        defer { if let stmt { sqlite3_finalize(stmt) } }
        guard prepareResult == SQLITE_OK, let stmt else {
            let errMsg = String(cString: sqlite3_errmsg(db))
            if ignoreMissingSchema && isMissingSchemaError(errMsg) {
                return nil
            }
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Could not query \(tableLabel): \(errMsg)"
            )
        }
        bind(stmt)
        let stepResult = sqlite3_step(stmt)
        switch stepResult {
        case SQLITE_ROW:
            guard let value = try readUTF8Column(stmt: stmt, column: 0, tableLabel: tableLabel) else {
                return nil
            }
            let updatedAt = sqlite3_column_int64(stmt, 1)
            return TimestampedEntry(value: value, updatedAtMs: updatedAt)
        case SQLITE_DONE:
            return nil
        default:
            let errMsg = String(cString: sqlite3_errmsg(db))
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Failed stepping \(tableLabel) query: \(errMsg)"
            )
        }
    }

    private func querySingleValue(
        db: OpaquePointer,
        sql: String,
        tableLabel: String,
        ignoreMissingSchema: Bool,
        bind: (OpaquePointer) -> Void
    ) throws -> String? {
        var stmt: OpaquePointer?
        let prepareResult = sqlite3_prepare_v2(db, sql, -1, &stmt, nil)
        defer { if let stmt { sqlite3_finalize(stmt) } }
        guard prepareResult == SQLITE_OK, let stmt else {
            let errMsg = String(cString: sqlite3_errmsg(db))
            if ignoreMissingSchema && isMissingSchemaError(errMsg) {
                return nil
            }
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Could not query \(tableLabel): \(errMsg)"
            )
        }
        bind(stmt)
        let stepResult = sqlite3_step(stmt)
        switch stepResult {
        case SQLITE_ROW:
            return try readUTF8Column(stmt: stmt, column: 0, tableLabel: tableLabel)
        case SQLITE_DONE:
            return nil
        default:
            let errMsg = String(cString: sqlite3_errmsg(db))
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Failed stepping \(tableLabel) query: \(errMsg)"
            )
        }
    }

    private func queryRowExists(
        db: OpaquePointer,
        sql: String,
        tableLabel: String,
        ignoreMissingSchema: Bool,
        bind: (OpaquePointer) -> Void
    ) throws -> Bool {
        var stmt: OpaquePointer?
        let prepareResult = sqlite3_prepare_v2(db, sql, -1, &stmt, nil)
        defer { if let stmt { sqlite3_finalize(stmt) } }
        guard prepareResult == SQLITE_OK, let stmt else {
            let errMsg = String(cString: sqlite3_errmsg(db))
            if ignoreMissingSchema && isMissingSchemaError(errMsg) {
                return false
            }
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Could not query \(tableLabel): \(errMsg)"
            )
        }
        bind(stmt)
        let stepResult = sqlite3_step(stmt)
        switch stepResult {
        case SQLITE_ROW:
            return true
        case SQLITE_DONE:
            return false
        default:
            let errMsg = String(cString: sqlite3_errmsg(db))
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Failed stepping \(tableLabel) query: \(errMsg)"
            )
        }
    }

    private func readUTF8Column(stmt: OpaquePointer, column: Int32, tableLabel: String) throws -> String? {
        let colType = sqlite3_column_type(stmt, column)
        switch colType {
        case SQLITE_NULL:
            return nil
        case SQLITE_BLOB:
            let byteCount = Int(sqlite3_column_bytes(stmt, column))
            guard byteCount > 0, let rawBytes = sqlite3_column_blob(stmt, column) else {
                return nil
            }
            let data = Data(bytes: rawBytes, count: byteCount)
            guard let decoded = String(data: data, encoding: .utf8) else {
                throw LegacySecureStoreError.decodingFailed(
                    key: Self.catalogMetadataKey,
                    description: "Invalid UTF-8 BLOB in \(tableLabel)."
                )
            }
            return decoded.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : decoded
        case SQLITE_TEXT:
            guard let cString = sqlite3_column_text(stmt, column) else {
                return nil
            }
            let value = String(cString: cString)
            return value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : value
        default:
            throw LegacySecureStoreError.decodingFailed(
                key: Self.catalogMetadataKey,
                description: "Unexpected SQLite column type \(colType) in \(tableLabel)."
            )
        }
    }

    private func bindText(_ stmt: OpaquePointer, index: Int32, value: String) {
        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        sqlite3_bind_text(stmt, index, value, -1, transient)
    }

    private func isMissingSchemaError(_ errMsg: String) -> Bool {
        errMsg.localizedCaseInsensitiveContains("no such table") ||
            errMsg.localizedCaseInsensitiveContains("no such column")
    }

    // MARK: - Path Resolution

    private func resolveConversationsDatabasePath() -> String? {
        if let conversationsDatabasePath {
            return conversationsDatabasePath
        }
        guard resolveDefaultPaths,
              let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else {
            return nil
        }
        return appSupport
            .appendingPathComponent(Self.conversationCacheDirectoryName, isDirectory: true)
            .appendingPathComponent(Self.conversationsDatabaseName)
            .path
    }

    private func resolveShellStoreDatabasePath() -> String? {
        if let shellStoreDatabasePath {
            return shellStoreDatabasePath
        }
        guard resolveDefaultPaths,
              let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else {
            return nil
        }
        return appSupport
            .appendingPathComponent(Self.conversationCacheDirectoryName, isDirectory: true)
            .appendingPathComponent(Self.shellStoreDatabaseName)
            .path
    }

    public struct LegacyImportDescriptor: Sendable, Equatable {
        public let hotShellDBPath: String?
        public let clientDBPath: String?
        public let conversationsDBPath: String?
        public let threadOutboxDir: String?

        public init(
            hotShellDBPath: String? = nil,
            clientDBPath: String? = nil,
            conversationsDBPath: String? = nil,
            threadOutboxDir: String? = nil
        ) {
            self.hotShellDBPath = hotShellDBPath
            self.clientDBPath = clientDBPath
            self.conversationsDBPath = conversationsDBPath
            self.threadOutboxDir = threadOutboxDir
        }

        #if canImport(GoatClientCore)
        public func makeFfiLegacyImportSources(
            appGroupEntries: [FfiAppGroupEntry] = []
        ) -> FfiLegacyImportSources {
            FfiLegacyImportSources(
                hotShellDbPath: hotShellDBPath,
                clientDbPath: clientDBPath,
                conversationsDbPath: conversationsDBPath,
                threadOutboxDir: threadOutboxDir,
                appGroupEntries: appGroupEntries
            )
        }
        #endif
    }

    /// Resolves legacy RN SQLite + post-`#6443` `conversations.sqlite` source paths for Rust
    /// `CacheShellHandle::legacy_import_run` (`FfiLegacyImportSources.conversations_db_path`).
    public func legacyImportDescriptor(
        conversationsDBPathOverride: String? = nil,
        fileManager: FileManager = .default
    ) -> LegacyImportDescriptor {
        let resolvedConversationsPath = conversationsDBPathOverride ?? resolveConversationsDatabasePath()
        let resolvedHotShellPath = resolveLegacyDatabasePath()
        let sqliteDir: URL?
        if let resolvedHotShellPath {
            sqliteDir = URL(fileURLWithPath: resolvedHotShellPath).deletingLastPathComponent()
        } else if resolveDefaultPaths {
            sqliteDir = RNClientPreferencesDatabase.defaultDirectory(fileManager: fileManager)
        } else {
            sqliteDir = nil
        }
        let resolvedClientPath = sqliteDir.flatMap {
            RNClientPreferencesDatabase.databaseToRead(in: $0, fileManager: fileManager)
        }
        let candidateOutboxDir = sqliteDir?
            .deletingLastPathComponent()
            .appendingPathComponent("thread-outbox", isDirectory: true)
            .path
        let resolvedOutboxDir: String?
        if let candidateOutboxDir {
            var isDir: ObjCBool = false
            resolvedOutboxDir = (fileManager.fileExists(atPath: candidateOutboxDir, isDirectory: &isDir) && isDir.boolValue)
                ? candidateOutboxDir
                : nil
        } else {
            resolvedOutboxDir = nil
        }
        return LegacyImportDescriptor(
            hotShellDBPath: resolvedHotShellPath,
            clientDBPath: resolvedClientPath,
            conversationsDBPath: resolvedConversationsPath,
            threadOutboxDir: resolvedOutboxDir
        )
    }

    private func resolveLegacyDatabasePath() -> String? {
        if let databasePath {
            return databasePath
        }
        guard resolveDefaultPaths,
              let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first else {
            return nil
        }
        return docs
            .appendingPathComponent("SQLite", isDirectory: true)
            .appendingPathComponent(Self.databaseName)
            .path
    }
}
