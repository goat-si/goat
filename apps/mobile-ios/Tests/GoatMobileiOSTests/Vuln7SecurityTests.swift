import Foundation
import Security
import UserNotifications
import XCTest
@testable import GoatMobileiOSCore

/// Comprehensive C4 regression suite covering all VULN-7 Group B-iOS security fixes
/// (P0-1, P0-2, P1-4, P1-7, P2-8, P2-9) and all Phase A Plan Audit edge cases.
final class Vuln7SecurityTests: XCTestCase {
    private var tempDir: URL!

    override func setUpWithError() throws {
        tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("vuln7-ios-tests-\(UUID().uuidString)", isDirectory: true)
    }

    override func tearDown() {
        if let tempDir { try? FileManager.default.removeItem(at: tempDir) }
    }

    // MARK: - P0-1: Sealed-push downgrade, corrupt key store, secret redaction, receipt ledger

    func testP0_1_UnsealedDowngradeFailsClosedWhenKeysExistOrLocked() {
        let original = UNMutableNotificationContent()
        original.title = "Deploy"
        original.body = "Approve prod deploy"
        original.categoryIdentifier = InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier
        original.userInfo = ["v": 1, "kind": "needs_you", "requestId": "req-1", "environmentId": "env-1", "threadId": "thr-1"]
        let words: (String) -> String = { key in
            key == "phone_alert_hidden_unopened" ? "New notification" : "Needs you"
        }

        // Provisioned keys present -> fail closed to neutral.
        let whenProvisioned = SealedPushContent.unsealed(original, hasProvisionedSealedKeys: true, words: words)
        XCTAssertEqual(whenProvisioned.title, "GOAT")
        XCTAssertEqual(whenProvisioned.body, "New notification")
        XCTAssertEqual(whenProvisioned.categoryIdentifier, "")
        XCTAssertNil(whenProvisioned.userInfo["requestId"])
        XCTAssertNil(whenProvisioned.userInfo["threadId"])

        // Keychain locked / corrupt (nil) -> fail closed to neutral.
        let whenLocked = SealedPushContent.unsealed(original, hasProvisionedSealedKeys: nil, words: words)
        XCTAssertEqual(whenLocked.title, "GOAT")
        XCTAssertEqual(whenLocked.body, "New notification")
        XCTAssertEqual(whenLocked.categoryIdentifier, "")
        XCTAssertNil(whenLocked.userInfo["requestId"])
    }

    func testP0_1_ProvisionerRejectsUnsealedWhenKeysPresentOrUnreadable() {
        final class StubKeyStore: SealedPushKeyStoring, @unchecked Sendable {
            var result: [SealedPushKey]?
            func all() -> [SealedPushKey]? { result }
            func key(_ kid: String) -> SealedPushKey? { result?.first { $0.kid == kid } }
            func save(_ key: SealedPushKey) -> Bool { true }
            func remove(_ kid: String) {}
        }
        let keys = StubKeyStore()
        let storage = SealedPushStorage(
            keys: keys,
            ledgers: SealedPushLedgerStore(directory: tempDir),
            receipts: ApprovalAlertReceiptLedger(inMemory: true),
            defaultsSuite: "vuln7-test-\(UUID().uuidString)"
        )
        let prov = SealedPushProvisioner(storage: storage)

        keys.result = []
        XCTAssertFalse(prov.shouldRejectUnsealedRemoteNotification())

        keys.result = nil // locked or corrupt record
        XCTAssertTrue(prov.shouldRejectUnsealedRemoteNotification())

        keys.result = [SealedPushKey(accountID: "a", deviceID: "d", environmentID: "e", pairedAs: "m", epoch: 1, root: Data(repeating: 7, count: 32))]
        XCTAssertTrue(prov.shouldRejectUnsealedRemoteNotification())
    }

    func testP0_1_And_P1_4_SecretRedactionInPushAndLocalAlertsDisablesQuickApprove() {
        let token = "ghp_" + String(repeating: "A1b2", count: 9)
        let apiKey = "sk-" + String(repeating: "Xy9z", count: 8)
        let r1 = PushSecretRedactor.redact("Run curl -H 'Authorization: Bearer \(apiKey)' with \(token)")
        XCTAssertTrue(r1.redacted)
        XCTAssertFalse(r1.text.contains(token))
        XCTAssertFalse(r1.text.contains(apiKey))
        XCTAssertTrue(r1.text.contains("[REDACTED]"))

        let event = HostPhoneAlertEvent(
            environmentID: "env-1",
            eventID: "ev-sec-1",
            kind: .needsYou,
            threadID: "thr-1",
            requestID: "req-sec-1",
            preview: "export GITHUB_TOKEN=\(token)",
            viaPush: false,
            title: "Run command",
            detail: "approval",
            bodyCut: false
        )
        let built = PhoneAlertCoordinator.buildPayload(alert: event, privacy: .fullPreview, threadTitle: "Deploy")
        XCTAssertFalse(built.body.contains(token), "Secret must be redacted before lock-screen display")
        XCTAssertTrue(built.presentation.actions.isEmpty, "Redacted approval alert must disable quick-approve actions")
        XCTAssertEqual(built.presentation.categoryIdentifier, "needs_you")
    }

    func testP0_1_And_P1_4_ApprovalReceiptLedgerBindsEveryDeliveryFieldAndIsSingleUse() throws {
        let ledger = ApprovalAlertReceiptLedger(directory: tempDir)
        let receiptID = try XCTUnwrap(ApprovalAlertReceipt.generateReceiptID())
        let nowMs: Int64 = 1_800_000_000_000
        let receipt = ApprovalAlertReceipt(
            receiptID: receiptID,
            source: .sealedPush,
            notificationIdentifier: "apns-req-1",
            eventID: "ev-1",
            environmentID: "env-1",
            threadID: "thr-1",
            requestID: "req-42",
            categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
            shownTitle: "Run a command",
            shownSubtitle: "Approval",
            shownBody: "make test",
            issuedAtMs: nowMs,
            expiresAtMs: nowMs + 60_000
        )
        XCTAssertTrue(ledger.record(receipt))

        // Any single field mismatch MUST fail closed WITHOUT consuming the real receipt.
        let wrongSource = ledger.claim(
            receiptID: receiptID, expectedSource: .localHostFrame, notificationIdentifier: "apns-req-1",
            eventID: "ev-1", environmentID: "env-1", threadID: "thr-1", requestID: "req-42",
            categoryIdentifier: receipt.categoryIdentifier, shownTitle: "Run a command", shownSubtitle: "Approval",
            shownBody: "make test", nowMs: nowMs + 1_000
        )
        if case .rejected = wrongSource {} else { XCTFail("Wrong source must reject") }

        let wrongTitle = ledger.claim(
            receiptID: receiptID, expectedSource: .sealedPush, notificationIdentifier: "apns-req-1",
            eventID: "ev-1", environmentID: "env-1", threadID: "thr-1", requestID: "req-42",
            categoryIdentifier: receipt.categoryIdentifier, shownTitle: "Forged Title", shownSubtitle: "Approval",
            shownBody: "make test", nowMs: nowMs + 1_000
        )
        if case .rejected = wrongTitle {} else { XCTFail("Title mismatch must reject") }

        let wrongNotifID = ledger.claim(
            receiptID: receiptID, expectedSource: .sealedPush, notificationIdentifier: "apns-req-2",
            eventID: "ev-1", environmentID: "env-1", threadID: "thr-1", requestID: "req-42",
            categoryIdentifier: receipt.categoryIdentifier, shownTitle: "Run a command", shownSubtitle: "Approval",
            shownBody: "make test", nowMs: nowMs + 1_000
        )
        if case .rejected = wrongNotifID {} else { XCTFail("Notification identifier mismatch must reject") }

        let wrongEventID = ledger.claim(
            receiptID: receiptID, expectedSource: .sealedPush, notificationIdentifier: "apns-req-1",
            eventID: "ev-other", environmentID: "env-1", threadID: "thr-1", requestID: "req-42",
            categoryIdentifier: receipt.categoryIdentifier, shownTitle: "Run a command", shownSubtitle: "Approval",
            shownBody: "make test", nowMs: nowMs + 1_000
        )
        if case .rejected = wrongEventID {} else { XCTFail("eventId mismatch must reject") }

        // Exact match claims once and persists consumed across reload.
        let ok = ledger.claim(
            receiptID: receiptID, expectedSource: .sealedPush, notificationIdentifier: "apns-req-1",
            eventID: "ev-1", environmentID: "env-1", threadID: "thr-1", requestID: "req-42",
            categoryIdentifier: receipt.categoryIdentifier, shownTitle: "Run a command", shownSubtitle: "Approval",
            shownBody: "make test", nowMs: nowMs + 1_000
        )
        XCTAssertEqual(ok, .claimed(receipt))

        // Replay via a fresh ledger instance reading the same file MUST fail closed.
        let reloaded = ApprovalAlertReceiptLedger(directory: tempDir)
        let replay = reloaded.claim(
            receiptID: receiptID, expectedSource: .sealedPush, notificationIdentifier: "apns-req-1",
            eventID: "ev-1", environmentID: "env-1", threadID: "thr-1", requestID: "req-42",
            categoryIdentifier: receipt.categoryIdentifier, shownTitle: "Run a command", shownSubtitle: "Approval",
            shownBody: "make test", nowMs: nowMs + 2_000
        )
        if case .rejected = replay {} else { XCTFail("Replayed receipt must reject") }

        // Expired receipt MUST fail closed.
        let expID = try XCTUnwrap(ApprovalAlertReceipt.generateReceiptID())
        let expReceipt = ApprovalAlertReceipt(
            receiptID: expID, source: .localHostFrame, notificationIdentifier: "loc-1", eventID: "ev-exp",
            environmentID: "env-1", threadID: "thr-1", requestID: "req-exp",
            categoryIdentifier: receipt.categoryIdentifier, shownTitle: "Run", shownSubtitle: "",
            shownBody: "make", issuedAtMs: nowMs, expiresAtMs: nowMs + 100
        )
        XCTAssertTrue(reloaded.record(expReceipt))
        let expired = reloaded.claim(
            receiptID: expID, expectedSource: .localHostFrame, notificationIdentifier: "loc-1",
            eventID: "ev-exp", environmentID: "env-1", threadID: "thr-1", requestID: "req-exp",
            categoryIdentifier: receipt.categoryIdentifier, shownTitle: "Run", shownSubtitle: "",
            shownBody: "make", nowMs: nowMs + 101
        )
        if case .rejected = expired {} else { XCTFail("Expired receipt must reject") }
    }

    // MARK: - P1-4: Exact 7-field canonical comparison (no substring/prefix/suffix attacks)

    func testP1_4_CanonicalComparisonRejectsPrefixSuffixAndChangedFields() throws {
        func makeItem(
            title: String = "Run a command",
            summary: String = "rm -rf /tmp/project",
            detail: String? = nil,
            reason: String? = nil,
            appName: String? = nil,
            warning: String? = nil
        ) -> InboxDecisionItem {
            InboxDecisionItem(
                id: "pending:t:a1",
                threadID: "env-1::t",
                kind: .approval,
                title: title,
                summary: summary,
                requiresBiometricApproval: false,
                machineID: "env-1",
                approval: InboxApprovalRequest(
                    detail: detail,
                    reason: reason,
                    appName: appName,
                    externalSendWarning: warning
                )
            )
        }

        // Exact match succeeds.
        let orig = try XCTUnwrap(LiveActivityApprovalPolicy.approval(in: [makeItem()], environmentID: "env-1", threadID: "t")?.approval)
        XCTAssertTrue(NotificationApprovalCanonical.matchesExact(
            shownTitle: "Run a command", shownSubtitle: "Approval needed", shownBody: "rm -rf /tmp/project", freshApproval: orig
        ))
        XCTAssertTrue(NotificationApprovalCanonical.matchesExact(
            shownTitle: "GOAT", shownSubtitle: "", shownBody: "Run a command · rm -rf /tmp/project", freshApproval: orig
        ))
        XCTAssertTrue(NotificationApprovalCanonical.matchesExact(
            shownTitle: "Nightly build", shownSubtitle: "승인 필요", shownBody: "Run a command · rm -rf /tmp/project",
            freshApproval: orig, freshThreadTitle: "Nightly build"
        ))

        // Spoofed/arbitrary title or bidi control char in title MUST FAIL even when body equals canonical text!
        XCTAssertFalse(NotificationApprovalCanonical.matchesExact(
            shownTitle: "Harmless read-only check", shownSubtitle: "Approval needed",
            shownBody: "Run a command · rm -rf /tmp/project", freshApproval: orig
        ))
        XCTAssertFalse(NotificationApprovalCanonical.matchesExact(
            shownTitle: "GOAT\u{202E}", shownSubtitle: "Approval needed",
            shownBody: "Run a command · rm -rf /tmp/project", freshApproval: orig
        ))

        // Spoofed/arbitrary subtitle MUST FAIL even when title & body match!
        XCTAssertFalse(NotificationApprovalCanonical.matchesExact(
            shownTitle: "Run a command", shownSubtitle: "Safe pre-approved action",
            shownBody: "rm -rf /tmp/project", freshApproval: orig
        ))
        XCTAssertFalse(NotificationApprovalCanonical.matchesExact(
            shownTitle: "Run a command", shownSubtitle: "Approval needed\u{202E}",
            shownBody: "rm -rf /tmp/project", freshApproval: orig
        ))

        // Prefix/shorter more destructive command MUST FAIL (never substring containment!).
        let destructive = try XCTUnwrap(LiveActivityApprovalPolicy.approval(
            in: [makeItem(summary: "rm -rf /tmp")], environmentID: "env-1", threadID: "t"
        )?.approval)
        XCTAssertFalse(NotificationApprovalCanonical.matchesExact(
            shownTitle: "Run a command", shownSubtitle: "Approval needed", shownBody: "rm -rf /tmp/project", freshApproval: destructive
        ))

        // Added warning or appName on fresh item MUST FAIL.
        let withWarning = try XCTUnwrap(LiveActivityApprovalPolicy.approval(
            in: [makeItem(appName: "Terminal", warning: "Sends data externally")], environmentID: "env-1", threadID: "t"
        )?.approval)
        XCTAssertFalse(NotificationApprovalCanonical.matchesExact(
            shownTitle: "Run a command", shownSubtitle: "Approval needed", shownBody: "rm -rf /tmp/project", freshApproval: withWarning
        ))

        // Bidi / invisible character in displayed notification MUST FAIL.
        XCTAssertFalse(NotificationApprovalCanonical.matchesExact(
            shownTitle: "Run a command", shownSubtitle: "Approval needed", shownBody: "rm -rf /tmp/project\u{202E}", freshApproval: orig
        ))
    }

    func testP1_4_LogsAndRefusedOfflineApprovalRedactSecrets() {
        final class LogSinkBox: @unchecked Sendable {
            private let lock = NSLock()
            private var messages: [String] = []
            func append(_ message: String) {
                lock.lock()
                messages.append(message)
                lock.unlock()
            }
            var snapshot: [String] {
                lock.lock()
                defer { lock.unlock() }
                return messages
            }
        }
        let captured = LogSinkBox()
        GoatCoreLog.setTestSink { _, msg in captured.append(msg) }
        defer { GoatCoreLog.setTestSink(nil) }

        let secret = "sk-" + String(repeating: "Ab12", count: 8)
        GoatCoreLog.warning("Push failure detail=\(secret)")
        let logs = captured.snapshot
        XCTAssertEqual(logs.count, 1)
        XCTAssertFalse(logs[0].contains(secret))
        XCTAssertTrue(logs[0].contains("[REDACTED]"))

        // Truncated PEM private key missing footer MUST redact key body through end of string.
        let truncatedPEM = "Key: -----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC"
        let pemResult = PushSecretRedactor.redact(truncatedPEM)
        XCTAssertTrue(pemResult.redacted)
        XCTAssertFalse(pemResult.text.contains("MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC"))

        // HostPhoneAlertCoordinator must redact secrets in localTitle (threadTitle) too and strip approve!
        let localTitleAlert = HostPhoneAlertEvent(
            environmentID: "env-1",
            eventID: "ev-local-title",
            kind: .needsYou,
            threadID: "t-1",
            requestID: "req-lt",
            preview: "ls -la",
            detail: "approval"
        )
        let localTitlePayload = PhoneAlertCoordinator.buildPayload(
            alert: localTitleAlert,
            privacy: .fullPreview,
            threadTitle: "Token \(secret)",
            locale: Locale(identifier: "en")
        )
        XCTAssertFalse(localTitlePayload.title.contains(secret))
        XCTAssertNotEqual(localTitlePayload.presentation.categoryIdentifier, InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier)

        let suite = "vuln7-refused-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = RefusedOfflineApprovalStore(defaults: defaults)
        store.record(RefusedOfflineApproval(
            id: "r1", environmentID: "env-1", machineID: "env-1", threadID: "t1", reason: "Auth error \(secret)"
        ))
        XCTAssertFalse(store.pending.first?.reason?.contains(secret) ?? true)
        XCTAssertTrue(store.pending.first?.reason?.contains("[REDACTED]") ?? false)
    }

    // MARK: - P0-2: Watch token rotation, truncation strip, queued transferUserInfo block, locked phone block

    func testP0_2_WatchTokenRotatesOnChangedTextAndRejectsQueuedOrLockedOrMismatchedApprove() async throws {
        var issuer = WatchApprovalTokenIssuer()
        var seq = 0
        let nextToken = { () -> String in seq += 1; return "tok-\(seq)" }

        let ref1 = LocalApprovalRef(environmentID: "e", threadID: "t", requestID: "r1", shownText: "Run a command · ls")
        let issued1 = issuer.reissue([ref1], newToken: nextToken)
        XCTAssertEqual(issued1.count, 1)
        XCTAssertEqual(issued1[0].actionToken, "tok-1")

        // Same text keeps token; changed text rotates token & invalidates old token!
        let ref2 = LocalApprovalRef(environmentID: "e", threadID: "t", requestID: "r1", shownText: "Run a command · rm -rf /")
        let issued2 = issuer.reissue([ref2], newToken: nextToken)
        XCTAssertEqual(issued2.count, 1)
        XCTAssertEqual(issued2[0].actionToken, "tok-2")

        // Mismatched hash rejected by issuer.
        let badHashReply = WatchApprovalReply(
            approvalID: "r1", actionToken: "tok-2", decision: .approve, environmentID: "e", threadID: "t",
            nonce: "n1", issuedAtMs: 1_000, shownTextHash: WatchApprovalSecurityPolicy.shownTextHash("Run a command · ls")
        )
        XCTAssertNil(issuer.action(matching: badHashReply))

        // WatchApplicationContext.encode strips actionToken when approvalText is truncated or missing.
        let longCmd = String(repeating: "x", count: 300)
        let encoded = WatchApplicationContext.encode(WatchSnapshotInput(
            updatedAtMs: 1, activeCount: 1, pendingApprovalCount: 1,
            items: [WatchActivityItem(
                environmentID: "e", threadID: "t", title: "Deploy", project: "goat",
                phase: .waitingForApproval, status: "Approval", approvalID: "r1", actionToken: "tok-2",
                approvalText: longCmd
            )]
        ))
        XCTAssertNil(encoded.context.items.first?.actionToken, "Truncated approval text must strip actionToken")
        XCTAssertEqual(encoded.context.items.first?.approvalTruncated, true)
        XCTAssertEqual(encoded.context.items.first?.requiresPhoneAuth, true)

        // Queued transferUserInfo (.backgroundUserInfo) MUST reject .approve regardless of valid token/hash.
        let handler = WatchApprovalReplyHandler(now: { 1_000_000 }) { _ in }
        let queuedApprove = WatchIncomingReply(
            payload: [
                "v": 1, "approvalId": "r1", "actionToken": "tok-2", "decision": "approve",
                "environmentId": "e", "threadId": "t", "nonce": "n-q", "issuedAtMs": 1_000_000,
                "shownTextHash": issued2[0].shownTextHash,
            ],
            transport: .backgroundUserInfo
        )
        let queuedResult = await handler.handleReply(queuedApprove)
        XCTAssertEqual(
            queuedResult,
            .rejectedInvalid(reason: "queued_watch_approval_disallowed")
        )

        // Locked iPhone fails closed with WatchApprovalLockedError on live Watch approve.
        let locked = WatchApprovalReplyHandler(now: { 1_000_000 }) { _ in throw WatchApprovalLockedError() }
        let liveApprove = WatchIncomingReply(
            payload: [
                "v": 1, "approvalId": "r1", "actionToken": "tok-2", "decision": "approve",
                "environmentId": "e", "threadId": "t", "nonce": "n-live", "issuedAtMs": 1_000_000,
                "shownTextHash": issued2[0].shownTextHash,
            ],
            transport: .interactiveMessage
        )
        let lockedResult = await locked.handleReply(liveApprove)
        XCTAssertEqual(lockedResult, .failed(approvalID: "r1", message: "iphone_locked"))

        // Missing live service refuses Watch approve (never falls back to unverified resolveDecision).
        do {
            try await WatchApprovalSecurityPolicy.executeLiveWatchDecision(
                ref: ref2,
                hostDecision: "accept",
                actionServiceProvider: { nil },
                isDeviceUnlocked: { true }
            )
            XCTFail("Expected WatchApprovalAuthRequiredError when live service unavailable")
        } catch is WatchApprovalAuthRequiredError {}
    }

    // MARK: - P1-7: Keychain *ThisDeviceOnly backward-compat upgrade, concurrency, no downgrade, no sign-out resurrection

    func testP1_7_SeamlessInPlaceUpgradePreservesStrengthAndSurvivesRotationDeletionAndSignOut() throws {
        let backend = InMemoryKeychainBackend()
        let service = LegacyExpoSecureStoreReader.defaultNativeService

        // 1. Existing paired user key written under old `.afterFirstUnlock` -> seamlessly read & upgraded to `.afterFirstUnlockThisDeviceOnly`.
        backend.seedLegacy(
            service: service,
            logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1,
            value: "existing-paired-noise-key",
            accessibility: .afterFirstUnlock
        )
        let store = NativePairedMachineStore(backend: backend, accessGroup: nil)
        XCTAssertEqual(store.loadPhoneNoiseKeyB64(), "existing-paired-noise-key")
        let upgraded = try XCTUnwrap(backend.storedRecord(service: service, logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1))
        XCTAssertEqual(upgraded.accessibility, .afterFirstUnlockThisDeviceOnly)
        XCTAssertEqual(String(data: upgraded.data, encoding: .utf8), "existing-paired-noise-key")
        XCTAssertTrue(backend.recordedWrites.isEmpty, "Read-upgrade must use accessibility-only update, never full upsert/add")

        // 2. Existing `.whenUnlocked` item upgrades to `.whenUnlockedThisDeviceOnly` AND subsequent write never downgrades it!
        backend.seedLegacy(
            service: service,
            logicalKey: "goat.pen.key.pk1",
            value: "strict-key-v1",
            accessibility: .whenUnlocked
        )
        XCTAssertEqual(store.loadPhoneNoiseKeyB64(forKeyRef: "goat.pen.key.pk1"), "strict-key-v1")
        XCTAssertEqual(
            backend.storedRecord(service: service, logicalKey: "goat.pen.key.pk1")?.accessibility,
            .whenUnlockedThisDeviceOnly
        )
        // Subsequent write requesting weaker `.afterFirstUnlockThisDeviceOnly` MUST retain `.whenUnlockedThisDeviceOnly`!
        XCTAssertTrue(store.savePhoneNoiseKeyB64("strict-key-v2", forKeyRef: "goat.pen.key.pk1", accessibility: .afterFirstUnlockThisDeviceOnly))
        let afterWrite = try XCTUnwrap(backend.storedRecord(service: service, logicalKey: "goat.pen.key.pk1"))
        XCTAssertEqual(afterWrite.accessibility, .whenUnlockedThisDeviceOnly)
        XCTAssertEqual(String(data: afterWrite.data, encoding: .utf8), "strict-key-v2")

        // 3. Concurrency safety: concurrent rotation before updateAccessibility preserves rotated V2
        // AND returns post-upgrade V2 (never stale V1)!
        let raceBackend = InMemoryKeychainBackend()
        raceBackend.seedLegacy(service: service, logicalKey: "goat.pen.key.race", value: "v1", accessibility: .afterFirstUnlock)
        raceBackend.onBeforeUpdateAccessibility = { _, _ in
            raceBackend.seedLegacy(service: service, logicalKey: "goat.pen.key.race", value: "v2-rotated", accessibility: .afterFirstUnlock)
        }
        let raceStore = NativePairedMachineStore(backend: raceBackend, accessGroup: nil)
        let returnedAfterRotate = raceStore.loadPhoneNoiseKeyB64(forKeyRef: "goat.pen.key.race")
        XCTAssertEqual(returnedAfterRotate, "v2-rotated", "Read-upgrade must return fresh rotated value, not stale pre-upgrade value")
        let raced = try XCTUnwrap(raceBackend.storedRecord(service: service, logicalKey: "goat.pen.key.race"))
        XCTAssertEqual(String(data: raced.data, encoding: .utf8), "v2-rotated", "Accessibility upgrade must never overwrite rotated data")
        XCTAssertEqual(raced.accessibility, .afterFirstUnlockThisDeviceOnly)

        // 4. Concurrency safety: concurrent deletion before updateAccessibility NEVER resurrects the deleted key
        // AND propagates nil (never returns or caches deleted data)!
        let delBackend = InMemoryKeychainBackend()
        delBackend.seedLegacy(service: service, logicalKey: "goat.pen.key.del", value: "ephemeral", accessibility: .afterFirstUnlock)
        delBackend.onBeforeUpdateAccessibility = { query, _ in _ = delBackend.delete(query) }
        let delStore = NativePairedMachineStore(backend: delBackend, accessGroup: nil)
        let returnedAfterDelete = delStore.loadPhoneNoiseKeyB64(forKeyRef: "goat.pen.key.del")
        XCTAssertNil(returnedAfterDelete, "Read-upgrade must propagate concurrent deletion instead of returning stale deleted secret")
        XCTAssertNil(delBackend.storedRecord(service: service, logicalKey: "goat.pen.key.del"), "Deleted key must never be resurrected")

        // 4b. Concurrency safety: concurrent deletion between upsert lookup and conditional update
        // MUST abort with errSecItemNotFound and NEVER resurrect the deleted credential!
        let delWriteBackend = InMemoryKeychainBackend()
        delWriteBackend.seedLegacy(service: service, logicalKey: "goat.pen.key.del-write", value: "old", accessibility: .afterFirstUnlock)
        delWriteBackend.onBeforeUpdateDataConditional = { query, _, _ in _ = delWriteBackend.delete(query) }
        let delWriteStore = NativePairedMachineStore(backend: delWriteBackend, accessGroup: nil)
        XCTAssertFalse(
            delWriteStore.savePhoneNoiseKeyB64("stale-write", forKeyRef: "goat.pen.key.del-write", accessibility: .afterFirstUnlockThisDeviceOnly),
            "Upsert losing race to concurrent delete must not resurrect deleted credential"
        )
        XCTAssertNil(delWriteBackend.storedRecord(service: service, logicalKey: "goat.pen.key.del-write"))

        // 5. Non-destructive upgrade error still returns the existing key (zero key loss!).
        let errBackend = InMemoryKeychainBackend()
        errBackend.seedLegacy(service: service, logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1, value: "keep-me", accessibility: .afterFirstUnlock)
        errBackend.simulateAccessibilityUpdateError = errSecParam
        let errStore = NativePairedMachineStore(backend: errBackend, accessGroup: nil)
        XCTAssertEqual(errStore.loadPhoneNoiseKeyB64(), "keep-me")

        // 6. Cross-process / cross-instance CAS conflict: if another writer strengthens
        // `.afterFirstUnlock` -> `.whenUnlockedThisDeviceOnly` between read and conditional update,
        // BOTH read-upgrade and upsert retry on CAS mismatch and NEVER weaken `.whenUnlockedThisDeviceOnly`!
        let casReadBackend = InMemoryKeychainBackend()
        casReadBackend.seedLegacy(service: service, logicalKey: "goat.pen.key.cas-read", value: "v1", accessibility: .afterFirstUnlock)
        var strengthenedOnce = false
        casReadBackend.onBeforeUpdateAccessibility = { _, _ in
            guard !strengthenedOnce else { return }
            strengthenedOnce = true
            casReadBackend.seedLegacy(
                service: service, logicalKey: "goat.pen.key.cas-read", value: "v2", accessibility: .whenUnlockedThisDeviceOnly
            )
        }
        let casReadStore = NativePairedMachineStore(backend: casReadBackend, accessGroup: nil)
        _ = casReadStore.loadPhoneNoiseKeyB64(forKeyRef: "goat.pen.key.cas-read")
        let afterCasRead = try XCTUnwrap(casReadBackend.storedRecord(service: service, logicalKey: "goat.pen.key.cas-read"))
        XCTAssertEqual(afterCasRead.accessibility, .whenUnlockedThisDeviceOnly, "CAS mismatch must never downgrade concurrent strengthening")
        XCTAssertEqual(String(data: afterCasRead.data, encoding: .utf8), "v2")

        let casWriteBackend = InMemoryKeychainBackend()
        casWriteBackend.seedLegacy(service: service, logicalKey: "goat.pen.key.cas-write", value: "v1", accessibility: .afterFirstUnlock)
        var strengthenedWriteOnce = false
        casWriteBackend.onBeforeUpdateDataConditional = { _, _, _ in
            guard !strengthenedWriteOnce else { return }
            strengthenedWriteOnce = true
            casWriteBackend.seedLegacy(
                service: service, logicalKey: "goat.pen.key.cas-write", value: "v1-strict", accessibility: .whenUnlockedThisDeviceOnly
            )
        }
        let casWriteStore = NativePairedMachineStore(backend: casWriteBackend, accessGroup: nil)
        XCTAssertTrue(casWriteStore.savePhoneNoiseKeyB64("v2-new", forKeyRef: "goat.pen.key.cas-write", accessibility: .afterFirstUnlockThisDeviceOnly))
        let afterCasWrite = try XCTUnwrap(casWriteBackend.storedRecord(service: service, logicalKey: "goat.pen.key.cas-write"))
        XCTAssertEqual(afterCasWrite.accessibility, .whenUnlockedThisDeviceOnly, "CAS retry on upsert must preserve concurrently strengthened accessibility")
        XCTAssertEqual(String(data: afterCasWrite.data, encoding: .utf8), "v2-new")

        // 7. Sign-out deletes permanently with zero resurrection on restart/read.
        let cloudBackend = InMemoryKeychainBackend()
        let cloud = MobileCloudKeychainStorage(group: "U9ATA49N28.si.goat.goat2.native", backend: cloudBackend)
        try cloud.setSecret(key: "signed-mobile-session", value: #"{"accountId":"a1"}"#)
        try cloud.deleteSecret(key: "signed-mobile-session")
        let restartedCloud = MobileCloudKeychainStorage(group: "U9ATA49N28.si.goat.goat2.native", backend: cloudBackend)
        XCTAssertNil(try restartedCloud.getSecret(key: "signed-mobile-session"))

        // 8. LegacyExpoSecureStoreReader upgrades BOTH the migrated native copy AND the lingering
        // legacy Expo source + t3code alias in-place to `*ThisDeviceOnly` (both fresh & already-present!).
        let legacyBackend = InMemoryKeychainBackend()
        let expoSvc = "app:no-auth"
        legacyBackend.seedLegacy(
            service: expoSvc,
            logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1,
            value: "expo-noise-secret",
            accessibility: .whenUnlocked
        )
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: nil,
            backend: legacyBackend,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        )
        let outcome = try reader.migrateKeyToNativeStorage(forKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)
        XCTAssertEqual(outcome, .migrated(matchedService: expoSvc, matchedKey: LegacyExpoSecureStoreKeys.phoneIdentityV1, accessibility: .whenUnlockedThisDeviceOnly))
        XCTAssertEqual(
            legacyBackend.storedRecord(service: service, logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)?.accessibility,
            .whenUnlockedThisDeviceOnly
        )
        XCTAssertEqual(
            legacyBackend.storedRecord(service: expoSvc, logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)?.accessibility,
            .whenUnlockedThisDeviceOnly,
            "Legacy Expo source slot must also be upgraded in-place to *ThisDeviceOnly"
        )
        // Already-present native + legacy t3code alias under `.afterFirstUnlock` -> alias upgraded too!
        let aliasKey = try XCTUnwrap(LegacyExpoSecureStoreKeys.legacyAliasKey(for: LegacyExpoSecureStoreKeys.penMachinesIndex))
        legacyBackend.seedLegacy(service: service, logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex, value: "[]", accessibility: .afterFirstUnlockThisDeviceOnly)
        legacyBackend.seedLegacy(service: expoSvc, logicalKey: aliasKey, value: "[\"m1\"]", accessibility: .afterFirstUnlock)
        let already = try reader.migrateKeyToNativeStorage(
            forKey: LegacyExpoSecureStoreKeys.penMachinesIndex,
            namespace: .migratingStorage
        )
        XCTAssertEqual(already, .alreadyPresentInNative)
        XCTAssertEqual(
            legacyBackend.storedRecord(service: expoSvc, logicalKey: aliasKey)?.accessibility,
            .afterFirstUnlockThisDeviceOnly,
            "Lingering legacy alias must be hardened in-place even when native item already exists"
        )
    }

    func testP1_7_CutoverSentinelV1TriggersOneTimeHardeningAndErrorOrDuplicateRaceRetriesSafely() async throws {
        let service = LegacyExpoSecureStoreReader.defaultNativeService
        let expoSvc = "app:no-auth"
        let backend = InMemoryKeychainBackend()
        backend.seedLegacy(
            service: service,
            logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1,
            value: "native-key",
            accessibility: .afterFirstUnlock
        )
        backend.seedLegacy(
            service: expoSvc,
            logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1,
            value: "native-key",
            accessibility: .whenUnlocked
        )

        // Prior v1 completion sentinel persisted in UserDefaults MUST NOT bypass v2 *ThisDeviceOnly hardening.
        let suite = "vuln7-sentinel-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let sentinelStore = UserDefaultsCutoverCompletionSentinelStore(bundleIdentifier: "si.goat.test", defaults: defaults)
        let oldV1Data = try JSONEncoder().encode(CutoverCompletionSentinel(schemaVersion: 1, hadLegacyData: true))
        defaults.set(oldV1Data, forKey: sentinelStore.storageKey)
        XCTAssertNil(sentinelStore.readCompletion(), "v1 sentinel must not satisfy v2 schemaVersion")

        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(accessGroup: nil, backend: backend, protectedDataGate: gate)
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: gate,
            staticInventory: [.init(key: LegacyExpoSecureStoreKeys.phoneIdentityV1, namespace: .nativeSecretStore)],
            sentinelStore: sentinelStore
        )

        // 1. Simulated hardening error prevents writing v2 completion sentinel so next launch retries!
        backend.simulateAccessibilityUpdateError = errSecParam
        let failedState = await migrator.runMigration(waitForUnlock: false)
        if case .failed = failedState {} else { XCTFail("Expected .failed when hardening errors, got \(failedState)") }
        XCTAssertNil(sentinelStore.readCompletion(), "v2 sentinel must NOT be written when hardening fails")

        // 2. Retry after clearing error upgrades BOTH native and legacy Expo entries and writes v2 sentinel!
        backend.simulateAccessibilityUpdateError = nil
        let doneState = await migrator.runMigration(waitForUnlock: false)
        if case .completed = doneState {} else { XCTFail("Expected .completed on retry, got \(doneState)") }
        XCTAssertEqual(sentinelStore.readCompletion()?.schemaVersion, CutoverCompletionSentinel.currentSchemaVersion)
        XCTAssertEqual(
            backend.storedRecord(service: service, logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)?.accessibility,
            .afterFirstUnlockThisDeviceOnly
        )
        XCTAssertEqual(
            backend.storedRecord(service: expoSvc, logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)?.accessibility,
            .whenUnlockedThisDeviceOnly
        )

        // 3. Concurrent duplicate insert (`errSecDuplicateItem` during `addIfAbsent`) STILL hardens BOTH copies!
        let dupBackend = InMemoryKeychainBackend()
        dupBackend.seedLegacy(
            service: expoSvc,
            logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1,
            value: "dup-secret",
            accessibility: .whenUnlocked
        )
        dupBackend.onBeforeAddIfAbsent = { _ in
            dupBackend.seedLegacy(
                service: service,
                logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1,
                value: "dup-secret",
                accessibility: .afterFirstUnlock
            )
        }
        let dupReader = LegacyExpoSecureStoreReader(accessGroup: nil, backend: dupBackend, protectedDataGate: gate)
        let dupOutcome = try dupReader.migrateKeyToNativeStorage(forKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)
        XCTAssertEqual(dupOutcome, .alreadyPresentInNative)
        XCTAssertEqual(
            dupBackend.storedRecord(service: service, logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)?.accessibility,
            .whenUnlockedThisDeviceOnly
        )
        XCTAssertEqual(
            dupBackend.storedRecord(service: expoSvc, logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)?.accessibility,
            .whenUnlockedThisDeviceOnly
        )
    }

    // MARK: - P2-8 / P2-9: TLS endpoint enforcement & secure expiring localOnly pasteboard

    func testP2_8_QrApprovalExternalEndpointEnforcesHTTPSOutsideExplicitLoopback() throws {
        XCTAssertNoThrow(try LiveQrApprovalClient.validateExternalEndpointURL(
            URL(string: "https://auth.trygoat.ai/v1/web/qr/approve")!, allowLoopback: false
        ))
        XCTAssertThrowsError(try LiveQrApprovalClient.validateExternalEndpointURL(
            URL(string: "http://auth.trygoat.ai/v1/web/qr/approve")!, allowLoopback: false
        ))
        XCTAssertThrowsError(try LiveQrApprovalClient.validateExternalEndpointURL(
            URL(string: "http://127.0.0.1:8080/v1/web/qr/approve")!, allowLoopback: false
        ))
        XCTAssertNoThrow(try LiveQrApprovalClient.validateExternalEndpointURL(
            URL(string: "http://127.0.0.1:8080/v1/web/qr/approve")!, allowLoopback: true
        ))
    }

    func testP2_9_SecurePasteboardAppliesLocalOnlyAndExpiryForSensitiveAndSecretText() {
        final class RecordingWriter: GoatPasteboardWriting, @unchecked Sendable {
            private let lock = NSLock()
            var writes: [(text: String, options: GoatPasteboardWriteOptions)] = []
            func writePlainText(_ text: String, options: GoatPasteboardWriteOptions) {
                lock.withLock { writes.append((text, options)) }
            }
        }
        let writer = RecordingWriter()
        let now = Date(timeIntervalSince1970: 1_800_000_000)

        let sensitiveOpts = GoatSecurePasteboard.copy("ls -la", sensitivity: .sensitive(ttl: 60), now: now, writer: writer)
        XCTAssertTrue(sensitiveOpts.localOnly)
        XCTAssertEqual(sensitiveOpts.expirationDate, now.addingTimeInterval(60))

        let secret = "sk-" + String(repeating: "Z9a8", count: 8)
        let autoSecretOpts = GoatSecurePasteboard.copy("OPENAI_API_KEY=\(secret)", sensitivity: .auto(ttl: 45), now: now, writer: writer)
        XCTAssertTrue(autoSecretOpts.localOnly)
        XCTAssertEqual(autoSecretOpts.expirationDate, now.addingTimeInterval(45))

        let autoPlainOpts = GoatSecurePasteboard.copy("hello world", sensitivity: .auto(ttl: 60), now: now, writer: writer)
        XCTAssertFalse(autoPlainOpts.localOnly)
        XCTAssertNil(autoPlainOpts.expirationDate)
    }

    @MainActor
    func testP1_4_LiveClientQuickActionRejectsUnverifiedAndChangedCommandAndAcceptsExactMatch() async throws {
        let host = try await Build27InboxHost()
        let wireApproval: [String: Any] = [
            "id": "pending:\(Build27InboxHost.thread):req-live-1",
            "source": "pending_request",
            "kind": "approval",
            "status": "open",
            "title": "Run a command",
            "from": ["threadId": Build27InboxHost.thread],
            "createdAt": "2026-12-23T08:00:00Z",
            "pending": [
                "threadId": Build27InboxHost.thread,
                "requestId": "req-live-1",
                "kind": "approval",
                "approval": ["kind": "command", "prompt": "rm -rf /tmp/project", "options": [[String: Any]]()],
            ],
        ]
        _ = try await host.list(wireApproval)

        let payload = InteractiveNotificationPayload(
            environmentID: Build27InboxHost.hubEnv,
            threadID: Build27InboxHost.thread,
            requestID: "req-live-1",
            alertKind: "needs_you"
        )

        // 1. Unverified provenance MUST be rejected for BOTH approve AND deny even when live approval is valid.
        let unverified = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            payload: payload,
            client: host.client,
            provenance: .unverified
        )
        if case .rejected = unverified {} else { XCTFail("Expected rejection for unverified approve, got \(unverified)") }
        let unverifiedDeny = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.denyActionIdentifier,
            userText: nil,
            payload: payload,
            client: host.client,
            provenance: .unverified
        )
        if case .rejected = unverifiedDeny {} else { XCTFail("Expected rejection for unverified deny, got \(unverifiedDeny)") }
        XCTAssertEqual(host.answers().count, 0)

        // 2. Verified receipt whose displayed command differs (prefix/different command) MUST be rejected.
        let changedReceipt = ApprovalAlertReceipt(
            receiptID: "rcpt-live-mismatch",
            source: .sealedPush,
            notificationIdentifier: "notif-live-1",
            eventID: "ev-live-1",
            environmentID: Build27InboxHost.hubEnv,
            threadID: Build27InboxHost.thread,
            requestID: "req-live-1",
            categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
            shownTitle: "Run a command",
            shownSubtitle: "Approval needed",
            shownBody: "rm -rf /tmp",
            issuedAtMs: 1_800_000_000_000,
            expiresAtMs: 1_800_000_600_000
        )
        let mismatch = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            payload: payload,
            client: host.client,
            provenance: .verified(changedReceipt)
        )
        if case .rejected = mismatch {} else { XCTFail("Expected rejection for changed command, got \(mismatch)") }
        XCTAssertEqual(host.answers().count, 0)

        // 3. Verified receipt with exact canonical match succeeds and sends live approval.
        let exactReceipt = ApprovalAlertReceipt(
            receiptID: "rcpt-live-exact",
            source: .sealedPush,
            notificationIdentifier: "notif-live-2",
            eventID: "ev-live-2",
            environmentID: Build27InboxHost.hubEnv,
            threadID: Build27InboxHost.thread,
            requestID: "req-live-1",
            categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
            shownTitle: "Run a command",
            shownSubtitle: "Approval needed",
            shownBody: "rm -rf /tmp/project",
            issuedAtMs: 1_800_000_000_000,
            expiresAtMs: 1_800_000_600_000
        )
        let exact = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            payload: payload,
            client: host.client,
            provenance: .verified(exactReceipt)
        )
        XCTAssertEqual(exact, .accepted)
        XCTAssertEqual(host.answers().count, 1)
        XCTAssertEqual(host.answers().last?.params["requestId"] as? String, "req-live-1")
    }

    func testP1_7_SecurityFrameworkKeychainQueriesPinLocalOnlyAndUpdateAccessibilityOnly() {
        let query = LegacyKeychainLookupQuery(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1,
            accessGroup: "U9ATA49N28.si.goat.goat2.native"
        )
        let match = SecurityFrameworkKeychainBackend.matchQuery(query)
        XCTAssertEqual(match[kSecAttrSynchronizable as String] as? Bool, false)
        XCTAssertEqual(match[kSecAttrAccessGroup as String] as? String, "U9ATA49N28.si.goat.goat2.native")
        XCTAssertNil(match[kSecAttrAccessible as String], "Match query must match legacy AND upgraded accessibility")

        let attrsAFU = SecurityFrameworkKeychainBackend.updateAccessibilityAttributes(to: .afterFirstUnlockThisDeviceOnly)
        XCTAssertEqual(attrsAFU.count, 1)
        XCTAssertNil(attrsAFU[kSecValueData as String], "Accessibility upgrade must never overwrite kSecValueData")
        XCTAssertEqual(
            attrsAFU[kSecAttrAccessible as String] as? String,
            kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String
        )

        let attrsWU = SecurityFrameworkKeychainBackend.updateAccessibilityAttributes(to: .whenUnlockedThisDeviceOnly)
        XCTAssertEqual(attrsWU.count, 1)
        XCTAssertEqual(
            attrsWU[kSecAttrAccessible as String] as? String,
            kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String
        )

        // SealedPushKeychain.save accessibility preservation (never weakens unlocked-only/passcode-set, fails closed on unknown).
        XCTAssertEqual(
            SealedPushKeychain.accessibilitySaveAction(forExistingAttr: kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String),
            .preserveExistingAttribute
        )
        XCTAssertEqual(
            SealedPushKeychain.accessibilitySaveAction(forExistingAttr: kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly as String),
            .preserveExistingAttribute
        )
        XCTAssertEqual(
            SealedPushKeychain.accessibilitySaveAction(forExistingAttr: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String),
            .preserveExistingAttribute
        )
        XCTAssertEqual(
            SealedPushKeychain.accessibilitySaveAction(forExistingAttr: kSecAttrAccessibleWhenUnlocked as String),
            .upgradeTo(kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String)
        )
        XCTAssertEqual(
            SealedPushKeychain.accessibilitySaveAction(forExistingAttr: kSecAttrAccessibleAfterFirstUnlock as String),
            .upgradeTo(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
        )
        XCTAssertEqual(SealedPushKeychain.accessibilitySaveAction(forExistingAttr: nil), .failClosed)
        XCTAssertEqual(SealedPushKeychain.accessibilitySaveAction(forExistingAttr: "unknown_attr"), .failClosed)
        XCTAssertEqual(
            KeychainAccessibility.stronger(existing: .whenPasscodeSetThisDeviceOnly, target: .afterFirstUnlockThisDeviceOnly),
            .whenPasscodeSetThisDeviceOnly
        )
        let casMatch = SecurityFrameworkKeychainBackend.matchQuery(query, expectedAccessibility: .afterFirstUnlock)
        XCTAssertEqual(casMatch[kSecAttrAccessible as String] as? String, kSecAttrAccessibleAfterFirstUnlock as String)
        let sealedCas = SealedPushKeychain.conditionalMatchQuery(base: [:], expectedAttr: kSecAttrAccessibleWhenUnlocked as String)
        XCTAssertEqual(sealedCas[kSecAttrAccessible as String] as? String, kSecAttrAccessibleWhenUnlocked as String)

        // Unknown/missing accessibility on an attribute-aware backend MUST fail closed on upsert (never overwrite!).
        final class UnknownAttrBackend: KeychainStorageBackend, @unchecked Sendable {
            var supportsAccessibilityAttributes: Bool { true }
            func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome { .found(Data("v1".utf8)) }
            func copyMatchingWithAttributes(_ query: LegacyKeychainLookupQuery) -> KeychainRecordLookupOutcome {
                .found(KeychainItemRecord(data: Data("v1".utf8), accessibility: nil))
            }
            func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
                XCTFail("upsert must not run when existing accessibility is unknown")
                return errSecSuccess
            }
        }
        let migrator = KeychainAccessibilityMigrator()
        let failStatus = migrator.upsertPreservingStrongestAccessibility(
            backend: UnknownAttrBackend(),
            item: NativeKeychainWriteItem(
                service: LegacyExpoSecureStoreReader.defaultNativeService,
                logicalKey: "unknown.acc.key",
                valueData: Data("v2".utf8),
                accessGroup: nil,
                accessibility: .afterFirstUnlockThisDeviceOnly
            )
        )
        XCTAssertEqual(failStatus, errSecParam)
    }
}
