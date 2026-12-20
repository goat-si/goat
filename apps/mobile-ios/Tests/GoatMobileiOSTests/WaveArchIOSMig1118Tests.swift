import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class WaveArchIOSMig1118Tests: XCTestCase {
    // MARK: - 1. Memory (MIG-11) & Build-7 P0 Preservation

    func testMemoryRustStoreHydratesSearchesAndTracksMutations() {
        let store = GoatMemoryRustStore(environmentID: "env-mac")
        let files = [
            HostMemoryFileEntry(path: "team/deploy.md", bytes: 120, title: "Deploy Runbook", summary: "Blue-green release"),
            HostMemoryFileEntry(path: "notes.md", bytes: 42, title: "Daily Notes", summary: "Local scratch"),
        ]
        store.hydrate(files: files, revisions: ["notes.md": "rev-1"], incomplete: false, incompleteReason: nil)
        XCTAssertEqual(store.cachedEntryCount, 2)
        XCTAssertEqual(store.lastRevision(forPath: "notes.md"), "rev-1")
        XCTAssertEqual(store.lastRevision(forPath: "team/deploy.md"), "v1")
        let matches = store.filterEntries(query: "deploy")
        XCTAssertEqual(matches.map(\.path), ["team/deploy.md"])
        store.recordWriteCommit(path: "notes.md", revision: "rev-2", content: "Updated notes")
        XCTAssertEqual(store.lastRevision(forPath: "notes.md"), "rev-2")
        store.recordRemoveCommit(path: "notes.md", baseRevision: "")
        XCTAssertNil(store.lastRevision(forPath: "notes.md"))
    }

    func testDeepLinkPreservesBotDecisionsAndQueryParams() throws {
        XCTAssertEqual(GoatDeepLink.parse(try XCTUnwrap(URL(string: "goat2://bot"))), .detail(.goatBot()))
        XCTAssertEqual(GoatDeepLink.parse(try XCTUnwrap(URL(string: "goat2://bots"))), .tab(.bots))
        XCTAssertEqual(
            GoatDeepLink.parse(try XCTUnwrap(URL(string: "goat2://bot?botId=researcher&environmentId=env-studio"))),
            .detail(.goatBot(botId: "researcher", rosterEnvironmentId: "env-studio"))
        )
        XCTAssertEqual(GoatDeepLink.parse(try XCTUnwrap(URL(string: "goat2://decisions"))), .route(.decisions))
    }

    func testSanitizeCloudAccountErrorScrubsOAuthAndPenSecrets() {
        let raw = #"{"device_code":"dev123","noiseKey":"nk999"} Bearer tok_abc"#
        let cleaned = sanitizeCloudAccountError(raw)
        XCTAssertFalse(cleaned.contains("dev123"))
        XCTAssertFalse(cleaned.contains("nk999"))
        XCTAssertFalse(cleaned.contains("tok_abc"))
    }

    // MARK: - 2. Artifacts (MIG-18)

    func testArtifactRustStoreTracksEpochsAndCachesText() {
        let store = GoatArtifactRustStore.shared
        let envID = "env-mig18-\(UUID().uuidString)"
        let artifactID = "art_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        let versionID = "artv_11111111111111111111111111111111"
        let record = ArtifactRecord(
            artifactId: artifactID,
            title: "Plan",
            kind: "markdown",
            latestVersion: 1,
            latestVersionId: versionID,
            updatedAt: Date(timeIntervalSince1970: 1_700_000_000),
            createdAt: Date(timeIntervalSince1970: 1_700_000_000),
            pinnedCount: 1
        )
        let epoch1 = store.applyListSnapshot(environmentID: envID, records: [record], complete: true, nowMs: 1_700_000_000_000)
        XCTAssertGreaterThanOrEqual(epoch1, 1)
        XCTAssertTrue(store.putText(
            environmentID: envID,
            artifactID: artifactID,
            versionID: versionID,
            contentSha256: "sha1",
            text: "# Hello Artifact",
            nowMs: 1_700_000_000_100
        ))
        XCTAssertEqual(
            store.cachedText(environmentID: envID, artifactID: artifactID, versionID: versionID, contentSha256: "sha1"),
            "# Hello Artifact"
        )
        let epoch2 = store.removeArtifact(environmentID: envID, artifactID: artifactID)
        XCTAssertGreaterThan(epoch2, epoch1)
        XCTAssertNil(store.cachedText(environmentID: envID, artifactID: artifactID, versionID: versionID, contentSha256: "sha1"))
    }

    // MARK: - 3. Usage (MIG-15)

    func testUsageRustBridgeNormalizesProvidersAndSanitizesDeepLinks() {
        XCTAssertEqual(UsageRustBridge.normalizeProviderKind("claudeAgent"), .claude)
        XCTAssertEqual(UsageRustBridge.normalizeProviderKind("openai_codex"), .codex)
        XCTAssertEqual(UsageRustBridge.normalizeProviderKind("gemini"), .antigravity)
        XCTAssertNil(UsageRustBridge.normalizeProviderKind("unknown_xyz"))
        XCTAssertEqual(UsageRustBridge.sanitizeWidgetDeepLink("goat2://settings/usage?tab=limits"), "goat2://settings/usage?tab=limits")
        XCTAssertEqual(UsageRustBridge.sanitizeWidgetDeepLink("javascript:alert(1)"), "")

        let nowMs: Int64 = 1_797_768_000_000
        let resetMs: Int64 = nowMs + 9_000_000 // +2h 30m
        let countdown = UsageRustBridge.resetCountdown(
            resetsAtEpochMs: resetMs,
            nowEpochMs: nowMs,
            observedAtEpochMs: nowMs,
            windowDurationMins: 300
        )
        XCTAssertEqual(countdown?.durationLabel, "2h 30m")
        XCTAssertEqual(countdown?.quotaResetSuffix, "↻ 2h 30m")
        XCTAssertEqual(countdown?.evenPaceRemainingPct, 50)
    }

    func testUsageRelativeTimeFormattingUsesWireBridge() {
        let nowMs: Int64 = 1_797_768_000_000 // 2026-12-20T12:00:00Z
        let label = UsageFormatting.compactRelativeTime(iso: "2026-12-20T11:55:00Z", nowMs: nowMs)
        XCTAssertEqual(label, "5m")
    }

    // MARK: - 4. Navigation, DeepLinkRouter, ConversationFind, Priority Sort & Host-Scoped ID

    func testWorkspaceConversationFindBridgeParsesIsoAndExtractsSnippet() {
        let bridge = WorkspaceConversationFindBridge()
        XCTAssertEqual(bridge.parseIso8601TimestampMs("2026-12-20T12:34:56.789Z"), 1_797_770_096_789)
        let spans = bridge.findUtf16Highlights(text: "Deploy 한글 patch", query: "한글")
        XCTAssertEqual(spans.count, 1)
        XCTAssertEqual(spans.first?.location, 7)
        XCTAssertEqual(spans.first?.length, 2)
    }

    func testWorkspacePrioritySortOrdersAttentionBeforeIdle() {
        let now = Date(timeIntervalSince1970: 1_797_768_000)
        let idle = ThreadSummary(
            id: "env-1::t-idle",
            title: "Idle",
            projectName: "goat",
            machineName: "Mac",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-1",
            status: .ready
        )
        let approval = ThreadSummary(
            id: "env-1::t-approval",
            title: "Approval",
            projectName: "goat",
            machineName: "Mac",
            previewText: "",
            runState: .needsApproval,
            unreadCount: 1,
            isPinned: false,
            machineID: "env-1",
            status: .approval
        )
        let sorted = WorkspaceViewModel.sortPriorityThreads([idle, approval], now: now)
        XCTAssertEqual(sorted.map(\.id), ["env-1::t-approval", "env-1::t-idle"])
    }

    func testPendingNotificationDeepLinkStoreBuffersAndDrainsViaRouter() {
        let store = PendingNotificationDeepLinkStore()
        let link = GoatDeepLink.detail(.thread(.existing(GoatThreadRef(environmentId: "env-1", threadId: "thr-42"))))
        store.store(link)
        XCTAssertEqual(store.pendingCount, 1)
        XCTAssertEqual(store.takePending(), link)
        XCTAssertEqual(store.pendingCount, 0)
        XCTAssertNil(store.takePending())
    }

    // MARK: - 5. Push Coordinator & Diagnostics Collector + Redaction

    func testPresenceAndPushStateDelegatesDismissDeduplicationToCoordinator() {
        let state = LivePresenceAndPushState()
        XCTAssertTrue(state.shouldAcceptDismiss(environmentID: "env-1", socketID: "sock-1", sequence: 10))
        XCTAssertFalse(state.shouldAcceptDismiss(environmentID: "env-1", socketID: "sock-1", sequence: 10))
        XCTAssertFalse(state.shouldAcceptDismiss(environmentID: "env-1", socketID: "sock-1", sequence: 9))
        XCTAssertTrue(state.shouldAcceptDismiss(environmentID: "env-1", socketID: "sock-1", sequence: 11))
    }

    func testDiagnosticsCollectorRedactsSecretsAndExportsSupportBundle() {
        let collector = GoatDiagnosticsRustCollector()
        collector.record(
            severity: .warn,
            component: "library",
            message: "Authorization: Bearer secret_token_12345 failed"
        )
        let bundle = collector.exportSupportBundleJSON(appVersion: "1.0.0", platform: "ios")
        XCTAssertFalse(bundle.contains("secret_token_12345"))
        XCTAssertTrue(bundle.contains("library"))
    }
}
