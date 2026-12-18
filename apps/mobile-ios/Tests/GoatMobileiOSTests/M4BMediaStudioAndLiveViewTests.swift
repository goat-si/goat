import Foundation
import XCTest
@testable import GoatMobileiOSCore

private final class MediaLiveViewTestClock: @unchecked Sendable {
    private let lock = NSLock()
    private var currentMs: UInt64

    init(startMs: UInt64 = 1_765_001_000_000) {
        self.currentMs = startMs
    }

    func now() -> UInt64 {
        lock.withLock { currentMs }
    }

    func advance(by deltaMs: UInt64) {
        lock.withLock { currentMs &+= deltaMs }
    }
}

final class M4BMediaStudioAndLiveViewTests: XCTestCase {
    // MARK: - Media Studio Tests

    @MainActor
    func testMediaStudioGalleryFilteringAndPreviewSheetLifecycle() async {
        let clock = MediaLiveViewTestClock()
        let client = PreviewMediaStudioClient()
        let vm = MediaStudioViewModel(client: client, nowProvider: { clock.now() })

        await vm.load()
        XCTAssertEqual(vm.loadState, .loaded)
        XCTAssertEqual(vm.assets.count, 4)

        await vm.setKindFilter(.video)
        XCTAssertEqual(vm.filteredAssets.map(\.assetId), ["asset-studio-02"])

        await vm.setKindFilter(nil)
        await vm.setSourceFilter(.uploaded)
        XCTAssertEqual(vm.filteredAssets.map(\.assetId), ["asset-studio-03", "asset-studio-04"])

        await vm.setSearchQuery("telemetry")
        XCTAssertEqual(vm.filteredAssets.map(\.assetId), ["asset-studio-03"])

        await vm.clearFilters()
        XCTAssertEqual(vm.filteredAssets.count, 4)

        let target = vm.assets[0]
        vm.openPreview(for: target)
        XCTAssertEqual(vm.selectedAssetForPreview?.assetId, target.assetId)
        vm.closePreview()
        XCTAssertNil(vm.selectedAssetForPreview)
    }

    @MainActor
    func testMediaStudioPromptAspectValidationAndMonotonicJobTransitions() async {
        let clock = MediaLiveViewTestClock()
        let client = PreviewMediaStudioClient(jobs: [])
        let vm = MediaStudioViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // Empty prompt rejected
        vm.generationDraft.prompt = "   "
        let emptyResult = await vm.enqueueGeneration()
        XCTAssertNil(emptyResult)
        if case .invalidPrompt? = vm.lastError {} else {
            XCTFail("Expected invalidPrompt error for empty prompt")
        }

        // Prompt exceeding MAX_MEDIA_PROMPT_CHARS rejected
        vm.generationDraft.prompt = String(repeating: "a", count: MAX_MEDIA_PROMPT_CHARS + 1)
        let tooLongResult = await vm.enqueueGeneration()
        XCTAssertNil(tooLongResult)
        if case .invalidPrompt? = vm.lastError {} else {
            XCTFail("Expected invalidPrompt error for oversized prompt")
        }

        // Invalid aspect ratios rejected
        vm.generationDraft.prompt = "Clean recessed studio enclosure"
        for invalidAspect in ["0:9", "65:1", "16x9", "16:9:1", ""] {
            vm.generationDraft.aspectRatio = invalidAspect
            let bad = await vm.enqueueGeneration()
            XCTAssertNil(bad)
            XCTAssertEqual(vm.lastError, .invalidAspectRatio(aspect: invalidAspect))
        }

        // Valid enqueue + monotonic progress + terminal immutability
        vm.generationDraft.aspectRatio = "16:9"
        guard let queued = await vm.enqueueGeneration() else {
            return XCTFail("Expected valid generation job to enqueue")
        }
        XCTAssertEqual(queued.status, .queued)
        XCTAssertEqual(queued.progressPercent, 0)
        XCTAssertEqual(queued.createdAtMs, clock.now())

        clock.advance(by: 1_500)
        let running40 = await vm.updateJobProgress(jobId: queued.jobId, nextStatus: .running, progressPercent: 40)
        XCTAssertEqual(running40?.status, .running)
        XCTAssertEqual(running40?.progressPercent, 40)

        // Regressive progress while running is rejected
        let regressive = await vm.updateJobProgress(jobId: queued.jobId, nextStatus: .running, progressPercent: 25)
        XCTAssertNil(regressive)
        XCTAssertEqual(vm.lastError, .invalidProgress(percent: 25))

        // Out-of-bounds progress rejected
        let overflow = await vm.updateJobProgress(jobId: queued.jobId, nextStatus: .running, progressPercent: 101)
        XCTAssertNil(overflow)
        XCTAssertEqual(vm.lastError, .invalidProgress(percent: 101))

        // Complete sets progress to 100 and freezes terminal state
        clock.advance(by: 2_000)
        let completed = await vm.updateJobProgress(
            jobId: queued.jobId,
            nextStatus: .completed,
            progressPercent: 95,
            outputAssetId: "asset-new-01"
        )
        XCTAssertEqual(completed?.status, .completed)
        XCTAssertEqual(completed?.progressPercent, 100)
        XCTAssertEqual(completed?.outputAssetId, "asset-new-01")
        XCTAssertTrue(vm.activeJobs.isEmpty)

        // Terminal immutability: cannot transition back to running or cancelled
        let illegalAfterComplete = await vm.updateJobProgress(jobId: queued.jobId, nextStatus: .running, progressPercent: 100)
        XCTAssertNil(illegalAfterComplete)
        XCTAssertEqual(
            vm.lastError,
            .invalidTransition(jobId: queued.jobId, from: .completed, to: .running)
        )
    }

    @MainActor
    func testMediaStudioExportDeleteConfirmationCacheEvictionAndOffline() async {
        let clock = MediaLiveViewTestClock()
        let client = PreviewMediaStudioClient()
        let vm = MediaStudioViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        let initialCacheCount = vm.cacheStats.entryCount
        let initialCacheBytes = vm.cacheStats.totalBytes
        XCTAssertEqual(initialCacheCount, 4)
        XCTAssertGreaterThan(initialCacheBytes, 0)

        guard let target = vm.assets.first(where: { $0.assetId == "asset-studio-01" }) else {
            return XCTFail("Missing asset-studio-01")
        }
        vm.openPreview(for: target)

        // Export success
        let exported = await vm.exportAsset(assetId: target.assetId, destination: "Photos Library")
        XCTAssertEqual(exported?.exportState, .exported(destination: "Photos Library"))
        XCTAssertEqual(vm.selectedAssetForPreview?.exportState, .exported(destination: "Photos Library"))

        // Export failure feedback
        await client.setForcedExportFailure(reason: "Disk full")
        let failedExport = await vm.exportAsset(assetId: target.assetId, destination: "Files")
        XCTAssertEqual(failedExport?.exportState, .failed(reason: "Disk full"))
        await client.setForcedExportFailure(reason: nil)

        // Delete requires explicit confirmation; cancel preserves asset
        vm.requestDeleteConfirmation(for: target)
        XCTAssertEqual(vm.deleteConfirmation.pendingAsset?.assetId, target.assetId)
        vm.cancelDeleteConfirmation()
        XCTAssertEqual(vm.deleteConfirmation, .none)
        XCTAssertTrue(vm.assets.contains(where: { $0.assetId == target.assetId }))

        // Confirm delete removes asset, closes preview, and evicts local preview cache entry
        vm.requestDeleteConfirmation(for: target)
        guard let deletePlan = await vm.confirmDeleteAsset() else {
            return XCTFail("Expected MediaDeletePlan on confirmed delete")
        }
        XCTAssertEqual(deletePlan.assetId, target.assetId)
        XCTAssertEqual(deletePlan.evictedLocalPath, "previews/asset-studio-01.thumb")
        XCTAssertNil(vm.selectedAssetForPreview)
        XCTAssertFalse(vm.assets.contains(where: { $0.assetId == target.assetId }))
        XCTAssertEqual(vm.cacheStats.entryCount, initialCacheCount - 1)
        XCTAssertLessThan(vm.cacheStats.totalBytes, initialCacheBytes)

        // Offline handling
        let offlineClient = PreviewMediaStudioClient(isOffline: true)
        let offlineVM = MediaStudioViewModel(client: offlineClient, nowProvider: { clock.now() })
        await offlineVM.load()
        if case .offline = offlineVM.loadState {} else {
            XCTFail("Expected offline load state")
        }
        if case .offline? = offlineVM.lastError {} else {
            XCTFail("Expected MediaStudioDomainError.offline")
        }
    }

    // MARK: - Live View Tests

    @MainActor
    func testLiveViewFailClosedCurtainDefaultsAndBlocksControlAndInput() async throws {
        let clock = MediaLiveViewTestClock()
        let client = PreviewLiveViewClient()

        // Newly opened session ALWAYS defaults fail-closed to awaitingVerification + frameRedacted
        let opened = try await client.openSession(
            sessionId: "lv-fresh-01",
            targetKind: .browserTab,
            targetId: "tab:new",
            accessMode: .control
        )
        XCTAssertEqual(opened.privacyCurtain, .engaged(reason: .awaitingVerification))
        XCTAssertTrue(opened.telemetry.frameRedacted)

        let vm = LiveViewViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()
        XCTAssertEqual(vm.loadState, .loaded)
        XCTAssertEqual(vm.selectedSession?.sessionId, "lv-browser-01")
        XCTAssertTrue(vm.isCurtainOverlayVisible)
        XCTAssertEqual(vm.activeCurtainReason, .awaitingVerification)

        // Curtain blocks takeControl & tap input
        await vm.takeControl()
        XCTAssertEqual(
            vm.lastError,
            .privacyCurtainActive(sessionId: "lv-browser-01", reason: .awaitingVerification)
        )
        XCTAssertFalse(vm.hasActiveLocalControlLease)

        let blockedTap = await vm.dispatchTap(x: 100, y: 100)
        XCTAssertNil(blockedTap)
        XCTAssertEqual(
            vm.lastError,
            .privacyCurtainActive(sessionId: "lv-browser-01", reason: .awaitingVerification)
        )
    }

    @MainActor
    func testLiveViewClearCurtainLeaseClampingAndLeaseExpiry() async {
        let clock = MediaLiveViewTestClock(startMs: 1_765_002_000_000)
        let client = PreviewLiveViewClient()
        let vm = LiveViewViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // Clear curtain via verified frame telemetry -> overlay hides
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2,
                frameWidth: 1440,
                frameHeight: 900,
                viewportWidth: 1440,
                viewportHeight: 900,
                capturedAtMs: clock.now(),
                ageMs: 14,
                curtainEngaged: false,
                curtainReason: nil
            )
        )
        XCTAssertFalse(vm.isCurtainOverlayVisible)

        // Acquire control lease with 30s TTL
        await vm.takeControl(ttlMs: 30_000)
        XCTAssertTrue(vm.hasActiveLocalControlLease)
        XCTAssertEqual(vm.selectedSession?.controlLease.holder, .localOperator)
        XCTAssertEqual(vm.leaseRemainingSeconds, 30)

        // Clamped tap coordinates outside [0, 1440] x [0, 900]
        guard let clampedTap = await vm.dispatchTap(x: 2_500.0, y: -40.0) else {
            return XCTFail("Expected clamped tap result")
        }
        XCTAssertTrue(clampedTap.wasClamped)
        XCTAssertEqual(clampedTap.clampedAction, .tap(x: 1_440.0, y: 0.0))

        // Clamped scroll deltas exceeding +/- 4096.0
        guard let clampedScroll = await vm.dispatchScroll(x: 500.0, y: 400.0, deltaX: 9_999.0, deltaY: -8_000.0) else {
            return XCTFail("Expected clamped scroll result")
        }
        XCTAssertTrue(clampedScroll.wasClamped)
        XCTAssertEqual(
            clampedScroll.clampedAction,
            .scroll(x: 500.0, y: 400.0, deltaX: MAX_LIVE_VIEW_SCROLL_DELTA, deltaY: -MAX_LIVE_VIEW_SCROLL_DELTA)
        )

        // Advance deterministic clock to lease expiry -> input rejected and lease revoked
        clock.advance(by: 30_000)
        let expiredResult = await vm.dispatchTap(x: 100.0, y: 100.0)
        XCTAssertNil(expiredResult)
        XCTAssertEqual(vm.lastError, .leaseExpired(sessionId: "lv-browser-01"))
        XCTAssertEqual(vm.selectedSession?.controlLease.holder, ControlLeaseHolder.none)
        XCTAssertFalse(vm.hasActiveLocalControlLease)
    }

    @MainActor
    func testLiveViewEmergencyStopRedactedKeystrokesAndBrowserOnlyHistoryGuard() async {
        let clock = MediaLiveViewTestClock(startMs: 1_765_003_000_000)
        let client = PreviewLiveViewClient()
        let vm = LiveViewViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // Verify direct action redaction for both description and debugDescription
        let secret = "s3cr3t-pass"
        let textAction = LiveViewInputAction.textInput(text: secret)
        XCTAssertEqual(String(describing: textAction), "TextInput { text: <11 bytes> }")
        XCTAssertEqual(String(reflecting: textAction), "TextInput { text: <11 bytes> }")
        XCTAssertFalse(String(describing: textAction).contains(secret))
        XCTAssertFalse(String(reflecting: textAction).contains(secret))

        let keyAction = LiveViewInputAction.keyPress(key: secret, down: true)
        XCTAssertEqual(String(describing: keyAction), "KeyPress { key: <redacted>, down: true }")
        XCTAssertEqual(String(reflecting: keyAction), "KeyPress { key: <redacted>, down: true }")
        XCTAssertFalse(String(describing: keyAction).contains(secret))
        XCTAssertFalse(String(reflecting: keyAction).contains(secret))

        // Clear curtain alone preserves frameRedacted=true until a verified clear frame arrives (fail-closed)
        await vm.updatePrivacyCurtain(.clear)
        XCTAssertTrue(vm.selectedSession?.telemetry.frameRedacted ?? false)
        XCTAssertTrue(vm.isCurtainOverlayVisible)

        // Verified clear frame lifts frameRedacted and hides overlay
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2,
                frameWidth: 1440,
                frameHeight: 900,
                viewportWidth: 1440,
                viewportHeight: 900,
                capturedAtMs: clock.now(),
                ageMs: 14,
                curtainEngaged: false,
                curtainReason: nil
            )
        )
        XCTAssertFalse(vm.isCurtainOverlayVisible)
        await vm.takeControl(ttlMs: 60_000)
        XCTAssertTrue(vm.hasActiveLocalControlLease)

        // Browser tab allows history navigation
        let navResult = await vm.navigateHistory(back: true)
        XCTAssertEqual(navResult?.clampedAction, .historyNavigate(back: true))

        // Send redacted text input & key press: wipes buffer and NEVER retains plaintext on ViewModel
        vm.pendingSecureText = secret
        guard let validatedText = await vm.sendRedactedTextInput() else {
            return XCTFail("Expected redacted text input to succeed")
        }
        XCTAssertEqual(vm.pendingSecureText, "")
        XCTAssertNil(vm.lastValidatedInput)
        XCTAssertEqual(vm.keystrokeState.dispatchedCount, 1)
        XCTAssertEqual(vm.keystrokeState.lastPayloadByteCount, secret.utf8.count)
        XCTAssertEqual(vm.keystrokeState.lastDispatchedAtMs, clock.now())
        XCTAssertEqual(vm.keystrokeState.confirmationLabel, "Sent 11 bytes redacted")
        XCTAssertFalse(String(describing: validatedText).contains(secret))
        XCTAssertFalse(String(reflecting: validatedText).contains(secret))
        XCTAssertFalse(String(describing: vm.keystrokeState).contains(secret))
        XCTAssertFalse(String(reflecting: vm.keystrokeState).contains(secret))
        XCTAssertFalse((vm.feedback?.message ?? "").contains(secret))

        let validatedKey = await vm.sendRedactedKeyPress(key: secret, down: true)
        XCTAssertNotNil(validatedKey)
        XCTAssertNil(vm.lastValidatedInput)
        XCTAssertFalse(String(describing: validatedKey!).contains(secret))

        // Engaging privacy curtain wipes pending secure text immediately
        vm.pendingSecureText = secret
        await vm.updatePrivacyCurtain(.engaged(reason: .secureField))
        XCTAssertEqual(vm.pendingSecureText, "")
        XCTAssertNil(vm.lastValidatedInput)
        XCTAssertTrue(vm.isCurtainOverlayVisible)

        // Emergency stop revokes lease, forces accessMode = .off, engages .accessOff curtain, and wipes pending text + input
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 3,
                frameWidth: 1440,
                frameHeight: 900,
                viewportWidth: 1440,
                viewportHeight: 900,
                capturedAtMs: clock.now(),
                ageMs: 12,
                curtainEngaged: false,
                curtainReason: nil
            )
        )
        await vm.takeControl(ttlMs: 60_000)
        _ = await vm.dispatchTap(x: 120, y: 120)
        XCTAssertNotNil(vm.lastValidatedInput)
        vm.pendingSecureText = secret
        await vm.emergencyStop()
        XCTAssertEqual(vm.pendingSecureText, "")
        XCTAssertNil(vm.lastValidatedInput)
        XCTAssertEqual(vm.selectedSession?.controlLease.holder, ControlLeaseHolder.none)
        XCTAssertEqual(vm.selectedSession?.accessMode, .off)
        XCTAssertEqual(vm.selectedSession?.privacyCurtain, .engaged(reason: .accessOff))
        XCTAssertTrue(vm.selectedSession?.telemetry.frameRedacted ?? false)
        XCTAssertTrue(vm.isCurtainOverlayVisible)

        // Browser-only history guard rejects non-browser targets (phone device)
        vm.selectSession("lv-phone-01")
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 5,
                frameWidth: 393,
                frameHeight: 852,
                viewportWidth: 393,
                viewportHeight: 852,
                capturedAtMs: clock.now(),
                ageMs: 16,
                curtainEngaged: false,
                curtainReason: nil
            )
        )
        await vm.takeControl(ttlMs: 60_000)
        let phoneNav = await vm.navigateHistory(back: true)
        XCTAssertNil(phoneNav)
        if case .invalidInputAction? = vm.lastError {} else {
            XCTFail("Expected invalidInputAction when navigating history on phoneDevice")
        }
    }
}
