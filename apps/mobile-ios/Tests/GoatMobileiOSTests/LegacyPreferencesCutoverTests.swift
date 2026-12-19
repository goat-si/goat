import Foundation
import SQLite3
import XCTest
@testable import GoatMobileiOSCore

/// RN goat.preferences cutover (C4): fill missing top-level keys from goat-client.db or the secure-store items,
/// insert-only per key, gated on a completed secure-store cutover, nothing changed on the RN side.
@MainActor
final class LegacyPreferencesCutoverTests: XCTestCase {
    private var dir: URL!
    private var sentinel: UserDefaults!
    private var suiteName: String!
    private var secureItems: [String: String] = [:]
    private var secureReads: [String] = []
    private var secureFails = false

    override func setUp() {
        super.setUp()
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("prefs-cutover-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        suiteName = "prefs-cutover-\(UUID().uuidString)"
        sentinel = UserDefaults(suiteName: suiteName)
        secureItems = [:]
        secureReads = []
        secureFails = false
    }

    override func tearDown() {
        GoatCoreLog.setTestSink(nil)
        UserDefaults().removePersistentDomain(forName: suiteName)
        try? FileManager.default.removeItem(at: dir)
        super.tearDown()
    }

    private var dbPath: String { dir.appendingPathComponent("goat-client.db").path }
    private let completed = CutoverMigrationState.completed(KeychainCutoverReport(
        migratedKeys: ["goat.secret.phone-identity.v1"], preservedExistingNativeKeys: [], postponedKeys: [],
        skippedNotPresentCount: 0, protectedDataReady: true
    ))

    private func makeCutover(databasePath: String? = nil) -> LegacyPreferencesCutover {
        LegacyPreferencesCutover(
            databasePath: databasePath ?? dbPath,
            readSecureString: { [unowned self] key in
                self.secureReads.append(key)
                if self.secureFails { throw LegacySecureStoreError.protectedDataUnavailable }
                return self.secureItems[key]
            },
            sentinel: sentinel
        )
    }

    private func preferences(_ json: String? = nil) -> (SettingsPreferences, MemoryPreferenceStorage) {
        let storage = MemoryPreferenceStorage(data: json.map { Data($0.utf8) })
        return (SettingsPreferences(storage: storage), storage)
    }

    private func storedObject(_ storage: MemoryPreferenceStorage) -> [String: Any] {
        (storage.data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }) ?? [:]
    }

    private func exec(_ db: OpaquePointer?, _ sql: String) {
        XCTAssertEqual(sqlite3_exec(db, sql, nil, nil, nil), SQLITE_OK, sql)
    }

    private func quoted(_ s: String) -> String { "'" + s.replacingOccurrences(of: "'", with: "''") + "'" }

    /// Writes RN's client_preferences row in WAL mode. With [walOnly], the newest row is left only in the WAL:
    /// the files are copied while the writer is still open (as when RN was killed), and the copy is used.
    @discardableResult
    private func makeDatabase(payload: String, updatedAt: Int64, walOnly: (String, Int64)? = nil) -> String {
        let source = dir.appendingPathComponent("src-\(UUID().uuidString).db").path
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open(source, &db), SQLITE_OK)
        exec(db, "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        exec(db, "CREATE TABLE client_preferences (singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1), payload TEXT NOT NULL, updated_at INTEGER NOT NULL);")
        exec(db, "INSERT INTO client_preferences VALUES (1, \(quoted(payload)), \(updatedAt));")
        exec(db, "PRAGMA wal_checkpoint(TRUNCATE);")
        if let (newer, newerAt) = walOnly {
            exec(db, "UPDATE client_preferences SET payload = \(quoted(newer)), updated_at = \(newerAt);")
            for suffix in ["", "-wal", "-shm"] where FileManager.default.fileExists(atPath: source + suffix) {
                try? FileManager.default.copyItem(atPath: source + suffix, toPath: dbPath + suffix)
            }
            sqlite3_close(db)
        } else {
            sqlite3_close(db)
            try? FileManager.default.copyItem(atPath: source, toPath: dbPath)
        }
        return dbPath
    }

    private func bytes(_ path: String) -> Data? { FileManager.default.contents(atPath: path) }

    // MARK: - Fill

    func testDatabaseRowFillsAnEmptyDocumentKeepsUnknownKeysAndSetsTheSentinel() {
        makeDatabase(payload: #"{"themeId":"ocean","language":"ko","goatBotRef":{"environmentId":"env-a","projectId":"p","threadId":"t"},"composerEnterBehavior":"newline","navigationTabOrder":["inbox"]}"#, updatedAt: 10)
        let (prefs, storage) = preferences()
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: prefs), .filled(source: .database, copiedKeys: 5, keptNativeKeys: 0))
        XCTAssertEqual(prefs.document.language, "ko")
        XCTAssertEqual((storedObject(storage)["goatBotRef"] as? [String: Any])?["environmentId"] as? String, "env-a")
        XCTAssertEqual(storedObject(storage)["navigationTabOrder"] as? [String], ["inbox"], "Keys native does not read ride along")
        XCTAssertTrue(sentinel.bool(forKey: LegacyPreferencesCutover.sentinelKey))
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: prefs), .alreadyDone)
    }

    func testFillNeverTouchesAKeyNativeAlreadyHas() {
        makeDatabase(payload: #"{"language":"ko","themeId":"ocean","microphones":[{"kind":"builtIn"}]}"#, updatedAt: 10)
        let (prefs, storage) = preferences(#"{"language":"en","microphones":[]}"#)
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: prefs), .filled(source: .database, copiedKeys: 1, keptNativeKeys: 2))
        XCTAssertEqual(prefs.document.language, "en")
        XCTAssertEqual((storedObject(storage)["microphones"] as? [Any])?.count, 0, "No merge inside a value")
        XCTAssertEqual(storedObject(storage)["themeId"] as? String, "ocean")
    }

    // MARK: - Source choice (RN loadUnlocked)

    func testFallbackWinsOnlyWhenStrictlyNewerAndTheDatabaseWinsATie() {
        makeDatabase(payload: #"{"language":"db"}"#, updatedAt: 10)
        secureItems[LegacyPreferencesCutover.fallbackKey] = #"{"payload":"{\"language\":\"fallback\"}","updatedAt":11}"#
        let (newer, _) = preferences()
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: newer), .filled(source: .fallback, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(newer.document.language, "fallback")

        sentinel.removeObject(forKey: LegacyPreferencesCutover.sentinelKey)
        secureItems[LegacyPreferencesCutover.fallbackKey] = #"{"payload":"{\"language\":\"fallback\"}","updatedAt":10}"#
        let (tie, _) = preferences()
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: tie), .filled(source: .database, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(tie.document.language, "db")
        XCTAssertFalse(secureReads.contains(LegacyPreferencesCutover.legacyKey), "Legacy is read only when neither exists")
    }

    func testLegacyItemIsUsedOnlyWhenNeitherTheRowNorTheFallbackExists() {
        secureItems[LegacyPreferencesCutover.legacyKey] = #"{"themeMode":"dark"}"#
        let (prefs, _) = preferences()
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: prefs), .filled(source: .legacy, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(prefs.document.themeMode, .dark)
    }

    func testNoRNPreferencesSetsTheSentinelAndWritesNothing() {
        let (prefs, storage) = preferences()
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: prefs), .noRNPreferences)
        XCTAssertNil(storage.data)
        XCTAssertTrue(sentinel.bool(forKey: LegacyPreferencesCutover.sentinelKey))
    }

    // MARK: - Fail closed and retry

    func testAnInvalidNewestSourceIsNotReplacedByAnOlderValidOneAndNothingIsWritten() {
        makeDatabase(payload: #"{"language":"db"}"#, updatedAt: 10)
        secureItems[LegacyPreferencesCutover.fallbackKey] = #"{"payload":"not json","updatedAt":20}"#
        let (prefs, storage) = preferences()
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: prefs), .retryLater(category: "fallback_invalid"))
        XCTAssertNil(storage.data)
        XCTAssertFalse(sentinel.bool(forKey: LegacyPreferencesCutover.sentinelKey), "The next launch retries")
    }

    func testUnparsableFallbackEnvelopeOversizedPayloadAndUnreadableSourcesRetry() {
        secureItems[LegacyPreferencesCutover.fallbackKey] = "{"
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: preferences().0), .retryLater(category: "fallback_invalid"))

        secureItems = [LegacyPreferencesCutover.legacyKey: "{\"k\":\"" + String(repeating: "x", count: LegacyPreferencesCutover.maxPayloadBytes) + "\"}"]
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: preferences().0), .retryLater(category: "legacy_invalid"))

        secureItems = [LegacyPreferencesCutover.legacyKey: "[1,2]"]
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: preferences().0), .retryLater(category: "legacy_invalid"), "Only a JSON object")

        secureFails = true
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: preferences().0), .retryLater(category: "fallback_unreadable"))
        secureFails = false

        FileManager.default.createFile(atPath: dbPath, contents: Data("not a database".utf8))
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: preferences().0), .retryLater(category: "database_unreadable"))
        XCTAssertFalse(sentinel.bool(forKey: LegacyPreferencesCutover.sentinelKey))
    }

    // MARK: - RN files

    func testNewestRowOnlyInTheWALIsReadAndTheDatabaseFileIsUnchanged() throws {
        makeDatabase(payload: #"{"language":"old"}"#, updatedAt: 1, walOnly: (#"{"language":"new"}"#, 2))
        XCTAssertTrue(FileManager.default.fileExists(atPath: dbPath + "-wal"))
        let before = try XCTUnwrap(bytes(dbPath))
        let walBefore = bytes(dbPath + "-wal")
        let (prefs, _) = preferences()
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: prefs), .filled(source: .database, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(prefs.document.language, "new")
        XCTAssertEqual(bytes(dbPath), before, "The main .db file is byte for byte unchanged")
        XCTAssertEqual(bytes(dbPath + "-wal"), walBefore, "The WAL is not checkpointed or removed")
    }

    func testACleanlyClosedDatabaseIsReadWithoutCreatingAnyFile() throws {
        makeDatabase(payload: #"{"language":"ko"}"#, updatedAt: 1)
        try? FileManager.default.removeItem(atPath: dbPath + "-wal")
        try? FileManager.default.removeItem(atPath: dbPath + "-shm")
        let before = try XCTUnwrap(bytes(dbPath))
        let (prefs, _) = preferences()
        XCTAssertEqual(makeCutover().run(gateState: completed, preferences: prefs), .filled(source: .database, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(bytes(dbPath), before)
        XCTAssertFalse(FileManager.default.fileExists(atPath: dbPath + "-wal"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: dbPath + "-shm"))
    }

    func testLogsCarryNoPreferenceValues() {
        final class Lines: @unchecked Sendable { var all: [String] = []; let lock = NSLock() }
        let lines = Lines()
        GoatCoreLog.setTestSink { _, message in lines.lock.withLock { lines.all.append(message) } }
        makeDatabase(payload: #"{"language":"secret-language-value","goatBotRef":{"environmentId":"env-secret","projectId":"p","threadId":"t"}}"#, updatedAt: 1)
        makeCutover().run(gateState: completed, preferences: preferences().0)
        let logged = lines.lock.withLock { lines.all.filter { $0.contains("Preferences cutover") } }
        XCTAssertEqual(logged, ["Preferences cutover: outcome=filled source=database copiedKeys=2 keptNativeKeys=0"])
        XCTAssertFalse(logged.joined().contains("secret"))
    }

    // MARK: - Order and cache

    func testAnEarlyReaderSeesTheMigratedValuesOnTheSameLaunch() {
        let defaults = UserDefaults(suiteName: suiteName)!
        let prefs = SettingsPreferences(storage: UserDefaultsPreferenceStorage(defaults: defaults))
        XCTAssertNil(prefs.document.themeId, "The root view read the document before the cutover step")
        makeDatabase(payload: #"{"themeId":"ocean","composerEnterBehavior":"newline"}"#, updatedAt: 1)
        makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(prefs.document.themeId, "ocean", "The observed document updates without a relaunch")
        XCTAssertEqual(ComposerPreferences.load(from: defaults).enterBehavior.rawValue, "newline", "The composer reads the migrated value")
    }
}
