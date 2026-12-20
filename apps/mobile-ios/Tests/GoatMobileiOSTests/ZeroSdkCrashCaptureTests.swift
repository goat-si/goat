import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class ZeroSdkCrashCaptureTests: XCTestCase {

    // MARK: - Test Helpers

    private func makeTempRootDirectory() throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-ios-crash-tests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    private func makeSampleReport(
        id: String,
        timestampMs: Int64,
        kind: CrashKind = .metricKitCrash,
        title: String = "Crash SIG(11)",
        message: String = "terminationReason=EXC_BAD_ACCESS",
        stackTrace: String = "0 GoatMobileiOSCore 0x0000000104a1b2c0 CrashCaptureManager.ingestDiagnostics(_:) + 48"
    ) -> CrashReport {
        CrashReport(
            id: id,
            timestampMs: timestampMs,
            kind: kind,
            title: title,
            message: message,
            stackTrace: stackTrace,
            appVersion: "1.0.0",
            appBuild: "7",
            osVersion: "iPhone OS 18.2",
            deviceType: "iPhone16,2",
            signalName: "SIG(11)",
            truncated: false
        )
    }

    private struct SpySubscriptionToken: MetricKitSubscriptionToken, Sendable {
        let id: Int
    }

    private final class SpyMetricKitRegistrationBackend: MetricKitRegistrationBackend, @unchecked Sendable {
        private let lock = NSLock()
        private var _registerCount = 0
        private var _unregisterCount = 0
        private var _activeCount = 0
        private var _latestHandler: (@Sendable ([MetricKitDiagnosticEvent]) -> Void)?

        var registerCount: Int { lock.withLock { _registerCount } }
        var unregisterCount: Int { lock.withLock { _unregisterCount } }
        var activeCount: Int { lock.withLock { _activeCount } }

        func register(
            onDiagnostics: @escaping @Sendable ([MetricKitDiagnosticEvent]) -> Void
        ) -> any MetricKitSubscriptionToken {
            lock.withLock {
                _registerCount += 1
                _activeCount += 1
                _latestHandler = onDiagnostics
                return SpySubscriptionToken(id: _registerCount)
            }
        }

        func unregister(_ token: any MetricKitSubscriptionToken) {
            lock.withLock {
                _unregisterCount += 1
                _activeCount -= 1
                _latestHandler = nil
            }
        }

        func simulateDelivery(_ events: [MetricKitDiagnosticEvent]) {
            let handler = lock.withLock { _latestHandler }
            handler?(events)
        }
    }

    // MARK: - 1. Bounded Ring Store, Eviction & iCloud Backup Exclusion

    func testAtomicStoreEvictsOldestBeyondFiveAndExcludesDirectoryAndFilesFromBackup() throws {
        let tempRoot = try makeTempRootDirectory()
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        let storeDir = tempRoot.appendingPathComponent("CrashReports", isDirectory: true)
        let store = AtomicBoundedCrashStore(
            storeDirectoryProvider: { storeDir },
            config: CrashCaptureConfig(maxReports: 5, maxReportBytes: 64 * 1024)
        )

        // Construction must perform zero disk I/O (directory does not exist yet).
        XCTAssertFalse(FileManager.default.fileExists(atPath: storeDir.path))
        XCTAssertTrue(store.listReports().isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: storeDir.path))

        // Persist 7 reports; newest 5 must survive in strict descending timestamp order.
        for idx in 1...7 {
            let report = makeSampleReport(
                id: "mxcrash-\(idx)",
                timestampMs: Int64(1_700_000_000_000 + idx * 1000)
            )
            XCTAssertNotNil(store.save(report))
        }

        let listed = store.listReports()
        XCTAssertEqual(listed.count, 5)
        XCTAssertEqual(
            listed.map(\.id),
            ["mxcrash-7", "mxcrash-6", "mxcrash-5", "mxcrash-4", "mxcrash-3"]
        )
        XCTAssertNil(store.readReport(id: "mxcrash-1"))
        XCTAssertNil(store.readReport(id: "mxcrash-2"))

        // Verify iCloud backup exclusion attribute on BOTH the CrashReports directory and every report file.
        let canonicalDir = try XCTUnwrap(store.existingStoreDirectoryURL())
        let dirValues = try canonicalDir.resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(dirValues.isExcludedFromBackup, true)

        for report in listed {
            let fileURL = canonicalDir.appendingPathComponent("crash-\(report.id).json", isDirectory: false)
            let fileValues = try fileURL.resourceValues(forKeys: [.isExcludedFromBackupKey])
            XCTAssertEqual(
                fileValues.isExcludedFromBackup,
                true,
                "Report file \(fileURL.lastPathComponent) must be excluded from iCloud backup"
            )
        }
    }

    // MARK: - 2. 64 KiB UTF-8 Byte Cap & Multi-Byte UTF-8 Safe Truncation

    func testAtomicStoreEnforces64KiBByteBudgetWithoutSplittingMultiByteUTF8() throws {
        let tempRoot = try makeTempRootDirectory()
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        let storeDir = tempRoot.appendingPathComponent("CrashReports", isDirectory: true)
        let maxBytes = 64 * 1024
        let store = AtomicBoundedCrashStore(
            storeDirectoryProvider: { storeDir },
            config: CrashCaptureConfig(maxReports: 5, maxReportBytes: maxBytes)
        )

        // Mix 4-byte emoji + 3-byte CJK + ASCII exceeding 120 KiB UTF-8.
        let repeatedStack = String(repeating: "0 GoatMobileiOSCore 🚨한글frame\n", count: 4000)
        let hugeReport = makeSampleReport(
            id: "mxcrash-huge",
            timestampMs: 1_700_000_050_000,
            message: String(repeating: "msg-🚀-한-", count: 3000),
            stackTrace: repeatedStack
        )

        let saved = try XCTUnwrap(store.save(hugeReport))
        XCTAssertTrue(saved.truncated)

        let canonicalDir = try XCTUnwrap(store.existingStoreDirectoryURL())
        let fileURL = canonicalDir.appendingPathComponent("crash-mxcrash-huge.json", isDirectory: false)
        let rawData = try Data(contentsOf: fileURL)
        XCTAssertLessThanOrEqual(rawData.count, maxBytes)
        // Valid UTF-8 round-trip proves no scalar was split mid-sequence.
        XCTAssertNotNil(String(data: rawData, encoding: .utf8))

        let reloaded = try XCTUnwrap(store.readReport(id: "mxcrash-huge"))
        XCTAssertTrue(reloaded.truncated)
        XCTAssertEqual(reloaded.id, "mxcrash-huge")

        // Direct boundary check on truncateUTF8Safely with 4-byte emoji scalars.
        let emojis = "🚀🔥✅"
        let truncated5 = CrashRedactor.truncateUTF8Safely(emojis, maxBytes: 5)
        XCTAssertEqual(truncated5, "🚀")
        XCTAssertLessThanOrEqual(truncated5.utf8.count, 5)
        XCTAssertEqual(CrashRedactor.truncateUTF8Safely(emojis, maxBytes: 3), "")
    }

    // MARK: - 3. Strict Report-ID Allowlist & Symlink Containment Guards

    func testReportIdValidationAndSymlinkContainmentFailClosed() throws {
        let invalidIds = [
            "",
            ".",
            "..",
            "../outside",
            "nested/id",
            "back\\slash",
            ".hidden",
            "space id",
            "id\0null",
            String(repeating: "a", count: 65),
        ]
        for badId in invalidIds {
            XCTAssertFalse(CrashReport.isValidReportId(badId), "Should reject invalid ID: \(badId)")
        }
        XCTAssertTrue(CrashReport.isValidReportId("mxcrash-1700000000000-000001"))
        XCTAssertTrue(CrashReport.isValidReportId("A_z-09"))

        let tempRoot = try makeTempRootDirectory()
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        // A. Store directory itself is a symlink -> must fail closed and never write through it.
        let realOutsideDir = tempRoot.appendingPathComponent("outside", isDirectory: true)
        try FileManager.default.createDirectory(at: realOutsideDir, withIntermediateDirectories: true)
        let symlinkStoreDir = tempRoot.appendingPathComponent("CrashReportsLink", isDirectory: true)
        try FileManager.default.createSymbolicLink(at: symlinkStoreDir, withDestinationURL: realOutsideDir)

        let symlinkStore = AtomicBoundedCrashStore(storeDirectoryProvider: { symlinkStoreDir })
        XCTAssertNil(symlinkStore.save(makeSampleReport(id: "blocked-1", timestampMs: 1_700_000_001_000)))
        XCTAssertTrue(symlinkStore.listReports().isEmpty)
        let outsideFiles = try FileManager.default.contentsOfDirectory(atPath: realOutsideDir.path)
        XCTAssertTrue(outsideFiles.isEmpty)

        // B. Symlinked report file inside a real store directory -> must never be read or followed.
        let realStoreDir = tempRoot.appendingPathComponent("RealCrashReports", isDirectory: true)
        let store = AtomicBoundedCrashStore(storeDirectoryProvider: { realStoreDir })
        let legit = makeSampleReport(id: "legit-1", timestampMs: 1_700_000_002_000)
        XCTAssertNotNil(store.save(legit))

        let outsideSecretFile = realOutsideDir.appendingPathComponent("secret.json", isDirectory: false)
        let fakeReportData = try XCTUnwrap(makeSampleReport(id: "linked-id", timestampMs: 1_700_000_009_000).encodeJSONData())
        try fakeReportData.write(to: outsideSecretFile)

        let canonicalRealDir = try XCTUnwrap(store.existingStoreDirectoryURL())
        let symlinkedReport = canonicalRealDir.appendingPathComponent("crash-linked-id.json", isDirectory: false)
        try FileManager.default.createSymbolicLink(at: symlinkedReport, withDestinationURL: outsideSecretFile)

        XCTAssertNil(store.readReport(id: "linked-id"))
        XCTAssertEqual(store.listReports().map(\.id), ["legit-1"])
        // Attempting to save over a pre-planted symlink must fail closed.
        XCTAssertNil(store.save(makeSampleReport(id: "linked-id", timestampMs: 1_700_000_010_000)))
    }

    // MARK: - 4. Corrupt, Oversized, Wrong-Schema & Stale-Temp Resilience

    func testCorruptOversizedAndWrongSchemaFilesAreSkippedAndCleanedUp() throws {
        let tempRoot = try makeTempRootDirectory()
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        let storeDir = tempRoot.appendingPathComponent("CrashReports", isDirectory: true)
        let store = AtomicBoundedCrashStore(
            storeDirectoryProvider: { storeDir },
            config: CrashCaptureConfig(maxReports: 5, maxReportBytes: 8 * 1024)
        )

        XCTAssertNotNil(store.save(makeSampleReport(id: "good-1", timestampMs: 1_700_000_001_000)))
        let canonicalDir = try XCTUnwrap(store.existingStoreDirectoryURL())

        // Plant corrupt JSON, empty file, oversized file, wrong schemaVersion, mismatched ID, and stale .tmp.
        try Data("{not valid json".utf8).write(
            to: canonicalDir.appendingPathComponent("crash-corrupt.json", isDirectory: false)
        )
        try Data().write(
            to: canonicalDir.appendingPathComponent("crash-empty.json", isDirectory: false)
        )
        try Data(repeating: 0x41, count: 16 * 1024).write(
            to: canonicalDir.appendingPathComponent("crash-oversized.json", isDirectory: false)
        )
        let wrongSchema = CrashReport(
            schemaVersion: 99,
            id: "wrong-schema",
            timestampMs: 1_700_000_005_000,
            kind: .metricKitCrash,
            title: "Crash",
            message: "msg",
            stackTrace: "",
            appVersion: "1.0.0",
            appBuild: "7"
        )
        try XCTUnwrap(wrongSchema.encodeJSONData()).write(
            to: canonicalDir.appendingPathComponent("crash-wrong-schema.json", isDirectory: false)
        )
        let mismatched = makeSampleReport(id: "actual-id", timestampMs: 1_700_000_006_000)
        try XCTUnwrap(mismatched.encodeJSONData()).write(
            to: canonicalDir.appendingPathComponent("crash-filename-id.json", isDirectory: false)
        )
        try Data("partial".utf8).write(
            to: canonicalDir.appendingPathComponent(".stale.1234.tmp", isDirectory: false)
        )

        // Reads must skip corrupt/oversized/wrong-schema files and reject mismatched filename-vs-id.
        XCTAssertNil(store.readReport(id: "corrupt"))
        XCTAssertNil(store.readReport(id: "empty"))
        XCTAssertNil(store.readReport(id: "oversized"))
        XCTAssertNil(store.readReport(id: "wrong-schema"))
        XCTAssertNil(store.readReport(id: "filename-id"))
        XCTAssertEqual(store.readReport(id: "good-1")?.id, "good-1")
        XCTAssertEqual(store.listReports().map(\.id), ["good-1"])

        // Next save triggers cleanup of corrupt JSON, mismatched-ID files, and stale temp files.
        XCTAssertNotNil(store.save(makeSampleReport(id: "good-2", timestampMs: 1_700_000_010_000)))
        XCTAssertEqual(store.listReports().map(\.id), ["good-2", "good-1"])
        XCTAssertFalse(FileManager.default.fileExists(atPath: canonicalDir.appendingPathComponent("crash-corrupt.json").path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: canonicalDir.appendingPathComponent("crash-oversized.json").path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: canonicalDir.appendingPathComponent("crash-filename-id.json").path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: canonicalDir.appendingPathComponent(".stale.1234.tmp").path))
    }

    // MARK: - 5. Redaction-First Scrubber (Secrets, Paths, JSON Escapes, Frame Preservation, Idempotency)

    func testCrashRedactorScrubsAllSecretClassesAndPathsWhilePreservingStackFrames() {
        XCTAssertFalse(CrashRedactor.hasCompilationFailure)

        let rawText = """
        0 GoatMobileiOSCore 0x0000000104a1b2c0 CrashCaptureManager.ingestDiagnostics(_:) + 48
        1 GoatMobileiOSCore 0x0000000104a1b300 TokenManager.refresh(code:) + 24
        2 Foundation 0x000000019b221000 NSRunLoopRun + 120
        HTTP status code: 200 exit code: 1 error code: 500 status_code=200
        Authorization: Bearer ghp_SuperSecretToken1234567890
        Proxy-Authorization: Basic dXNlcjpwYXNzMTIz
        Cookie: session_id=cookie_secret_val; theme=dark
        Set-Cookie: sid=live_cookie_999; HttpOnly
        X-Api-Key: sk-live-secret-9876543210abcdef
        spoofBearer=Bearer [REDACTED]spoof_bearer_tok
        spoofQuery=https://relay.goat.si/cb?token=[REDACTED]spoof_query_val&ok=1
        truncatedJSON={"pair_code": 849201, "code": 774411
        token=ghr_RefreshSecretToken1234567890
        jwt=eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJqdW4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c
        keys=goat_live_secret999 tskey-auth-secret1234 AIzaSyD-ExampleKey123456789012345 AKIAIOSFODNN7EXAMPLE xoxb-1234567890-secret
        url=https://alice:hunter2@relay.goat.si/ws?pen=pen_secret_1&access_token=tok_2#code_verifier=cv_3
        single=https://solo_token_42@relay.goat.si/api
        encoded=https%3A%2F%2Fhost.goat.si%2Fcb%3Ftoken%3Denc_tok_88%26pair_code%3DPC-9911
        pairingUrl=https%3A%2F%2Fpair.goat.si%3Fcode%3DPAIR-777
        {"noiseKey": "noise_secret_abc", "pairCode": "PC-4455", "escaped": "a\\"b"}
        contact=alice.dev@example.com
        local=/Users/alice/Documents/secrets.txt
        iosData=/var/mobile/Containers/Data/Application/11111111-2222-3333-4444-555555555555/Library/Caches/db.sqlite
        iosBundle=/private/var/containers/Bundle/Application/AAAA-BBBB/GOAT.app/GOAT
        escapedPath=\\/Users\\/alice\\/workspace\\/notes.md
        escapedUrl=https:\\/\\/bob:pw99@host.example.com\\/path
        escapedFileUri=file:\\/\\/\\/tmp\\/ephemeral-secret.txt
        uri=file:///Users/alice/private.key
        win=C:\\Users\\alice\\AppData\\Local\\secret.json
        -----BEGIN malformed header without close
        -----BEGIN RSA PRIVATE KEY-----
        MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCSecretKeyBody
        -----END RSA PRIVATE KEY-----
        -----begin ec private key-----
        MHcCAQEEITruncatedPrivateKeyMaterialWithoutEndMarker
        """

        let scrubbed = CrashRedactor.redactText(rawText)

        let forbidden = [
            "ghp_SuperSecretToken1234567890",
            "dXNlcjpwYXNzMTIz",
            "cookie_secret_val",
            "live_cookie_999",
            "sk-live-secret-9876543210abcdef",
            "spoof_bearer_tok",
            "spoof_query_val",
            "849201",
            "774411",
            "ghr_RefreshSecretToken1234567890",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "goat_live_secret999",
            "tskey-auth-secret1234",
            "AIzaSyD-ExampleKey123456789012345",
            "AKIAIOSFODNN7EXAMPLE",
            "xoxb-1234567890-secret",
            "hunter2",
            "pen_secret_1",
            "tok_2",
            "cv_3",
            "solo_token_42",
            "enc_tok_88",
            "PC-9911",
            "PAIR-777",
            "noise_secret_abc",
            "PC-4455",
            "alice.dev@example.com",
            "/Users/alice/Documents/secrets.txt",
            "11111111-2222-3333-4444-555555555555",
            "AAAA-BBBB",
            "notes.md",
            "pw99",
            "ephemeral-secret.txt",
            "private.key",
            "secret.json",
            "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCSecretKeyBody",
            "MHcCAQEEITruncatedPrivateKeyMaterialWithoutEndMarker",
        ]
        for secret in forbidden {
            XCTAssertFalse(scrubbed.contains(secret), "Secret/path leaked after redaction: \(secret)")
        }

        // Stack frames (including Swift parameter labels like `refresh(code:)`) and benign status codes stay intact.
        XCTAssertTrue(scrubbed.contains("0 GoatMobileiOSCore 0x0000000104a1b2c0 CrashCaptureManager.ingestDiagnostics(_:) + 48"))
        XCTAssertTrue(scrubbed.contains("1 GoatMobileiOSCore 0x0000000104a1b300 TokenManager.refresh(code:) + 24"))
        XCTAssertTrue(scrubbed.contains("2 Foundation 0x000000019b221000 NSRunLoopRun + 120"))
        XCTAssertTrue(scrubbed.contains("HTTP status code: 200"))
        XCTAssertTrue(scrubbed.contains("exit code: 1"))
        XCTAssertTrue(scrubbed.contains("error code: 500"))
        XCTAssertTrue(scrubbed.contains("status_code=200"))
        XCTAssertFalse(scrubbed.contains("[REDACTED]]"))
        XCTAssertTrue(scrubbed.contains("spoofQuery=https://relay.goat.si/cb?token=[REDACTED]&ok=1"))
        XCTAssertTrue(scrubbed.contains(CrashRedactor.redactedPrivateKeyMarker))
        XCTAssertTrue(scrubbed.contains(CrashRedactor.redactedJWTMarker))
        XCTAssertTrue(scrubbed.contains(CrashRedactor.redactedEmailMarker))
        XCTAssertTrue(scrubbed.contains(CrashRedactor.redactedPathMarker))

        // Strict idempotency.
        XCTAssertEqual(CrashRedactor.redactText(scrubbed), scrubbed)

        // MetricKit NSJSONSerialization escaped-slash JSON payload scrubbing + prefix-spoofing defense.
        let metricKitJSON = #"{"callStacks":[{"binaryName":"GoatMobileiOSCore","binaryPath":"\/Users\/alice\/DerivedData\/GOAT.app\/GOAT","note":"https:\/\/u:p@relay.goat.si?token=mk_secret_1"}],"access_token":"raw_json_tok","token":"[REDACTED] ghp_SpoofedSecret1234567890"}"#
        let scrubbedJSON = CrashRedactor.redactText(metricKitJSON)
        XCTAssertFalse(scrubbedJSON.contains("alice"))
        XCTAssertFalse(scrubbedJSON.contains("mk_secret_1"))
        XCTAssertFalse(scrubbedJSON.contains("raw_json_tok"))
        XCTAssertFalse(scrubbedJSON.contains("ghp_SpoofedSecret1234567890"))
        XCTAssertTrue(scrubbedJSON.contains("GoatMobileiOSCore"))
        XCTAssertEqual(CrashRedactor.redactText(scrubbedJSON), scrubbedJSON)
    }

    // MARK: - 6. Opt-In Default-Off Gate, Re-Redaction On Export & Clear-All Reverse State

    func testOptInDefaultOffGateMetadataOnlyListingReRedactionAndClearAll() throws {
        let tempRoot = try makeTempRootDirectory()
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        let suiteName = "si.goat.tests.crash.\(UUID().uuidString)"
        let isolatedDefaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { isolatedDefaults.removePersistentDomain(forName: suiteName) }

        let optInStore = UserDefaultsCrashOptInStore(userDefaults: isolatedDefaults)
        let storeDir = tempRoot.appendingPathComponent("CrashReports", isDirectory: true)
        let store = AtomicBoundedCrashStore(storeDirectoryProvider: { storeDir })

        let spyBackend = SpyMetricKitRegistrationBackend()
        let manager = CrashCaptureManager(
            store: store,
            optInStore: optInStore,
            appVersion: "1.0.0",
            appBuild: "7",
            clock: { 1_700_000_100_000 },
            registrationBackend: spyBackend
        )

        // Default opt-in MUST be false.
        XCTAssertFalse(manager.isOptedIn())

        let savedCount = manager.ingestDiagnostics([
            MetricKitDiagnosticEvent(
                kind: .metricKitCrash,
                timestampMs: 1_700_000_100_000,
                title: "Crash SIG(6)",
                message: "terminationReason=Abort token=secret_inline_token",
                callStackTree: #"{"callStacks":[{"frame":"0 GoatMobileiOSCore 0x100","path":"\/Users\/alice\/app"}]}"#,
                appVersion: "1.0.0",
                appBuild: "7",
                osVersion: "iPhone OS 18.2",
                deviceType: "iPhone16,2",
                signalName: "SIG(6)"
            ),
        ])
        XCTAssertEqual(savedCount, 1)

        // listPendingReports() returns metadata-only summaries even while opt-in is false.
        let pending = manager.listPendingReports()
        XCTAssertEqual(pending.count, 1)
        let reportId = try XCTUnwrap(pending.first?.id)
        XCTAssertEqual(pending.first?.kind, .metricKitCrash)
        XCTAssertEqual(pending.first?.title, "Crash SIG(6)")

        // Export MUST be blocked when optIn == false.
        XCTAssertEqual(manager.exportRedactedReport(), .optInRequired)
        XCTAssertEqual(manager.exportRedactedReport(id: reportId), .optInRequired)

        // Simulate a tampered on-disk report containing an unredacted secret to prove export re-redacts.
        let tampered = CrashReport(
            id: "tampered-1",
            timestampMs: 1_700_000_200_000,
            kind: .metricKitCrash,
            title: "Tampered Crash",
            message: "Authorization: Bearer ghp_TamperedDiskSecret9999999",
            stackTrace: "/Users/bob/Desktop/private.pem",
            appVersion: "1.0.0",
            appBuild: "7"
        )
        XCTAssertNotNil(store.save(tampered))

        // Enable opt-in -> export succeeds and re-redacts defense-in-depth.
        manager.setOptIn(true)
        XCTAssertTrue(manager.isOptedIn())

        // Invalid/traversal IDs return .notFound even when opted in.
        XCTAssertEqual(manager.exportRedactedReport(id: "../evil"), .notFound)
        XCTAssertEqual(manager.exportRedactedReport(id: "does-not-exist"), .notFound)

        let exportResult = manager.exportRedactedReport(id: "tampered-1")
        switch exportResult {
        case .exported(let exportedReport, let redactedJSON):
            XCTAssertEqual(exportedReport.id, "tampered-1")
            XCTAssertFalse(redactedJSON.contains("ghp_TamperedDiskSecret9999999"))
            XCTAssertFalse(redactedJSON.contains("/Users/bob/Desktop/private.pem"))
            XCTAssertTrue(redactedJSON.contains(CrashRedactor.redactedMarker))
            XCTAssertTrue(redactedJSON.contains(CrashRedactor.redactedPathMarker))
        default:
            XCTFail("Expected .exported result, got \(exportResult)")
        }

        // Turning opt-in back off re-locks export immediately.
        manager.setOptIn(false)
        XCTAssertEqual(manager.exportRedactedReport(id: "tampered-1"), .optInRequired)

        // Full reverse state: clearAllReports deletes every report.
        let deleted = manager.clearAllReports()
        XCTAssertEqual(deleted, 2)
        XCTAssertTrue(manager.listPendingReports().isEmpty)
        manager.setOptIn(true)
        XCTAssertEqual(manager.exportRedactedReport(), .notFound)
    }

    // MARK: - 7. MetricKit Subscriber Lifecycle, All 4 Diagnostic Kinds & Zero-I/O Startup

    func testMetricKitSubscriberLifecycleAllFourDiagnosticKindsAndAsyncIngestion() async throws {
        let tempRoot = try makeTempRootDirectory()
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        let storeDir = tempRoot.appendingPathComponent("CrashReports", isDirectory: true)
        let store = AtomicBoundedCrashStore(storeDirectoryProvider: { storeDir })
        let optInStore = InMemoryCrashOptInStore()

        let spyBackend = SpyMetricKitRegistrationBackend()
        let manager = CrashCaptureManager(
            store: store,
            optInStore: optInStore,
            appVersion: "1.0.0",
            appBuild: "7",
            clock: { 1_700_000_500_000 },
            registrationBackend: spyBackend
        )

        // Idempotent start/stop must perform zero disk I/O (CrashReports dir still absent).
        XCTAssertFalse(manager.isStarted)
        XCTAssertTrue(manager.start())
        XCTAssertTrue(manager.isStarted)
        XCTAssertTrue(manager.start()) // idempotent second call
        XCTAssertFalse(FileManager.default.fileExists(atPath: storeDir.path))
        XCTAssertEqual(spyBackend.registerCount, 1)
        XCTAssertEqual(spyBackend.activeCount, 1)

        manager.stop()
        XCTAssertFalse(manager.isStarted)
        manager.stop() // idempotent second stop
        XCTAssertEqual(spyBackend.unregisterCount, 1)
        XCTAssertEqual(spyBackend.activeCount, 0)

        // Re-starting after stop must cleanly re-register.
        XCTAssertTrue(manager.start())
        XCTAssertEqual(spyBackend.registerCount, 2)
        XCTAssertEqual(spyBackend.activeCount, 1)

        // Deliver all 4 MetricKit diagnostic kinds through the registered callback path.
        let events: [MetricKitDiagnosticEvent] = [
            MetricKitDiagnosticEvent(
                kind: .metricKitCrash,
                timestampMs: 1_700_000_501_000,
                title: "Crash SIG(11)",
                message: "terminationReason=EXC_BAD_ACCESS",
                callStackTree: #"{"callStacks":[{"frame":"crash_frame"}]}"#,
                appVersion: "1.0.0",
                appBuild: "7",
                signalName: "SIG(11)"
            ),
            MetricKitDiagnosticEvent(
                kind: .metricKitHang,
                timestampMs: 1_700_000_502_000,
                title: "Main Thread Hang (2.450s)",
                message: "hangDuration=2.450s",
                callStackTree: #"{"callStacks":[{"frame":"hang_frame"}]}"#,
                appVersion: "1.0.0",
                appBuild: "7"
            ),
            MetricKitDiagnosticEvent(
                kind: .metricKitCPUException,
                timestampMs: 1_700_000_503_000,
                title: "CPU Exception",
                message: "totalCPUTime=95.200s; totalSampledTime=120.000s",
                callStackTree: #"{"callStacks":[{"frame":"cpu_frame"}]}"#,
                appVersion: "1.0.0",
                appBuild: "7"
            ),
            MetricKitDiagnosticEvent(
                kind: .metricKitDiskWriteException,
                timestampMs: 1_700_000_504_000,
                title: "Disk Write Exception",
                message: "totalWritesCaused=1073741824B",
                callStackTree: #"{"callStacks":[{"frame":"disk_frame"}]}"#,
                appVersion: "1.0.0",
                appBuild: "7"
            ),
        ]

        spyBackend.simulateDelivery(events)
        let summaries = manager.listPendingReports()
        XCTAssertEqual(summaries.count, 4)
        XCTAssertEqual(
            summaries.map(\.kind),
            [
                .metricKitDiskWriteException,
                .metricKitCPUException,
                .metricKitHang,
                .metricKitCrash,
            ]
        )

        // Verify off-thread async ingestion path completes and persists cleanly.
        let persistedCount: Int = await withCheckedContinuation { continuation in
            manager.ingestDiagnosticsAsync([
                MetricKitDiagnosticEvent(
                    kind: .uncaughtDiagnostic,
                    timestampMs: 1_700_000_505_000,
                    title: "Async Diagnostic",
                    message: "password=super_secret_async",
                    callStackTree: "0 GoatMobileiOSCore 0x200 asyncFrame + 12",
                    appVersion: "1.0.0",
                    appBuild: "7"
                ),
            ]) { persisted in
                continuation.resume(returning: persisted)
            }
        }
        XCTAssertEqual(persistedCount, 1)

        let afterAsync = manager.listPendingReports()
        XCTAssertEqual(afterAsync.count, 5)
        XCTAssertEqual(afterAsync.first?.kind, .uncaughtDiagnostic)

        manager.setOptIn(true)
        if case .exported(_, let json) = manager.exportRedactedReport() {
            XCTAssertFalse(json.contains("super_secret_async"))
            XCTAssertTrue(json.contains("0 GoatMobileiOSCore 0x200 asyncFrame + 12"))
        } else {
            XCTFail("Expected exported async diagnostic report")
        }

        manager.stop()
        XCTAssertEqual(spyBackend.activeCount, 0)
    }
}
