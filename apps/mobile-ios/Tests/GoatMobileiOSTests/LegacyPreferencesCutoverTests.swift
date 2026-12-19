import Foundation
import SQLite3
import XCTest
@testable import GoatMobileiOSCore

/// RN goat.preferences cutover (C4): fill missing top-level keys from goat-client.db or the secure-store items,
/// insert-only per key, gated on a completed secure-store cutover, nothing changed on the RN side.
@MainActor
final class LegacyPreferencesCutoverTests: XCTestCase {
    final class SecureItems: @unchecked Sendable {
        let lock = NSLock()
        var items: [String: String] = [:]
        var reads: [String] = []
        var fails = false
    }

    private var dir: URL!
    private var suiteName: String!
    private var secure = SecureItems()

    override func setUp() {
        super.setUp()
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("prefs-cutover-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        suiteName = "prefs-cutover-\(UUID().uuidString)"
        secure = SecureItems()
    }

    override func tearDown() {
        GoatCoreLog.setTestSink(nil)
        UserDefaults().removePersistentDomain(forName: suiteName)
        try? FileManager.default.removeItem(at: dir)
        super.tearDown()
    }

    private var dbPath: String { dir.appendingPathComponent("goat-client.db").path }
    private var sentinelSet: Bool { UserDefaults(suiteName: suiteName)?.bool(forKey: LegacyPreferencesCutover.sentinelKey) ?? false }
    private let completed = CutoverMigrationState.completed(KeychainCutoverReport(
        migratedKeys: ["goat.secret.phone-identity.v1"], preservedExistingNativeKeys: [], postponedKeys: [],
        skippedNotPresentCount: 0, protectedDataReady: true
    ))

    private func makeCutover() -> LegacyPreferencesCutover {
        let secure = self.secure
        let suite = suiteName!
        return LegacyPreferencesCutover(
            databaseDirectory: dir,
            readSecureString: { key in
                try secure.lock.withLock {
                    secure.reads.append(key)
                    if secure.fails { throw LegacySecureStoreError.protectedDataUnavailable }
                    return secure.items[key]
                }
            },
            isDone: { UserDefaults(suiteName: suite)?.bool(forKey: LegacyPreferencesCutover.sentinelKey) ?? false },
            markDone: { UserDefaults(suiteName: suite)?.set(true, forKey: LegacyPreferencesCutover.sentinelKey) }
        )
    }

    private func setSecure(_ key: String, _ value: String?) { secure.lock.withLock { secure.items[key] = value } }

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

    /// Writes RN's client_preferences row in WAL mode into [name]. With [walOnly], the newest row is left only in the
    /// WAL: the files are copied while the writer is still open (as when RN was killed), and the copy is used.
    @discardableResult
    private func makeDatabase(
        payload: String, updatedAt: Int64, walOnly: (String, Int64)? = nil, name: String = "goat-client.db"
    ) -> String {
        let target = dir.appendingPathComponent(name).path
        let source = dir.appendingPathComponent("src-\(UUID().uuidString).sqlite").path
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open(source, &db), SQLITE_OK)
        exec(db, "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        exec(db, "CREATE TABLE client_preferences (singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1), payload TEXT NOT NULL, updated_at INTEGER NOT NULL);")
        exec(db, "INSERT INTO client_preferences VALUES (1, \(quoted(payload)), \(updatedAt));")
        exec(db, "PRAGMA wal_checkpoint(TRUNCATE);")
        if let (newer, newerAt) = walOnly {
            exec(db, "UPDATE client_preferences SET payload = \(quoted(newer)), updated_at = \(newerAt);")
            for suffix in ["", "-wal", "-shm"] where FileManager.default.fileExists(atPath: source + suffix) {
                try? FileManager.default.copyItem(atPath: source + suffix, toPath: target + suffix)
            }
            sqlite3_close(db)
        } else {
            sqlite3_close(db)
            try? FileManager.default.copyItem(atPath: source, toPath: target)
        }
        return target
    }

    private func bytes(_ path: String) -> Data? { FileManager.default.contents(atPath: path) }

    // MARK: - Fill

    func testDatabaseRowFillsAnEmptyDocumentKeepsUnknownKeysAndSetsTheSentinel() async {
        makeDatabase(payload: #"{"themeId":"ocean","language":"ko","goatBotRef":{"environmentId":"env-a","projectId":"p","threadId":"t"},"composerEnterBehavior":"newline","navigationTabOrder":["inbox"]}"#, updatedAt: 10)
        let (prefs, storage) = preferences()
        let outcome = await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(outcome, .filled(source: .database, copiedKeys: 5, keptNativeKeys: 0))
        XCTAssertEqual(prefs.document.language, "ko")
        XCTAssertEqual((storedObject(storage)["goatBotRef"] as? [String: Any])?["environmentId"] as? String, "env-a")
        XCTAssertEqual(storedObject(storage)["navigationTabOrder"] as? [String], ["inbox"], "Keys native does not read ride along")
        XCTAssertTrue(sentinelSet)
        let again = await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(again, .alreadyDone)
    }

    func testFillNeverTouchesAKeyNativeAlreadyHasIncludingOneChangedAfterTheRead() async {
        makeDatabase(payload: #"{"language":"ko","themeId":"ocean","microphones":[{"kind":"builtIn"}],"syncHostTheme":true}"#, updatedAt: 10)
        let (prefs, storage) = preferences(#"{"language":"en","microphones":[]}"#)
        let payload = #"{"language":"ko","themeId":"ocean","microphones":[{"kind":"builtIn"}],"syncHostTheme":true}"#
        prefs.update { $0.syncHostTheme = false }
        XCTAssertEqual(prefs.fillMissingTopLevelKeys(fromJSON: payload)?.copied, 1, "Only themeId is missing at fill time")
        XCTAssertEqual(prefs.document.language, "en")
        XCTAssertEqual(prefs.document.syncHostTheme, false, "A setting changed after the RN copy was read is kept")
        XCTAssertEqual((storedObject(storage)["microphones"] as? [Any])?.count, 0, "No merge inside a value")
        XCTAssertEqual(storedObject(storage)["themeId"] as? String, "ocean")
    }

    func testAnOutOfRangeNumberDoesNotCrashOrBlockTheFill() async {
        makeDatabase(payload: #"{"baseFontSize":1e20,"codeFontSize":-1e300,"language":"ko"}"#, updatedAt: 1)
        let (prefs, _) = preferences()
        let outcome = await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(outcome, .filled(source: .database, copiedKeys: 3, keptNativeKeys: 0))
        XCTAssertNil(prefs.document.baseFontSize, "Out of range reads as absent instead of trapping")
        XCTAssertEqual(prefs.document.language, "ko")
    }

    // MARK: - Source choice (RN loadUnlocked)

    func testFallbackWinsOnlyWhenStrictlyNewerAndTheDatabaseWinsATie() async {
        makeDatabase(payload: #"{"language":"db"}"#, updatedAt: 10)
        setSecure(LegacyPreferencesCutover.fallbackKey, #"{"payload":"{\"language\":\"fallback\"}","updatedAt":11}"#)
        let (newer, _) = preferences()
        let first = await makeCutover().run(gateState: completed, preferences: newer)
        XCTAssertEqual(first, .filled(source: .fallback, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(newer.document.language, "fallback")

        UserDefaults(suiteName: suiteName)?.removeObject(forKey: LegacyPreferencesCutover.sentinelKey)
        setSecure(LegacyPreferencesCutover.fallbackKey, #"{"payload":"{\"language\":\"fallback\"}","updatedAt":10}"#)
        let (tie, _) = preferences()
        let second = await makeCutover().run(gateState: completed, preferences: tie)
        XCTAssertEqual(second, .filled(source: .database, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(tie.document.language, "db")
        XCTAssertFalse(secure.lock.withLock { secure.reads.contains(LegacyPreferencesCutover.legacyKey) }, "Legacy only when neither exists")
    }

    func testLegacyItemIsUsedOnlyWhenNeitherTheRowNorTheFallbackExists() async {
        setSecure(LegacyPreferencesCutover.legacyKey, #"{"themeMode":"dark"}"#)
        let (prefs, _) = preferences()
        let outcome = await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(outcome, .filled(source: .legacy, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(prefs.document.themeMode, .dark)
    }

    func testNoRNPreferencesSetsTheSentinelAndWritesNothing() async {
        let (prefs, storage) = preferences()
        let outcome = await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(outcome, .noRNPreferences)
        XCTAssertNil(storage.data)
        XCTAssertTrue(sentinelSet)
    }

    // MARK: - RN database publication (mobile-database-migration.ts:21-60)

    func testAnInterruptedPublicationReadsTheKeptLegacyDatabase() async {
        makeDatabase(payload: #"{"language":"partial"}"#, updatedAt: 9)
        makeDatabase(payload: #"{"language":"legacy"}"#, updatedAt: 1, name: "t3code-client.db")
        FileManager.default.createFile(atPath: dir.appendingPathComponent("goat-client.db.publishing").path, contents: Data())
        let (prefs, _) = preferences()
        let outcome = await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(outcome, .filled(source: .database, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(prefs.document.language, "legacy", "RN rebuilds a partial target from the legacy file")
    }

    func testOnlyTheLegacyDatabaseIsReadWhenTheTargetWasNeverPublished() async {
        makeDatabase(payload: #"{"language":"legacy"}"#, updatedAt: 1, name: "t3code-client.db")
        let (prefs, _) = preferences()
        let outcome = await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(outcome, .filled(source: .database, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(prefs.document.language, "legacy")
    }

    // MARK: - Fail closed and retry

    func testAnInvalidNewestSourceIsNotReplacedByAnOlderValidOneAndNothingIsWritten() async {
        makeDatabase(payload: #"{"language":"db"}"#, updatedAt: 10)
        setSecure(LegacyPreferencesCutover.fallbackKey, #"{"payload":"not json","updatedAt":20}"#)
        let (prefs, storage) = preferences()
        let outcome = await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(outcome, .retryLater(category: "fallback_invalid"))
        XCTAssertNil(storage.data)
        XCTAssertFalse(sentinelSet, "The next launch retries")
    }

    func testUnparsableEnvelopeOversizedPayloadNonObjectAndUnreadableSourcesRetry() async {
        setSecure(LegacyPreferencesCutover.fallbackKey, "{")
        var outcome = await makeCutover().run(gateState: completed, preferences: preferences().0)
        XCTAssertEqual(outcome, .retryLater(category: "fallback_invalid"))

        setSecure(LegacyPreferencesCutover.fallbackKey, nil)
        setSecure(LegacyPreferencesCutover.legacyKey, "{\"k\":\"" + String(repeating: "x", count: LegacyPreferencesCutover.maxPayloadBytes) + "\"}")
        outcome = await makeCutover().run(gateState: completed, preferences: preferences().0)
        XCTAssertEqual(outcome, .retryLater(category: "legacy_invalid"))

        setSecure(LegacyPreferencesCutover.legacyKey, "[1,2]")
        outcome = await makeCutover().run(gateState: completed, preferences: preferences().0)
        XCTAssertEqual(outcome, .retryLater(category: "legacy_invalid"), "Only a JSON object")

        secure.lock.withLock { secure.fails = true }
        outcome = await makeCutover().run(gateState: completed, preferences: preferences().0)
        XCTAssertEqual(outcome, .retryLater(category: "fallback_unreadable"))
        secure.lock.withLock { secure.fails = false }

        FileManager.default.createFile(atPath: dbPath, contents: Data("not a database".utf8))
        outcome = await makeCutover().run(gateState: completed, preferences: preferences().0)
        XCTAssertEqual(outcome, .retryLater(category: "database_unreadable"))
        XCTAssertFalse(sentinelSet)
    }

    func testAHotRollbackJournalRetriesWithoutOpeningTheDatabase() async throws {
        makeDatabase(payload: #"{"language":"ko"}"#, updatedAt: 1)
        try? FileManager.default.removeItem(atPath: dbPath + "-wal")
        try? FileManager.default.removeItem(atPath: dbPath + "-shm")
        FileManager.default.createFile(atPath: dbPath + "-journal", contents: Data(repeating: 1, count: 512))
        let before = try XCTUnwrap(bytes(dbPath))
        let outcome = await makeCutover().run(gateState: completed, preferences: preferences().0)
        XCTAssertEqual(outcome, .retryLater(category: "database_unreadable"))
        XCTAssertEqual(bytes(dbPath), before)
        XCTAssertEqual(bytes(dbPath + "-journal")?.count, 512, "The journal is left for RN or a writer")
    }

    // MARK: - RN files

    func testNewestRowOnlyInTheWALIsReadAndTheDatabaseFileIsUnchanged() async throws {
        makeDatabase(payload: #"{"language":"old"}"#, updatedAt: 1, walOnly: (#"{"language":"new"}"#, 2))
        XCTAssertTrue(FileManager.default.fileExists(atPath: dbPath + "-wal"))
        let before = try XCTUnwrap(bytes(dbPath))
        let walBefore = bytes(dbPath + "-wal")
        let (prefs, _) = preferences()
        let outcome = await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(outcome, .filled(source: .database, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(prefs.document.language, "new")
        XCTAssertEqual(bytes(dbPath), before, "The main .db file is byte for byte unchanged")
        XCTAssertEqual(bytes(dbPath + "-wal"), walBefore, "The WAL is not checkpointed or removed")
    }

    func testACleanlyClosedDatabaseIsReadWithoutCreatingAnyFile() async throws {
        makeDatabase(payload: #"{"language":"ko"}"#, updatedAt: 1)
        try? FileManager.default.removeItem(atPath: dbPath + "-wal")
        try? FileManager.default.removeItem(atPath: dbPath + "-shm")
        let before = try XCTUnwrap(bytes(dbPath))
        let (prefs, _) = preferences()
        let outcome = await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(outcome, .filled(source: .database, copiedKeys: 1, keptNativeKeys: 0))
        XCTAssertEqual(bytes(dbPath), before)
        XCTAssertFalse(FileManager.default.fileExists(atPath: dbPath + "-wal"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: dbPath + "-shm"))
    }

    func testLogsCarryNoPreferenceValues() async {
        final class Lines: @unchecked Sendable { var all: [String] = []; let lock = NSLock() }
        let lines = Lines()
        GoatCoreLog.setTestSink { _, message in lines.lock.withLock { lines.all.append(message) } }
        makeDatabase(payload: #"{"language":"secret-language-value","goatBotRef":{"environmentId":"env-secret","projectId":"p","threadId":"t"}}"#, updatedAt: 1)
        await makeCutover().run(gateState: completed, preferences: preferences().0)
        let logged = lines.lock.withLock { lines.all.filter { $0.contains("Preferences cutover") } }
        XCTAssertEqual(logged, ["Preferences cutover: outcome=filled source=database copiedKeys=2 keptNativeKeys=0"])
        XCTAssertFalse(logged.joined().contains("secret"))
    }

    // MARK: - Order and cache

    func testAnEarlyReaderSeesTheMigratedValuesOnTheSameLaunch() async throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        let prefs = SettingsPreferences(storage: UserDefaultsPreferenceStorage(defaults: defaults))
        XCTAssertNil(prefs.document.themeId, "The root view read the document before the cutover step")
        makeDatabase(payload: #"{"themeId":"ocean","composerEnterBehavior":"newline"}"#, updatedAt: 1)
        await makeCutover().run(gateState: completed, preferences: prefs)
        XCTAssertEqual(prefs.document.themeId, "ocean", "The observed document updates without a relaunch")
        XCTAssertEqual(ComposerPreferences.load(from: defaults).enterBehavior.rawValue, "newline", "The composer reads the migrated value")
    }
}
