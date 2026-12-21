import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for GOAT 2 Native iOS Build 13:
/// 1. iOS Memory Warning wiring (`UIApplication.didReceiveMemoryWarningNotification` ->
///    `RustThreadSessionBridge.evictSessionsOnMemoryWarning(keepActiveSurface: true)` +
///    avatar/attachment/image/parser/scrollback cache trims off `@MainActor`).
/// 2. Korean (Hangul) typography & tracking audit (`$dev-design` / `INV-07`):
///    - Gate `-0.4` negative tracking in `NewTaskDraftScreen+Header.swift` so Korean locale
///      and Hangul project titles use `0` tracking while preserving subtle tight tracking for Latin.
///    - Eliminate sub-12pt (`10-11pt` / `.caption2`) text across `GoatBotRoutinesAndApprovalsView.swift`,
///      `DevicePreviewControls.swift`, `ThreadWorkLogHeaderViews.swift`, `ThreadWorkLogGlyphs.swift`,
///      and `ThreadWorkActivityRowView.swift`, with Hangul-safe line spacing.
/// 3. Unwired wrapper audit:
///    - Wire `RustStreamingMarkdownBridge` cleanly into `ThreadStreamingTailStore` +
///      `StreamingMessageTailView` for unified streaming Markdown AST rendering.
///    - Wire `GoatHardwareKeyboardCommandsHost` into `Navigation/WorkspacePadShell.swift`.
final class Build13MemoryAndTypographyTests: XCTestCase {
    private static var repoMobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    private func readSource(_ relativePath: String) throws -> String {
        let url = Self.repoMobileIOSRoot
            .appendingPathComponent("Sources")
            .appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - Task 1: iOS Memory Warning Wiring & Active-Surface Preservation

    func testMemoryWarningHandlerEvictsInactiveSessionsPreservesActiveSurfaceAndTrimsCachesOffMainActor() async throws {
        let sessionBridge = RustThreadSessionBridge()
        try sessionBridge.openThreadSession(environmentID: "env-active", threadID: "thr-active", nowMs: 1_000)
        try sessionBridge.openThreadSession(environmentID: "env-active", threadID: "thr-bg-1", nowMs: 1_000)
        try sessionBridge.openThreadSession(environmentID: "env-other", threadID: "thr-bg-2", nowMs: 1_000)
        try sessionBridge.setActiveSurface(.thread(environmentID: "env-active", threadID: "thr-active"))

        _ = try sessionBridge.enqueueSessionDelta(
            environmentID: "env-active", threadID: "thr-active", delta: "active-delta", nowMs: 1_005
        )
        _ = try sessionBridge.enqueueSessionDelta(
            environmentID: "env-active", threadID: "thr-bg-1", delta: "background-one-payload", nowMs: 1_005
        )
        _ = try sessionBridge.enqueueSessionDelta(
            environmentID: "env-other", threadID: "thr-bg-2", delta: "background-two-payload", nowMs: 1_005
        )

        // Populate avatar, attachment, image, URL, parser, and scrollback caches.
        let avatarCache = BotAvatarImageCache(maxEntries: 8)
        let avatarData = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        _ = await avatarCache.load(environmentID: "env-active", path: "/avatar.png") { _, _ in avatarData }
        let cachedAvatarBefore = await avatarCache.cachedData(environmentID: "env-active", path: "/avatar.png")
        XCTAssertNotNil(cachedAvatarBefore)

        let attachmentCache = SentAttachmentByteCache(
            maxMemoryBytes: 1024 * 1024,
            maxMemoryCount: 8,
            diskDirectory: nil
        )
        let threadRef = GoatThreadRef(environmentId: "env-active", threadId: "thr-bg-1")
        let attachment = ThreadMessageAttachment(
            id: "att-1",
            kind: .image,
            name: "shot.png",
            mimeType: "image/png",
            sizeBytes: 8
        )
        let fetchCount = LockedCounter()
        _ = try await attachmentCache.load(thread: threadRef, attachment: attachment) {
            fetchCount.increment()
            return avatarData
        }
        XCTAssertEqual(fetchCount.value, 1)

        let imageCache = GoatImageCache(countLimit: 16, totalCostLimit: 4 * 1024 * 1024, diskCache: nil)
        let testURLCache = SpyURLCache(memoryCapacity: 2 * 1024 * 1024, diskCapacity: 0, directory: nil)
        let scrollbackBuffer = TerminalOutputBuffer()
        scrollbackBuffer.write(Data("line 1\nline 2\n".utf8), reset: false)
        XCTAssertFalse(scrollbackBuffer.data.isEmpty)

        _ = ConversationFindEngine.plainFindText("**searchable** Korean 텍스트")
        XCTAssertGreaterThan(ConversationFindEngine.plainCacheCountForTesting(), 0)

        let center = NotificationCenter()
        let testNotification = Notification.Name("Build13.TestMemoryWarning.\(UUID().uuidString)")
        let handledExpectation = expectation(description: "memory warning handled off MainActor")
        let capturedReport = LockedBox<GoatMemoryPressureReport?>(nil)
        let ranOffMainThread = LockedBox<Bool>(false)
        let scrollbackTrimCount = LockedCounter()

        let handler = GoatMemoryPressureHandler(
            threadSessionBridge: sessionBridge,
            imageCache: imageCache,
            botAvatarCache: avatarCache,
            sentAttachmentCache: attachmentCache,
            urlCache: testURLCache,
            clearParserCaches: GoatAppBootstrap.clearVolatileParserCaches,
            trimScrollbackCaches: {
                scrollbackTrimCount.increment()
                GoatMemoryPressureHandler.defaultTrimScrollbackCaches()
            },
            liveClientTrim: { NativeTrimReport(freedBytes: 2_048) },
            notificationCenter: center,
            memoryWarningNotificationName: testNotification,
            onHandled: { report in
                ranOffMainThread.set(!Thread.isMainThread)
                capturedReport.set(report)
                handledExpectation.fulfill()
            }
        )

        // Dispatch notification from MainActor to confirm handler never blocks MainActor.
        await MainActor.run {
            center.post(name: testNotification, object: nil)
        }
        await fulfillment(of: [handledExpectation], timeout: 5.0)

        withExtendedLifetime(handler) {
            // Retain handler through async verification.
        }

        let report = try XCTUnwrap(capturedReport.value)
        XCTAssertTrue(ranOffMainThread.value, "Memory warning handling must run off @MainActor")
        XCTAssertEqual(report.nativeTrimFreedBytes, 2_048)
        XCTAssertEqual(report.evictedThreadIDs, ["thr-bg-1", "thr-bg-2"])
        XCTAssertEqual(report.retainedSessionCount, 1, "Active foreground thread must be preserved")
        XCTAssertGreaterThan(report.freedSessionBufferedBytes, 0)
        XCTAssertTrue(report.didTrimURLCache)
        XCTAssertTrue(report.didTrimImageCache)
        XCTAssertTrue(report.didTrimParserCaches)
        XCTAssertTrue(report.didTrimAvatarCache)
        XCTAssertTrue(report.didTrimAttachmentCache)
        XCTAssertTrue(report.didTrimScrollbackCaches)
        XCTAssertEqual(testURLCache.removeAllCount, 1)
        XCTAssertGreaterThanOrEqual(imageCache.stats.trimCount, 1)
        XCTAssertEqual(scrollbackTrimCount.value, 1)

        // Avatar cache trimmed.
        let cachedAvatarAfter = await avatarCache.cachedData(environmentID: "env-active", path: "/avatar.png")
        XCTAssertNil(cachedAvatarAfter, "BotAvatarImageCache must be cleared on memory warning")

        // Attachment memory cache trimmed (subsequent load refetches since diskDirectory == nil).
        _ = try await attachmentCache.load(thread: threadRef, attachment: attachment) {
            fetchCount.increment()
            return avatarData
        }
        XCTAssertEqual(fetchCount.value, 2, "SentAttachmentByteCache in-memory bytes must be trimmed on memory warning")

        // Scrollback & find caches trimmed.
        XCTAssertTrue(scrollbackBuffer.data.isEmpty, "TerminalOutputBuffer replay scrollback must be trimmed on memory warning")
        XCTAssertEqual(ConversationFindEngine.plainCacheCountForTesting(), 0)

        // Active foreground thread session is STILL open and accepts deltas without throwing.
        let activeDecision = try sessionBridge.enqueueSessionDelta(
            environmentID: "env-active", threadID: "thr-active", delta: "still-alive", nowMs: 1_010
        )
        XCTAssertNotNil(activeDecision.nextFlushAtMs)
    }

    func testGoatAppBootstrapMemoryWarningEvictsInactiveSessionsWithoutPreCutoverInit() throws {
        let sessionBridge = RustThreadSessionBridge()
        try sessionBridge.openThreadSession(environmentID: "env-1", threadID: "active-t", nowMs: 100)
        try sessionBridge.openThreadSession(environmentID: "env-1", threadID: "idle-t", nowMs: 100)
        try sessionBridge.setActiveSurface(.thread(environmentID: "env-1", threadID: "active-t"))
        _ = try sessionBridge.enqueueSessionDelta(environmentID: "env-1", threadID: "idle-t", delta: "stale", nowMs: 105)

        let bridgeCreated = LockedCounter()
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("Build13Mem-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: InMemoryKeychainBackend(),
            cacheDirectoryOverride: dir,
            bridgeFactory: { _, _, _ in
                bridgeCreated.increment()
                return FakeNativeClientBridge()
            },
            threadSessionBridge: sessionBridge
        )

        let report = bootstrap.handleMemoryWarning(urlCache: SpyURLCache(memoryCapacity: 1024, diskCapacity: 0, directory: nil))
        XCTAssertEqual(bridgeCreated.value, 0, "Pre-cutover memory warning must never lazily open SQLite/LiveGoatCoreClient")
        XCTAssertEqual(report.freedBytes, 0)

        // Active session remains open; idle session was evicted by bootstrap.handleMemoryWarning.
        _ = try sessionBridge.enqueueSessionDelta(environmentID: "env-1", threadID: "active-t", delta: "ok", nowMs: 110)
        XCTAssertThrowsError(
            try sessionBridge.enqueueSessionDelta(environmentID: "env-1", threadID: "idle-t", delta: "gone", nowMs: 110),
            "Inactive background thread session should have been evicted"
        )

        // Production lifecycle source wiring guard.
        let handlerSource = try readSource("App/GoatMemoryPressureHandler.swift")
        XCTAssertTrue(handlerSource.contains("#if canImport(UIKit)"))
        XCTAssertTrue(handlerSource.contains("UIApplication.didReceiveMemoryWarningNotification"))
        XCTAssertTrue(handlerSource.contains("evictSessionsOnMemoryWarning(keepActiveSurface: true)"))

        let delegateSource = try readSource("App/GoatAppDelegate.swift")
        XCTAssertTrue(
            delegateSource.contains("bootstrap.scheduleMemoryWarningTrim()"),
            "GoatAppDelegate.applicationDidReceiveMemoryWarning must schedule off-MainActor trim"
        )
    }

    func testDelegateAndNotificationMemoryWarningDeduplicatesAndRunsOffMainActor() async throws {
        let sessionBridge = RustThreadSessionBridge()
        try sessionBridge.openThreadSession(environmentID: "env-a", threadID: "bot-shared", nowMs: 1_000)
        try sessionBridge.openThreadSession(environmentID: "env-b", threadID: "bot-shared", nowMs: 1_000)
        try sessionBridge.setActiveSurface(.bot(environmentID: "env-a", botID: "bot-shared"))
        _ = try sessionBridge.enqueueSessionDelta(environmentID: "env-a", threadID: "bot-shared", delta: "active-bot", nowMs: 1_001)
        _ = try sessionBridge.enqueueSessionDelta(environmentID: "env-b", threadID: "bot-shared", delta: "other-env-bot", nowMs: 1_001)

        let center = NotificationCenter()
        let testQueue = DispatchQueue(label: "Build13.TestDedupQueue")
        let testNotification = Notification.Name("Build13.DedupMemoryWarning.\(UUID().uuidString)")
        let trimExecutions = LockedCounter()
        let ranOffMain = LockedBox<Bool>(false)
        let firstTrimDone = expectation(description: "single deduplicated off-MainActor trim completed")

        let handler = GoatMemoryPressureHandler(
            threadSessionBridge: sessionBridge,
            imageCache: GoatImageCache(countLimit: 8, totalCostLimit: 1024 * 1024, diskCache: nil),
            botAvatarCache: BotAvatarImageCache(maxEntries: 4),
            sentAttachmentCache: SentAttachmentByteCache(maxMemoryBytes: 64 * 1024, maxMemoryCount: 4, diskDirectory: nil),
            urlCache: SpyURLCache(memoryCapacity: 1024, diskCapacity: 0, directory: nil),
            clearParserCaches: {},
            trimScrollbackCaches: {},
            liveClientTrim: {
                trimExecutions.increment()
                return NativeTrimReport(freedBytes: 512)
            },
            notificationCenter: center,
            memoryWarningNotificationName: testNotification,
            processingQueue: testQueue,
            onHandled: { _ in
                ranOffMain.set(!Thread.isMainThread)
                firstTrimDone.fulfill()
            }
        )

        // Simulate UIKit calling applicationDidReceiveMemoryWarning on @MainActor immediately followed
        // by posting UIApplication.didReceiveMemoryWarningNotification in the same tick.
        await MainActor.run {
            handler.scheduleMemoryWarningTrim()
            center.post(name: testNotification, object: nil)
        }
        await fulfillment(of: [firstTrimDone], timeout: 5.0)
        // Drain the serial processing queue deterministically (no fixed sleep) to confirm no duplicate ran.
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            testQueue.async { continuation.resume() }
        }

        withExtendedLifetime(handler) {}

        XCTAssertTrue(ranOffMain.value, "Scheduled memory warning trim must run off @MainActor")
        XCTAssertEqual(trimExecutions.value, 1, "Back-to-back delegate + notification warning must deduplicate to 1 trim pass")

        // Active .bot session on env-a is retained; same-ID session on env-b was evicted.
        _ = try sessionBridge.enqueueSessionDelta(environmentID: "env-a", threadID: "bot-shared", delta: "still-active", nowMs: 1_010)
        XCTAssertThrowsError(
            try sessionBridge.enqueueSessionDelta(environmentID: "env-b", threadID: "bot-shared", delta: "evicted", nowMs: 1_010),
            "Inactive environment sharing the same bot/thread ID must be evicted while active .bot surface is preserved"
        )
    }

    // MARK: - Task 2: Korean (Hangul) Typography & Tracking Audit

    func testHangulTrackingGatesNegativeTrackingForKoreanLocaleAndHangulText() throws {
        let ko = Locale(identifier: "ko")
        let koKR = Locale(identifier: "ko_KR")
        let en = Locale(identifier: "en_US")

        XCTAssertTrue(GoatTypography.containsHangul("무엇을 만들까요?"))
        XCTAssertTrue(GoatTypography.containsHangul("GOAT 프로젝트"))
        XCTAssertTrue(GoatTypography.containsHangul("ㄱㄴㄷ"))
        XCTAssertFalse(GoatTypography.containsHangul("What should we build"))
        XCTAssertFalse(GoatTypography.containsHangul("goat-2-ios"))

        // Korean locale always gets 0 tracking regardless of text.
        XCTAssertEqual(GoatTypography.tracking(-0.4, text: "What should we build", locale: ko), 0)
        XCTAssertEqual(GoatTypography.tracking(-0.4, text: "무엇을 만들까요?", locale: koKR), 0)

        // English locale still zeros tracking for Hangul text (e.g. Korean project name in EN app).
        XCTAssertEqual(GoatTypography.tracking(-0.4, text: "고트 프로젝트", locale: en), 0)
        XCTAssertEqual(GoatTypography.tracking(-0.4, text: "GOAT 모바일", locale: en), 0)

        // Pure Latin text on non-Korean locale preserves subtle tight hero tracking.
        XCTAssertEqual(GoatTypography.tracking(-0.4, text: "What should we build", locale: en), -0.4)

        // NewTaskDraftPresentation hero tracking helper matches the same rule.
        XCTAssertEqual(NewTaskDraftPresentation.heroTracking(for: "What should we build", locale: en), -0.4)
        XCTAssertEqual(NewTaskDraftPresentation.heroTracking(for: "무엇을 만들까요?", locale: ko), 0)
        XCTAssertEqual(NewTaskDraftPresentation.heroTracking(for: "고트 앱", locale: en), 0)

        // Hangul line spacing provides breathing room for Korean body/caption text.
        XCTAssertGreaterThan(GoatTypography.hangulLineSpacing(for: "한국어 작업 로그 설명", locale: ko), 0)
        XCTAssertGreaterThan(GoatTypography.hangulLineSpacing(for: "GOAT 한국어", locale: en), 0)
        XCTAssertEqual(GoatTypography.hangulLineSpacing(for: "English body text", locale: en), 0)

        // No hardcoded `.tracking(-0.4)` remains in NewTaskDraftScreen+Header.swift.
        let headerSource = try readSource("Features/Threads/NewTask/NewTaskDraftScreen+Header.swift")
        XCTAssertFalse(
            headerSource.contains(".tracking(-0.4)"),
            "NewTaskDraftScreen+Header.swift must not hardcode .tracking(-0.4); gate via NewTaskDraftPresentation.heroTracking"
        )
    }

    func testAuditedViewsEnforceTwelvePointMinimumFloorWithoutCrampedSub12ptText() throws {
        // 1. GoatBotRoutinesAndApprovalsView.swift: no 10-11pt text or .caption2.
        let routinesSource = try readSource("Features/Bots/Chat/GoatBotRoutinesAndApprovalsView.swift")
        XCTAssertFalse(
            routinesSource.contains(".font(.system(size: 10"),
            "GoatBotRoutinesAndApprovalsView must not use 10pt text"
        )
        XCTAssertFalse(
            routinesSource.contains(".font(.caption2"),
            "GoatBotRoutinesAndApprovalsView must not use 11pt .caption2"
        )

        // 2. DevicePreviewControls.swift: count badge & label >= 12pt.
        let devicePreviewSource = try readSource("Features/LiveView/DevicePreview/DevicePreviewControls.swift")
        XCTAssertFalse(
            devicePreviewSource.contains(".font(.system(size: 10"),
            "DevicePreviewControls must not use 10pt count badge text"
        )
        XCTAssertFalse(
            devicePreviewSource.contains(".font(.caption2"),
            "DevicePreviewControls must not use 11pt .caption2"
        )

        // 3. ThreadWorkLogHeaderViews.swift, ThreadWorkLogGlyphs.swift, ThreadWorkActivityRowView.swift: no .caption2 (11pt).
        let workLogHeaderSource = try readSource("Features/Threads/Detail/ThreadWorkLogHeaderViews.swift")
        let workLogGlyphsSource = try readSource("Features/Threads/Detail/ThreadWorkLogGlyphs.swift")
        let workLogRowSource = try readSource("Features/Threads/Detail/ThreadWorkActivityRowView.swift")
        XCTAssertFalse(
            workLogHeaderSource.contains(".font(.caption2"),
            "ThreadWorkLogHeaderViews must not use 11pt .caption2 for Hangul-bearing summaries or overflow badges"
        )
        XCTAssertFalse(
            workLogGlyphsSource.contains(".caption2"),
            "ThreadWorkLogMetrics.detailFont must not use 11pt .caption2"
        )
        XCTAssertFalse(
            workLogRowSource.contains(".font(.caption2"),
            "ThreadWorkActivityRowView must not use 11pt .caption2 for Copied badge"
        )
    }

    // MARK: - Task 3: Dead Wrapper Audit — Live Wiring Verification

    @MainActor
    func testRustStreamingMarkdownBridgeIsWiredIntoThreadStreamingTailStore() throws {
        RustRichMarkdownBridge.trimMemory()
        let store = ThreadStreamingTailStore(useRustStreamingBridge: true)
        store.reset(messageID: "msg-ko-stream", initialText: "먼저 ")
        store.appendChunk("**하느냐?**가 ")
        store.appendChunk("완료되었습니다.")

        let doc = try XCTUnwrap(
            store.renderedDocument,
            "ThreadStreamingTailStore with RustStreamingMarkdownBridge enabled must expose renderedDocument"
        )
        XCTAssertFalse(doc.blocks.isEmpty)

        // Direct `text` mutation must invalidate cachedRustDocument & pending chunks so subsequent
        // reads and appendChunk never return stale or corrupted text.
        store.text = "초기 "
        let afterDirectMutation = try XCTUnwrap(store.renderedDocument)
        XCTAssertEqual(afterDirectMutation.blocks.count, 1)
        if case .paragraph(_, let body) = afterDirectMutation.blocks[0] {
            XCTAssertTrue(body.contains("초기"), "Direct text mutation must invalidate cachedRustDocument, got: \(body)")
            XCTAssertFalse(body.contains("먼저"), "Stale pre-mutation text must not leak into renderedDocument")
        } else {
            XCTFail("Expected paragraph block after direct text mutation")
        }
        store.appendChunk("업데이트")
        let afterAppend = try XCTUnwrap(store.renderedDocument)
        if case .paragraph(_, let body) = afterAppend.blocks[0] {
            XCTAssertEqual(body, "초기 업데이트")
        } else {
            XCTFail("Expected paragraph block after appendChunk following direct text mutation")
        }

        // Finalizing primes RustRichMarkdownBridge's cache for settled ThreadMarkdownRendererView.
        let finalDoc = try XCTUnwrap(store.finish())
        XCTAssertFalse(finalDoc.blocks.isEmpty)
        XCTAssertNotNil(
            RustRichMarkdownBridge.cachedDocumentForTesting("초기 업데이트", preserveSoftBreaks: true),
            "ThreadStreamingTailStore.finish() must prime RustRichMarkdownBridge's document cache"
        )

        store.reset(messageID: nil, initialText: "")
        XCTAssertNil(store.renderedDocument)
        // Idempotent empty reset short-circuits safely.
        store.reset(messageID: nil, initialText: "")
        XCTAssertNil(store.renderedDocument)

        // Verify production wiring in ThreadStreamingTailStore and ThreadDetailViewModel+Feed.
        let storeSource = try readSource("Features/Threads/Detail/ThreadStreamingTailStore.swift")
        let feedSource = try readSource("Features/Threads/Detail/ThreadDetailViewModel+Feed.swift")
        XCTAssertTrue(
            storeSource.contains("RustStreamingMarkdownBridge"),
            "ThreadStreamingTailStore must wire RustStreamingMarkdownBridge"
        )
        XCTAssertTrue(
            feedSource.contains("streamingTail.finish()"),
            "ThreadDetailViewModel+Feed.finalizeStreamingTail must finalize streamingTail to prime the Rust AST cache"
        )
    }

    func testWorkspacePadShellWiresAdaptiveHardwareKeyboardCommandsHost() throws {
        let padShellSource = try readSource("Navigation/WorkspacePadShell.swift")
        XCTAssertTrue(
            padShellSource.contains("GoatHardwareKeyboardCommandsHost"),
            "Navigation/WorkspacePadShell.swift must wire GoatHardwareKeyboardCommandsHost for iPad shortcuts"
        )
        XCTAssertTrue(
            padShellSource.contains("isWorkspaceUnobstructed"),
            "WorkspacePadShell must gate sidebar/newTask/cycleHost shortcuts when modal sheets or popovers are presented"
        )
    }

    // MARK: - Helpers

    private final class LockedCounter: @unchecked Sendable {
        private let lock = NSLock()
        private var count = 0
        var value: Int { lock.withLock { count } }
        func increment() { lock.withLock { count += 1 } }
    }

    private final class LockedBox<Value>: @unchecked Sendable {
        private let lock = NSLock()
        private var storage: Value
        init(_ initial: Value) { self.storage = initial }
        var value: Value { lock.withLock { storage } }
        func set(_ next: Value) { lock.withLock { storage = next } }
    }

    private final class SpyURLCache: URLCache, @unchecked Sendable {
        private let lock = NSLock()
        private var _removeAllCount = 0
        var removeAllCount: Int { lock.withLock { _removeAllCount } }
        override func removeAllCachedResponses() {
            lock.withLock { _removeAllCount += 1 }
            super.removeAllCachedResponses()
        }
    }

    private final class NoOpTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
        func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
        func end(_ taskID: Int) {}
    }

    private final class InMemoryKeychainBackend: KeychainStorageBackend, @unchecked Sendable {
        private let lock = NSLock()
        private var values: [String: Data] = [:]

        private func key(service: String, accountData: Data, accessGroup: String?) -> String {
            "\(service)|\(accountData.base64EncodedString())|\(accessGroup ?? "")"
        }

        func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
            let k = key(service: query.service, accountData: query.accountData, accessGroup: query.accessGroup)
            if let data = lock.withLock({ values[k] }) {
                return .found(data)
            }
            return .notFound
        }

        func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
            let k = key(service: item.service, accountData: item.accountData, accessGroup: item.accessGroup)
            lock.withLock { values[k] = item.valueData }
            return errSecSuccess
        }

        func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus {
            let k = key(service: query.service, accountData: query.accountData, accessGroup: query.accessGroup)
            lock.withLock { _ = values.removeValue(forKey: k) }
            return errSecSuccess
        }
    }
}
