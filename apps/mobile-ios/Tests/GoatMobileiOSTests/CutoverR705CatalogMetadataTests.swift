import Foundation
import SQLite3
import XCTest
@testable import GoatMobileiOSCore

/// Fixture-DB cutover tests for R7-05 (`#6443` OPT-20-B moved RN's `goat.catalog.metadata.v2`
/// from `goat-hot-shell.db` `hot_shell_kv` into `conversations.sqlite` `kv_entries` BLOB).
final class CutoverR705CatalogMetadataTests: XCTestCase {

    private func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-r705-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    private func envelopeJSON(credentialIDs: [String], dpopEnvIDs: [String] = []) -> String {
        let inner = #"{\"schemaVersion\":1,\"targets\":[],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[]}"#
        let creds = credentialIDs.map { "\"\($0)\"" }.joined(separator: ",")
        let dpops = dpopEnvIDs.map { "\"\($0)\"" }.joined(separator: ",")
        return #"{"schemaVersion":2,"metadataDocumentRaw":"\#(inner)","credentialIds":[\#(creds)],"remoteDpopEnvironmentIds":[\#(dpops)],"lastSeenByEnvironmentId":{}}"#
    }

    private func createLegacyHotShellDB(
        at path: String,
        rows: [(key: String, value: String, updatedAt: Int64)]
    ) throws {
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open(path, &db), SQLITE_OK)
        defer { if let db { sqlite3_close(db) } }
        let ddl = """
        CREATE TABLE hot_shell_kv (
            key TEXT PRIMARY KEY NOT NULL,
            value TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        ) WITHOUT ROWID;
        """
        XCTAssertEqual(sqlite3_exec(db, ddl, nil, nil, nil), SQLITE_OK)
        let insertSQL = "INSERT INTO hot_shell_kv (key, value, updated_at) VALUES (?1, ?2, ?3);"
        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        for row in rows {
            var stmt: OpaquePointer?
            XCTAssertEqual(sqlite3_prepare_v2(db, insertSQL, -1, &stmt, nil), SQLITE_OK)
            sqlite3_bind_text(stmt, 1, row.key, -1, transient)
            sqlite3_bind_text(stmt, 2, row.value, -1, transient)
            sqlite3_bind_int64(stmt, 3, row.updatedAt)
            XCTAssertEqual(sqlite3_step(stmt), SQLITE_DONE)
            sqlite3_finalize(stmt)
        }
    }

    /// Creates a real WAL-mode `conversations.sqlite` matching `crates/goat2-client-cache/src/kv_store.rs`
    /// where `kv_entries.value` is stored as UTF-8 `BLOB`.
    private func createPost6443ConversationsDB(
        at path: String,
        includeKvTable: Bool = true,
        rows: [(key: String, value: String, version: Int64, updatedAtMs: Int64, expiresAtMs: Int64?)] = []
    ) throws {
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open(path, &db), SQLITE_OK)
        defer { if let db { sqlite3_close(db) } }
        XCTAssertEqual(sqlite3_exec(db, "PRAGMA journal_mode=WAL;", nil, nil, nil), SQLITE_OK)
        if !includeKvTable {
            XCTAssertEqual(
                sqlite3_exec(db, "CREATE TABLE conversation_meta (id TEXT PRIMARY KEY NOT NULL);", nil, nil, nil),
                SQLITE_OK
            )
            return
        }
        let ddl = """
        CREATE TABLE kv_entries (
            key TEXT PRIMARY KEY NOT NULL,
            value BLOB NOT NULL,
            version INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER
        ) WITHOUT ROWID;
        """
        XCTAssertEqual(sqlite3_exec(db, ddl, nil, nil, nil), SQLITE_OK)
        let insertSQL = "INSERT INTO kv_entries (key, value, version, updated_at_ms, expires_at_ms) VALUES (?1, ?2, ?3, ?4, ?5);"
        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        for row in rows {
            var stmt: OpaquePointer?
            XCTAssertEqual(sqlite3_prepare_v2(db, insertSQL, -1, &stmt, nil), SQLITE_OK)
            sqlite3_bind_text(stmt, 1, row.key, -1, transient)
            let bytes = Array(row.value.utf8)
            bytes.withUnsafeBytes { buf in
                _ = sqlite3_bind_blob(stmt, 2, buf.baseAddress, Int32(buf.count), transient)
            }
            sqlite3_bind_int64(stmt, 3, row.version)
            sqlite3_bind_int64(stmt, 4, row.updatedAtMs)
            if let exp = row.expiresAtMs {
                sqlite3_bind_int64(stmt, 5, exp)
            } else {
                sqlite3_bind_null(stmt, 5)
            }
            XCTAssertEqual(sqlite3_step(stmt), SQLITE_DONE)
            sqlite3_finalize(stmt)
        }
    }

    private func createSiblingShellStoreDB(
        at path: String,
        rows: [(namespace: String, key: String, value: String, updatedAtMs: Int64)]
    ) throws {
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open(path, &db), SQLITE_OK)
        defer { if let db { sqlite3_close(db) } }
        let ddl = """
        CREATE TABLE kv_entries (
            namespace TEXT NOT NULL,
            key TEXT NOT NULL,
            value TEXT NOT NULL,
            durable INTEGER NOT NULL DEFAULT 1,
            expires_at_ms INTEGER,
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY (namespace, key)
        ) WITHOUT ROWID;
        """
        XCTAssertEqual(sqlite3_exec(db, ddl, nil, nil, nil), SQLITE_OK)
        let insertSQL = "INSERT INTO kv_entries (namespace, key, value, durable, expires_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, 1, NULL, ?4);"
        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        for row in rows {
            var stmt: OpaquePointer?
            XCTAssertEqual(sqlite3_prepare_v2(db, insertSQL, -1, &stmt, nil), SQLITE_OK)
            sqlite3_bind_text(stmt, 1, row.namespace, -1, transient)
            sqlite3_bind_text(stmt, 2, row.key, -1, transient)
            sqlite3_bind_text(stmt, 3, row.value, -1, transient)
            sqlite3_bind_int64(stmt, 4, row.updatedAtMs)
            XCTAssertEqual(sqlite3_step(stmt), SQLITE_DONE)
            sqlite3_finalize(stmt)
        }
    }

    func testPost6443ConversationsSQLiteBlobMigratesShardedSecretsWithoutLegacyHotShellDB() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        let envJSON = envelopeJSON(credentialIDs: ["conn:post6443"], dpopEnvIDs: ["env/post6443"])
        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: envJSON, version: 2, updatedAtMs: 1_750_000_000_000, expiresAtMs: nil),
            (key: SQLiteHotShellCatalogMetadataProvider.rustMigrationSentinelKey, value: #"{"v":1}"#, version: 2, updatedAtMs: 1_750_000_000_000, expiresAtMs: nil),
        ])

        let backend = InMemoryKeychainBackend()
        let accessGroup = GoatAppIdentity.productionCutover.keychainAccessGroup
        let credKey = LegacyExpoSecureStoreKeys.shardedCredentialKey(connectionID: "conn:post6443")
        let dpopKey = LegacyExpoSecureStoreKeys.shardedDpopKey(environmentID: "env/post6443")
        backend.seedLegacy(service: "app:no-auth", logicalKey: credKey, value: #"{"token":"fresh-6443"}"#, accessGroup: accessGroup)
        backend.seedLegacy(service: "app:no-auth", logicalKey: dpopKey, value: #"{"dpop":"fresh-6443"}"#, accessGroup: accessGroup)

        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(accessGroup: accessGroup, backend: backend, protectedDataGate: gate)
        let provider = SQLiteHotShellCatalogMetadataProvider(
            conversationsDatabasePath: convPath,
            databasePath: dir.appendingPathComponent("missing-goat-hot-shell.db").path
        )
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: gate,
            localCatalogMetadataProvider: provider
        )

        let outcome = await migrator.runMigration(waitForUnlock: false)
        guard case .completed(let report) = outcome else {
            return XCTFail("Expected .completed migration from post-#6443 conversations.sqlite, got \(outcome)")
        }
        XCTAssertTrue(report.migratedKeys.contains(credKey))
        XCTAssertTrue(report.migratedKeys.contains(dpopKey))
    }

    func testPost6443ConversationsSQLiteSupersedesStaleLegacyHotShellAndDeletedMachine() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        let legacyPath = dir.appendingPathComponent("goat-hot-shell.db").path

        // Legacy DB still has an old machine (`conn-deleted`) whose Keychain item was already removed by RN.
        try createLegacyHotShellDB(at: legacyPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: envelopeJSON(credentialIDs: ["conn-deleted"]), updatedAt: 1_700_000_000_000),
            (key: SQLiteHotShellCatalogMetadataProvider.legacyDatabaseMigratedMarkerKey, value: "1", updatedAt: 1_750_000_000_000),
        ])
        // Post-#6443 conversations.sqlite has the current paired machine (`conn-active`).
        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: envelopeJSON(credentialIDs: ["conn-active"]), version: 3, updatedAtMs: 1_760_000_000_000, expiresAtMs: nil),
            (key: SQLiteHotShellCatalogMetadataProvider.rustMigrationSentinelKey, value: #"{"v":1}"#, version: 2, updatedAtMs: 1_750_000_000_000, expiresAtMs: nil),
        ])

        let backend = InMemoryKeychainBackend()
        let accessGroup = GoatAppIdentity.productionCutover.keychainAccessGroup
        let activeKey = LegacyExpoSecureStoreKeys.shardedCredentialKey(connectionID: "conn-active")
        let deletedKey = LegacyExpoSecureStoreKeys.shardedCredentialKey(connectionID: "conn-deleted")
        backend.seedLegacy(service: "app:no-auth", logicalKey: activeKey, value: #"{"token":"active"}"#, accessGroup: accessGroup)

        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(accessGroup: accessGroup, backend: backend, protectedDataGate: gate)
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: gate,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(
                conversationsDatabasePath: convPath,
                databasePath: legacyPath
            )
        )

        let outcome = await migrator.runMigration(waitForUnlock: false)
        guard case .completed(let report) = outcome else {
            return XCTFail("Expected .completed without failing on deleted legacy machine, got \(outcome)")
        }
        XCTAssertTrue(report.migratedKeys.contains(activeKey))
        XCTAssertFalse(report.migratedKeys.contains(deletedKey))
    }

    func testPre6443FallbackReadsLegacyHotShellEvenWhenPre6443ConversationsDBExistsWithoutKvTable() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        let legacyPath = dir.appendingPathComponent("goat-hot-shell.db").path
        // Pre-#6443 conversations.sqlite v1 had no `kv_entries` table.
        try createPost6443ConversationsDB(at: convPath, includeKvTable: false)
        try createLegacyHotShellDB(at: legacyPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: envelopeJSON(credentialIDs: ["conn-legacy"]), updatedAt: 1_700_000_000_000),
        ])

        let backend = InMemoryKeychainBackend()
        let accessGroup = GoatAppIdentity.productionCutover.keychainAccessGroup
        let legacyKey = LegacyExpoSecureStoreKeys.shardedCredentialKey(connectionID: "conn-legacy")
        backend.seedLegacy(service: "app:no-auth", logicalKey: legacyKey, value: #"{"token":"legacy"}"#, accessGroup: accessGroup)

        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(accessGroup: accessGroup, backend: backend, protectedDataGate: gate)
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: gate,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(
                conversationsDatabasePath: convPath,
                databasePath: legacyPath
            )
        )

        let outcome = await migrator.runMigration(waitForUnlock: false)
        guard case .completed(let report) = outcome else {
            return XCTFail("Expected pre-#6443 fallback to succeed, got \(outcome)")
        }
        XCTAssertTrue(report.migratedKeys.contains(legacyKey))
    }

    func testPost6443MigratedAndClearedDoesNotResurrectStaleLegacyHotShellRows() throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        let legacyPath = dir.appendingPathComponent("goat-hot-shell.db").path
        // User migrated to #6443 and later removed all paired machines (sentinel present, catalog row deleted).
        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.rustMigrationSentinelKey, value: #"{"v":1}"#, version: 2, updatedAtMs: 1_750_000_000_000, expiresAtMs: nil),
        ])
        try createLegacyHotShellDB(at: legacyPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: envelopeJSON(credentialIDs: ["stale-conn"]), updatedAt: 1_700_000_000_000),
        ])

        let provider = SQLiteHotShellCatalogMetadataProvider(
            conversationsDatabasePath: convPath,
            databasePath: legacyPath
        )
        XCTAssertNil(
            try provider.readCatalogMetadataEnvelopeJSON(),
            "Presence of #6443 migration sentinel in conversations.sqlite must prevent resurrecting stale goat-hot-shell.db"
        )
    }

    func testSiblingShellStoreCatalogNamespaceIsReadAndNewerTimestampWins() throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        let shellPath = dir.appendingPathComponent("shell-store.sqlite").path
        let convJSON = envelopeJSON(credentialIDs: ["conn-conv"])
        let shellJSON = envelopeJSON(credentialIDs: ["conn-shell"])

        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: convJSON, version: 2, updatedAtMs: 1_750_000_000_000, expiresAtMs: nil),
        ])
        try createSiblingShellStoreDB(at: shellPath, rows: [
            (namespace: "catalog", key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: shellJSON, updatedAtMs: 1_760_000_000_000),
        ])

        let provider = SQLiteHotShellCatalogMetadataProvider(
            conversationsDatabasePath: convPath,
            shellStoreDatabasePath: shellPath
        )
        XCTAssertEqual(try provider.readCatalogMetadataEnvelopeJSON(), shellJSON)
    }

    func testCorruptConversationsSQLiteFailsClosedInsteadOfDroppingMachines() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        try Data("not-a-sqlite-database".utf8).write(to: URL(fileURLWithPath: convPath))

        let backend = InMemoryKeychainBackend()
        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: backend,
            protectedDataGate: gate
        )
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: gate,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(
                conversationsDatabasePath: convPath
            )
        )

        let outcome = await migrator.runMigration(waitForUnlock: false)
        guard case .failed = outcome else {
            return XCTFail("Corrupt conversations.sqlite must fail closed, got \(outcome)")
        }
    }

    func testCleanlyClosedWALDatabaseWithoutSidecarsReadsMetadataWithoutMutating() throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        let expectedJSON = envelopeJSON(credentialIDs: ["conn:env-wal-closed"])
        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: expectedJSON, version: 2, updatedAtMs: 1_760_000_000_000, expiresAtMs: nil),
            (key: SQLiteHotShellCatalogMetadataProvider.rustMigrationSentinelKey, value: #"{"v":1}"#, version: 2, updatedAtMs: 1_760_000_000_001, expiresAtMs: nil),
        ])
        // Simulate a clean RN app shutdown (`0xdead10cc` quiesce) where SQLite removed `-wal`/`-shm`
        // while keeping the WAL file format header (`0x02 0x02`).
        try? FileManager.default.removeItem(atPath: convPath + "-wal")
        try? FileManager.default.removeItem(atPath: convPath + "-shm")
        XCTAssertFalse(FileManager.default.fileExists(atPath: convPath + "-wal"))

        let provider = SQLiteHotShellCatalogMetadataProvider(conversationsDatabasePath: convPath)
        XCTAssertEqual(try provider.readCatalogMetadataEnvelopeJSON(), expectedJSON)
    }
}
