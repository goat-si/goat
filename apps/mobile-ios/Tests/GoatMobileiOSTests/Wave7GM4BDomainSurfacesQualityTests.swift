import Foundation
import XCTest
@testable import GoatMobileiOSCore

// MARK: - Deterministic Concurrency Helpers

private final class Wave7GClock: @unchecked Sendable {
    private let lock = NSLock()
    private var currentMs: UInt64

    init(startMs: UInt64 = 1_767_000_000_000) {
        self.currentMs = startMs
    }

    func now() -> UInt64 {
        lock.withLock { currentMs }
    }

    func advance(by deltaMs: UInt64) {
        lock.withLock { currentMs &+= deltaMs }
    }
}

private actor AsyncGate {
    private var enteredWaiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?
    private var hasEntered = false
    private var isReleased = false

    func arriveAndWait() async {
        hasEntered = true
        if let enteredWaiter {
            self.enteredWaiter = nil
            enteredWaiter.resume()
        }
        if isReleased { return }
        await withCheckedContinuation { cont in
            releaseWaiter = cont
        }
    }

    func waitUntilArrived() async {
        if hasEntered { return }
        await withCheckedContinuation { cont in
            enteredWaiter = cont
        }
    }

    func release() {
        isReleased = true
        if let releaseWaiter {
            self.releaseWaiter = nil
            releaseWaiter.resume()
        }
    }
}

// MARK: - LiveView Spy & Race Client

private actor SpyLiveViewClient: LiveViewClientProtocol {
    private let inner: PreviewLiveViewClient
    private(set) var dispatchedActions: [LiveViewInputAction] = []
    private(set) var dispatchedEvents: [(sessionId: String, action: LiveViewInputAction)] = []
    private(set) var acceptedTimeline: [String] = []
    private(set) var controlLeaseRequiredErrors: Int = 0
    private var takeControlGate: AsyncGate?
    private var telemetryGate: AsyncGate?
    private var emergencyStopGates: [AsyncGate] = []
    private var keyDownGate: AsyncGate?
    private var keyUpGate: AsyncGate?
    private var cancelKeyUpBeforeAcceptRemaining = 0
    private var offlineNextKeyUp = false
    private var keyUpRetryGate: AsyncGate?
    private var keyUpArrivedGate: AsyncGate?
    private var cancelNextLoad = false
    private var cancelNextTakeControl = false
    private var dropSessionIdOnNextList: String?

    init(sessions: [LiveViewSession] = LiveViewSession.previewSessions) {
        self.inner = PreviewLiveViewClient(sessions: sessions)
    }

    func setTakeControlGate(_ gate: AsyncGate?) { takeControlGate = gate }
    func setTelemetryGate(_ gate: AsyncGate?) { telemetryGate = gate }
    func setEmergencyStopGate(_ gate: AsyncGate?) {
        if let gate {
            emergencyStopGates.append(gate)
        } else {
            emergencyStopGates.removeAll()
        }
    }
    func setKeyDownGate(_ gate: AsyncGate?) { keyDownGate = gate }
    func setKeyUpGate(_ gate: AsyncGate?) { keyUpGate = gate }
    func setCancelNextKeyUpBeforeAccept(_ cancel: Bool) { cancelKeyUpBeforeAcceptRemaining = cancel ? 1 : 0 }
    func setCancelKeyUpBeforeAcceptCount(_ count: Int) { cancelKeyUpBeforeAcceptRemaining = max(0, count) }
    func setOfflineNextKeyUp(_ offline: Bool) { offlineNextKeyUp = offline }
    func setKeyUpRetryGate(_ gate: AsyncGate?) { keyUpRetryGate = gate }
    func setKeyUpArrivedGate(_ gate: AsyncGate?) { keyUpArrivedGate = gate }
    func setCancelNextLoad(_ cancel: Bool) { cancelNextLoad = cancel }
    func setCancelNextTakeControl(_ cancel: Bool) { cancelNextTakeControl = cancel }
    func setDropSessionIdOnNextList(_ id: String?) { dropSessionIdOnNextList = id }

    func listSessions() async throws -> [LiveViewSession] {
        if cancelNextLoad {
            cancelNextLoad = false
            throw CancellationError()
        }
        let all = try await inner.listSessions()
        if let dropId = dropSessionIdOnNextList {
            dropSessionIdOnNextList = nil
            return all.filter { $0.sessionId != dropId }
        }
        return all
    }

    func openSession(
        sessionId: String, targetKind: LiveViewTargetKind, targetId: String, accessMode: LiveViewAccessMode
    ) async throws -> LiveViewSession {
        try await inner.openSession(sessionId: sessionId, targetKind: targetKind, targetId: targetId, accessMode: accessMode)
    }

    func setSessionStatus(sessionId: String, status: LiveViewSessionStatus) async throws -> LiveViewSession {
        try await inner.setSessionStatus(sessionId: sessionId, status: status)
    }

    func setAccessMode(sessionId: String, mode: LiveViewAccessMode) async throws -> LiveViewSession {
        try await inner.setAccessMode(sessionId: sessionId, mode: mode)
    }

    func setPrivacyCurtain(sessionId: String, state: PrivacyCurtainState) async throws -> LiveViewSession {
        try await inner.setPrivacyCurtain(sessionId: sessionId, state: state)
    }

    func ingestFrameTelemetry(sessionId: String, frame: LiveViewFrameTelemetryInput) async throws -> LiveViewSession {
        let updated = try await inner.ingestFrameTelemetry(sessionId: sessionId, frame: frame)
        if let gate = telemetryGate {
            telemetryGate = nil
            await gate.arriveAndWait()
        }
        return updated
    }

    func acquireControl(sessionId: String, nowMs: UInt64, ttlMs: UInt64) async throws -> LiveViewSession {
        if cancelNextTakeControl {
            cancelNextTakeControl = false
            throw CancellationError()
        }
        let updated = try await inner.acquireControl(sessionId: sessionId, nowMs: nowMs, ttlMs: ttlMs)
        if let gate = takeControlGate {
            takeControlGate = nil
            await gate.arriveAndWait()
        }
        return updated
    }

    func releaseControl(sessionId: String) async throws -> LiveViewSession {
        let updated = try await inner.releaseControl(sessionId: sessionId)
        acceptedTimeline.append("releaseControl:\(sessionId)")
        return updated
    }

    func dispatchInput(sessionId: String, action: LiveViewInputAction, nowMs: UInt64) async throws -> ValidatedLiveViewInput {
        if case .keyPress(_, let down) = action, !down {
            if offlineNextKeyUp {
                offlineNextKeyUp = false
                throw LiveViewDomainError.offline(reason: "Transient disconnect before key-up")
            }
            if cancelKeyUpBeforeAcceptRemaining > 0 {
                cancelKeyUpBeforeAcceptRemaining -= 1
                throw CancellationError()
            }
            if let retryGate = keyUpRetryGate {
                keyUpRetryGate = nil
                await retryGate.arriveAndWait()
            }
        }
        let validated: ValidatedLiveViewInput
        do {
            validated = try await inner.dispatchInput(sessionId: sessionId, action: action, nowMs: nowMs)
        } catch let error as LiveViewDomainError {
            if case .controlLeaseRequired = error {
                controlLeaseRequiredErrors += 1
            }
            throw error
        }
        dispatchedActions.append(action)
        dispatchedEvents.append((sessionId: sessionId, action: action))
        switch action {
        case .keyPress(let key, let down):
            acceptedTimeline.append("\(down ? "down" : "up"):\(sessionId):\(key)")
        default:
            break
        }
        if case .keyPress(_, let down) = action {
            if down, let gate = keyDownGate {
                keyDownGate = nil
                await gate.arriveAndWait()
            } else if !down {
                if let upGate = keyUpGate {
                    keyUpGate = nil
                    await upGate.arriveAndWait()
                    throw CancellationError()
                }
                if let gate = keyUpArrivedGate {
                    keyUpArrivedGate = nil
                    await gate.release()
                }
            }
        }
        return validated
    }

    func emergencyStop(sessionId: String) async throws -> LiveViewSession {
        if !emergencyStopGates.isEmpty {
            let gate = emergencyStopGates.removeFirst()
            await gate.arriveAndWait()
        }
        return try await inner.emergencyStop(sessionId: sessionId)
    }
}

// MARK: - GitWrite Spy & Repo-Switch Client

private actor SpyGitWriteClient: GitWriteClientProtocol {
    private var inner: PreviewGitWriteClient
    private var nextSnapshotOverride: GitRepoSnapshot?
    private var discardGate: AsyncGate?
    private var cancelNextLoad = false
    private var failNextLoad = false
    private(set) var discardCallCount = 0
    private(set) var stashCallCount = 0

    init(snapshot: GitRepoSnapshot) {
        self.inner = PreviewGitWriteClient(snapshot: snapshot)
    }

    func swapRepoSnapshot(_ snapshot: GitRepoSnapshot) {
        self.inner = PreviewGitWriteClient(snapshot: snapshot)
        self.nextSnapshotOverride = snapshot
    }

    func setDiscardGate(_ gate: AsyncGate?) { discardGate = gate }
    func setCancelNextLoad(_ cancel: Bool) { cancelNextLoad = cancel }
    func setFailNextLoad(_ fail: Bool) { failNextLoad = fail }

    func loadSnapshot() async throws -> GitRepoSnapshot {
        if cancelNextLoad {
            cancelNextLoad = false
            throw CancellationError()
        }
        if failNextLoad {
            failNextLoad = false
            throw GitWriteDomainError.offline("Temporary disconnect")
        }
        if let override = nextSnapshotOverride {
            nextSnapshotOverride = nil
            return override
        }
        return try await inner.loadSnapshot()
    }

    func stage(paths: [String]) async throws -> GitRepoSnapshot { try await inner.stage(paths: paths) }
    func unstage(paths: [String]) async throws -> GitRepoSnapshot { try await inner.unstage(paths: paths) }
    func commit(draft: GitCommitDraft) async throws -> GitRepoSnapshot { try await inner.commit(draft: draft) }
    func checkoutBranch(name: String) async throws -> GitRepoSnapshot { try await inner.checkoutBranch(name: name) }
    func createBranch(name: String, baseRef: String?, checkout: Bool) async throws -> GitRepoSnapshot {
        try await inner.createBranch(name: name, baseRef: baseRef, checkout: checkout)
    }
    func switchWorktree(path: String) async throws -> GitRepoSnapshot { try await inner.switchWorktree(path: path) }
    func createWorktree(branch: String, worktreePath: String, baseRef: String?) async throws -> GitRepoSnapshot {
        try await inner.createWorktree(branch: branch, worktreePath: worktreePath, baseRef: baseRef)
    }
    func requestConfirmation(action: GitWriteAction, targets: [String], nowMs: UInt64) async throws -> GitConfirmationChallenge {
        try await inner.requestConfirmation(action: action, targets: targets, nowMs: nowMs)
    }

    func discardChanges(paths: [String], confirmationToken: String?, nowMs: UInt64) async throws -> GitRepoSnapshot {
        discardCallCount += 1
        if let gate = discardGate {
            discardGate = nil
            await gate.arriveAndWait()
        }
        return try await inner.discardChanges(paths: paths, confirmationToken: confirmationToken, nowMs: nowMs)
    }

    func stash(message: String?, includeUntracked: Bool, confirmationToken: String?, nowMs: UInt64) async throws -> GitRepoSnapshot {
        stashCallCount += 1
        return try await inner.stash(message: message, includeUntracked: includeUntracked, confirmationToken: confirmationToken, nowMs: nowMs)
    }
}

// MARK: - Notes Spy Client

private actor SpyNotesClient: NotesClientProtocol {
    private let inner: PreviewNotesClient
    private(set) var saveNoteCallCount = 0
    private(set) var recordedConflicts: [NoteConflict] = []
    private var cancelNextLoad = false
    private var loadGate: AsyncGate?
    private var saveGate: AsyncGate?
    private var createGate: AsyncGate?
    private var deleteGate: AsyncGate?
    private var resolveConflictGate: AsyncGate?
    private var gatedLoadResult: [NoteRecord]?
    private var nextImmediateLoadOverride: [NoteRecord]?

    init(records: [NoteRecord]) {
        self.inner = PreviewNotesClient(records: records)
    }

    func setCancelNextLoad(_ cancel: Bool) { cancelNextLoad = cancel }
    func setSaveGate(_ gate: AsyncGate?) { saveGate = gate }
    func setCreateGate(_ gate: AsyncGate?) { createGate = gate }
    func setDeleteGate(_ gate: AsyncGate?) { deleteGate = gate }
    func setResolveConflictGate(_ gate: AsyncGate?) { resolveConflictGate = gate }
    func setNextImmediateLoadOverride(_ records: [NoteRecord]?) { nextImmediateLoadOverride = records }
    func setNextLoadGate(_ gate: AsyncGate?, overrideRecords: [NoteRecord]?) {
        self.loadGate = gate
        self.gatedLoadResult = overrideRecords
    }

    func loadCatalog() async throws -> [NoteRecord] {
        if cancelNextLoad {
            cancelNextLoad = false
            throw CancellationError()
        }
        if let override = nextImmediateLoadOverride {
            nextImmediateLoadOverride = nil
            return override
        }
        if let gate = loadGate {
            let result = gatedLoadResult
            loadGate = nil
            gatedLoadResult = nil
            await gate.arriveAndWait()
            if let result { return result }
        }
        return try await inner.loadCatalog()
    }

    func createNote(kind: NoteItemKind, title: String, body: String, tags: [String], nowMs: UInt64) async throws -> NoteRecord {
        if let gate = createGate {
            createGate = nil
            await gate.arriveAndWait()
        }
        return try await inner.createNote(kind: kind, title: title, body: body, tags: tags, nowMs: nowMs)
    }

    func saveNote(
        noteId: String, expectedVersion: UInt64, title: String, body: String, tags: [String], nowMs: UInt64
    ) async throws -> NoteRecord {
        saveNoteCallCount += 1
        if let gate = saveGate {
            saveGate = nil
            await gate.arriveAndWait()
        }
        return try await inner.saveNote(
            noteId: noteId, expectedVersion: expectedVersion, title: title, body: body, tags: tags, nowMs: nowMs
        )
    }

    func upsertRemoteNote(_ record: NoteRecord) async throws -> NoteRecord {
        try await inner.upsertRemoteNote(record)
    }

    func recordRemoteConflict(_ conflict: NoteConflict) async {
        recordedConflicts.append(conflict)
        await inner.recordRemoteConflict(conflict)
    }

    func resolveConflict(
        noteId: String, strategy: NoteConflictResolution, localTitle: String,
        localBody: String, localTags: [String], nowMs: UInt64
    ) async throws -> NoteConflictOutcome {
        try await resolveConflict(
            noteId: noteId, strategy: strategy, localTitle: localTitle, localBody: localBody, localTags: localTags,
            expectedRemoteVersion: nil, nowMs: nowMs
        )
    }

    func resolveConflict(
        noteId: String, strategy: NoteConflictResolution, localTitle: String,
        localBody: String, localTags: [String], expectedRemoteVersion: UInt64?, nowMs: UInt64
    ) async throws -> NoteConflictOutcome {
        if let gate = resolveConflictGate {
            resolveConflictGate = nil
            await gate.arriveAndWait()
        }
        return try await inner.resolveConflict(
            noteId: noteId, strategy: strategy, localTitle: localTitle, localBody: localBody, localTags: localTags,
            expectedRemoteVersion: expectedRemoteVersion, nowMs: nowMs
        )
    }

    func deleteNote(noteId: String) async throws {
        try await inner.deleteNote(noteId: noteId)
    }

    func deleteNote(noteId: String, expectedVersion: UInt64?) async throws {
        if let gate = deleteGate {
            deleteGate = nil
            await gate.arriveAndWait()
        }
        try await inner.deleteNote(noteId: noteId, expectedVersion: expectedVersion)
    }
}

// MARK: - Memory Cancellation Spy Client

private actor SpyMemoryClient: MemoryClientProtocol {
    private let inner: PreviewMemoryClient
    private var cancelNextLoad = false

    init(entries: [MemoryEntry] = MemoryEntry.previewCatalog) {
        self.inner = PreviewMemoryClient(entries: entries)
    }

    func setCancelNextLoad(_ cancel: Bool) { cancelNextLoad = cancel }

    func loadSnapshot() async throws -> MemorySnapshot {
        if cancelNextLoad {
            cancelNextLoad = false
            throw CancellationError()
        }
        return try await inner.loadSnapshot()
    }

    func queueEdit(entryId: String, expectedRevision: String, title: String, content: String, tags: [String], nowMs: UInt64) async throws -> PendingMemoryMutation {
        try await inner.queueEdit(entryId: entryId, expectedRevision: expectedRevision, title: title, content: content, tags: tags, nowMs: nowMs)
    }

    func queueDelete(entryId: String, expectedRevision: String, reason: String?, nowMs: UInt64) async throws -> PendingMemoryMutation {
        try await inner.queueDelete(entryId: entryId, expectedRevision: expectedRevision, reason: reason, nowMs: nowMs)
    }

    func cancelMutation(mutationId: String) async throws {
        try await inner.cancelMutation(mutationId: mutationId)
    }

    func commitMutation(mutationId: String, nowMs: UInt64) async throws -> MemorySnapshot {
        try await inner.commitMutation(mutationId: mutationId, nowMs: nowMs)
    }

    func setIncompleteScan(_ incomplete: Bool, reason: String?) async {
        await inner.setIncompleteScan(incomplete, reason: reason)
    }
}

// MARK: - MediaStudio Spy & Race Client

private actor SpyMediaStudioClient: MediaStudioClientProtocol {
    private let inner: PreviewMediaStudioClient
    private var gatesByQuery: [String: AsyncGate] = [:]
    private var cancelNextLoad = false
    private(set) var deletedAssetIds: [String] = []

    init(assets: [MediaAsset] = MediaAsset.previewCatalog, jobs: [MediaGenerationJob] = []) {
        self.inner = PreviewMediaStudioClient(assets: assets, jobs: jobs)
    }

    func setGate(_ gate: AsyncGate, forQuery query: String) {
        gatesByQuery[query] = gate
    }

    func setCancelNextLoad(_ cancel: Bool) {
        cancelNextLoad = cancel
    }

    func loadSnapshot(filter: MediaGalleryFilter) async throws -> MediaStudioSnapshot {
        if cancelNextLoad {
            cancelNextLoad = false
            throw CancellationError()
        }
        if let gate = gatesByQuery.removeValue(forKey: filter.query) {
            await gate.arriveAndWait()
        }
        return try await inner.loadSnapshot(filter: filter)
    }

    func enqueueGenerationJob(
        provider: String, modelId: String, kind: MediaAssetKind,
        aspectRatio: String, prompt: String, nowMs: UInt64
    ) async throws -> MediaGenerationJob {
        try await inner.enqueueGenerationJob(
            provider: provider, modelId: modelId, kind: kind, aspectRatio: aspectRatio, prompt: prompt, nowMs: nowMs
        )
    }

    func updateJobProgress(
        jobId: String, nextStatus: MediaJobStatus, progressPercent: Int,
        outputAssetId: String?, errorMessage: String?, nowMs: UInt64
    ) async throws -> MediaGenerationJob {
        try await inner.updateJobProgress(
            jobId: jobId, nextStatus: nextStatus, progressPercent: progressPercent,
            outputAssetId: outputAssetId, errorMessage: errorMessage, nowMs: nowMs
        )
    }

    func exportAsset(assetId: String, destination: String) async throws -> MediaAsset {
        try await inner.exportAsset(assetId: assetId, destination: destination)
    }

    func deleteAsset(assetId: String) async throws -> MediaDeletePlan {
        deletedAssetIds.append(assetId)
        return try await inner.deleteAsset(assetId: assetId)
    }

    func previewCacheStats() async throws -> MediaPreviewCacheStats {
        try await inner.previewCacheStats()
    }
}

// MARK: - Wave 7G-iOS M4-B Domain Surfaces Quality Tests

final class Wave7GM4BDomainSurfacesQualityTests: XCTestCase {

    // MARK: - LiveView Safety P0s

    @MainActor
    func testLiveViewKeyTapSendsPairedKeyDownAndKeyUpWithoutStuckKeys() async {
        let clock = Wave7GClock()
        let client = SpyLiveViewClient()
        let vm = LiveViewViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        await vm.takeControl(ttlMs: 60_000)

        let result = await vm.sendRedactedKeyTap(key: "Return")
        XCTAssertNotNil(result)
        XCTAssertTrue(vm.activePressedKeys.isEmpty)

        let actions = await client.dispatchedActions
        XCTAssertEqual(actions, [
            .keyPress(key: "Return", down: true),
            .keyPress(key: "Return", down: false),
        ])

        // If a key is manually pressed down, releasing control flushes matching key-up first.
        _ = await vm.sendRedactedKeyPress(key: "Shift", down: true)
        XCTAssertTrue(vm.activePressedKeys.contains("Shift"))
        await vm.releaseControl()
        XCTAssertTrue(vm.activePressedKeys.isEmpty)

        let actionsAfterRelease = await client.dispatchedActions
        XCTAssertEqual(actionsAfterRelease.last, .keyPress(key: "Shift", down: false))
    }

    @MainActor
    func testLiveViewEnforcesLocalLeaseGateBeforeDispatchingInput() async {
        let clock = Wave7GClock()
        let client = SpyLiveViewClient()
        let vm = LiveViewViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // Clear curtain but DO NOT acquire control lease yet.
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 12, curtainEngaged: false, curtainReason: nil
            )
        )
        XCTAssertFalse(vm.isCurtainOverlayVisible)
        XCTAssertFalse(vm.hasActiveLocalControlLease)

        // All pointer, scroll, keyboard, and history calls MUST be blocked locally with ZERO RPCs sent.
        let blockedTap = await vm.dispatchTap(x: 100, y: 100)
        XCTAssertNil(blockedTap)
        XCTAssertEqual(vm.lastError, .controlLeaseRequired(sessionId: "lv-browser-01", holder: .none))
        let blockedScroll = await vm.dispatchScroll(x: 100, y: 100, deltaX: 0, deltaY: -40)
        XCTAssertNil(blockedScroll)
        vm.pendingSecureText = "secret"
        let blockedText = await vm.sendRedactedTextInput()
        XCTAssertNil(blockedText)
        let blockedKeyTap = await vm.sendRedactedKeyTap(key: "Escape")
        XCTAssertNil(blockedKeyTap)
        let blockedNav = await vm.navigateHistory(back: true)
        XCTAssertNil(blockedNav)

        let rpcCountWithoutLease = await client.dispatchedActions.count
        XCTAssertEqual(rpcCountWithoutLease, 0, "Local lease gate must reject input before sending any RPC")

        // Acquire short lease, let it expire, and verify expired tap also sends ZERO RPCs.
        await vm.takeControl(ttlMs: 5_000)
        clock.advance(by: 5_000)
        let expiredTap = await vm.dispatchTap(x: 50, y: 50)
        XCTAssertNil(expiredTap)
        XCTAssertEqual(vm.lastError, .leaseExpired(sessionId: "lv-browser-01"))
        let rpcCountAfterExpiry = await client.dispatchedActions.count
        XCTAssertEqual(rpcCountAfterExpiry, 0, "Expired local lease must be rejected locally before sending any RPC")
    }

    @MainActor
    func testLiveViewEmergencyStopWinsDeterministicallyOverInFlightAsyncRaces() async {
        let clock = Wave7GClock()
        let client = SpyLiveViewClient()
        let vm = LiveViewViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 12, curtainEngaged: false, curtainReason: nil
            )
        )

        let takeControlGate = AsyncGate()
        let telemetryGate = AsyncGate()
        await client.setTakeControlGate(takeControlGate)
        await client.setTelemetryGate(telemetryGate)

        let racingTakeControl = Task { @MainActor in
            await vm.takeControl(ttlMs: 60_000)
        }
        let racingTelemetry = Task { @MainActor in
            await vm.ingestTelemetry(
                LiveViewFrameTelemetryInput(
                    seq: 3, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                    capturedAtMs: clock.now() + 16, ageMs: 8, curtainEngaged: false, curtainReason: nil
                )
            )
        }

        await takeControlGate.waitUntilArrived()
        await telemetryGate.waitUntilArrived()

        // Fire Emergency Stop while takeControl and ingestTelemetry are still in-flight!
        await vm.emergencyStop()
        XCTAssertEqual(vm.selectedSession?.accessMode, .off)
        XCTAssertEqual(vm.selectedSession?.controlLease.holder, ControlLeaseHolder.none)
        XCTAssertEqual(vm.selectedSession?.privacyCurtain, .engaged(reason: .accessOff))
        XCTAssertTrue(vm.isCurtainOverlayVisible)

        // Release both late-arriving responses and prove Emergency Stop state is never overwritten.
        await takeControlGate.release()
        await telemetryGate.release()
        await racingTakeControl.value
        await racingTelemetry.value

        XCTAssertEqual(vm.selectedSession?.accessMode, .off)
        XCTAssertEqual(vm.selectedSession?.controlLease.holder, ControlLeaseHolder.none)
        XCTAssertEqual(vm.selectedSession?.privacyCurtain, .engaged(reason: .accessOff))
        XCTAssertTrue(vm.selectedSession?.telemetry.frameRedacted ?? false)
        XCTAssertTrue(vm.isCurtainOverlayVisible)
        XCTAssertFalse(vm.hasActiveLocalControlLease)
    }

    @MainActor
    func testLiveViewCancellationErrorIsNotSwallowedIntoFailedState() async {
        let client = SpyLiveViewClient()
        let vm = LiveViewViewModel(client: client)
        await client.setCancelNextLoad(true)

        await vm.load()
        if case .failed = vm.loadState {
            XCTFail("CancellationError must not transition loadState into .failed")
        }
    }

    // MARK: - GitWrite Safety & State P0s

    @MainActor
    func testGitWriteDestructiveConfirmationExposesExplicitPathsAndBranch() async throws {
        let clock = Wave7GClock()
        let client = PreviewGitWriteClient(snapshot: .previewDefault)
        let vm = GitWriteViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        let targets = [
            "apps/mobile-ios/Tests/GoatMobileiOSTests/M4BGitWriteTests.swift",
            "crates/goat2-client-core/src/domains/git_write/store.rs",
        ]
        await vm.requestDiscardConfirmation(paths: targets)
        let discardConfirm = try XCTUnwrap(vm.activeConfirmation)
        XCTAssertEqual(discardConfirm.branchName, "feat/m4b-git-write")
        XCTAssertEqual(discardConfirm.repoPath, "/Users/dev/goat")
        XCTAssertEqual(discardConfirm.displayAffectedPaths, targets.sorted())

        vm.cancelPendingChallenge()

        await vm.requestStashConfirmation(message: "wip", includeUntracked: true)
        let stashConfirm = try XCTUnwrap(vm.activeConfirmation)
        XCTAssertEqual(stashConfirm.branchName, "feat/m4b-git-write")
        XCTAssertEqual(stashConfirm.displayAffectedPaths.count, GitRepoSnapshot.previewDefault.files.count)
    }

    @MainActor
    func testGitWriteSwitchedRepoResetsStateEvenAcrossLoadLoadingTransition() async {
        let clock = Wave7GClock()
        let repoA = GitRepoSnapshot.previewDefault
        let repoB = GitRepoSnapshot(
            environmentId: "env-mac-studio",
            repoPath: "/Users/dev/other-repo",
            currentBranch: "main",
            hasMergeConflicts: false,
            files: [
                GitWorkingFile(
                    path: "README.md",
                    status: .modified, staged: false, unstaged: true, untracked: false, conflicted: false
                ),
            ],
            branches: ["main"],
            worktrees: [
                GitWorktreeSummary(path: "/Users/dev/other-repo", branch: "main", headSha: "9999999", isCurrent: true),
            ]
        )

        let client = SpyGitWriteClient(snapshot: repoA)
        let vm = GitWriteViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        vm.toggleStageSelection("crates/goat2-client-core/src/domains/git_write/store.rs")
        vm.commitDraft = GitCommitDraft(subject: "Draft on repo A", body: "details", amend: false)
        vm.stashMessage = "repo-a-stash"
        await vm.requestDiscardConfirmation(paths: ["crates/goat2-client-core/src/domains/git_write/store.rs"])
        XCTAssertNotNil(vm.activeConfirmation)

        // Swap to repo B and reload via load() (which sets loadState = .loading first!).
        await client.swapRepoSnapshot(repoB)
        await vm.load()

        XCTAssertEqual(vm.snapshot?.repoPath, "/Users/dev/other-repo")
        XCTAssertNil(vm.activeConfirmation, "switchedRepo must clear activeConfirmation after load()")
        XCTAssertTrue(vm.selectedStagePaths.isEmpty, "switchedRepo must clear selectedStagePaths after load()")
        XCTAssertEqual(vm.commitDraft, GitCommitDraft(), "switchedRepo must clear commitDraft after load()")
        XCTAssertEqual(vm.stashMessage, "", "switchedRepo must clear stashMessage after load()")
    }

    @MainActor
    func testGitWriteConfirmPendingChallengeGuardsDoubleSubmitArmedAndStaleBranch() async {
        let clock = Wave7GClock()
        let client = SpyGitWriteClient(snapshot: .previewDefault)
        let vm = GitWriteViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        let target = "crates/goat2-client-core/src/domains/git_write/store.rs"
        await vm.requestDiscardConfirmation(paths: [target])

        // 1. UI requireArmed guard refuses unarmed confirmation with 0 discard RPCs.
        await vm.confirmPendingChallenge(requireArmed: true)
        if case .confirmationRequired? = vm.lastError {
            // expected
        } else {
            XCTFail("Expected .confirmationRequired when unarmed and requireArmed == true")
        }
        let callsWhileUnarmed = await client.discardCallCount
        XCTAssertEqual(callsWhileUnarmed, 0)

        // 2. Concurrent double-submit sends at most 1 discard RPC.
        let gate = AsyncGate()
        await client.setDiscardGate(gate)
        vm.setConfirmationArmed(true)

        let first = Task { @MainActor in
            await vm.confirmPendingChallenge(requireArmed: true)
        }
        await gate.waitUntilArrived()

        let second = Task { @MainActor in
            await vm.confirmPendingChallenge(requireArmed: true)
        }
        await second.value
        await gate.release()
        await first.value

        let callsAfterDoubleSubmit = await client.discardCallCount
        XCTAssertEqual(callsAfterDoubleSubmit, 1, "Double-submit must never dispatch a second destructive RPC")

        // 3. Stale challenge after branch checkout is invalidated immediately.
        let untracked = "apps/mobile-ios/Tests/GoatMobileiOSTests/M4BGitWriteTests.swift"
        await vm.requestDiscardConfirmation(paths: [untracked])
        XCTAssertNotNil(vm.activeConfirmation)
        await vm.checkoutBranch("goat2")
        XCTAssertNil(vm.activeConfirmation, "Switching branch must invalidate pending destructive confirmation")
    }

    @MainActor
    func testGitWriteCancellationErrorDoesNotFailLoad() async {
        let client = SpyGitWriteClient(snapshot: .previewDefault)
        let vm = GitWriteViewModel(client: client)
        await client.setCancelNextLoad(true)

        await vm.load()
        if case .failed = vm.loadState {
            XCTFail("CancellationError must not transition GitWrite loadState to .failed")
        }
    }

    // MARK: - Notes Safety & State P0s

    @MainActor
    func testNotesDeleteRequiresExplicitConfirmationFlow() async {
        let client = PreviewNotesClient()
        let vm = NotesViewModel(client: client)
        await vm.load()
        guard let target = vm.records.first else {
            return XCTFail("Expected preview notes")
        }

        vm.requestDeleteConfirmation(for: target.noteId)
        XCTAssertEqual(vm.pendingDeleteConfirmation?.noteId, target.noteId)
        XCTAssertEqual(vm.pendingDeleteConfirmation?.title, target.title)
        XCTAssertEqual(vm.pendingDeleteConfirmation?.version, target.version)

        // Cancelling preserves the note.
        vm.cancelDeleteConfirmation()
        XCTAssertNil(vm.pendingDeleteConfirmation)
        XCTAssertTrue(vm.records.contains(where: { $0.noteId == target.noteId }))

        // Confirming deletes the exact note.
        vm.requestDeleteConfirmation(for: target.noteId)
        let deleted = await vm.confirmPendingDelete()
        XCTAssertTrue(deleted)
        XCTAssertNil(vm.pendingDeleteConfirmation)
        XCTAssertFalse(vm.records.contains(where: { $0.noteId == target.noteId }))
    }

    @MainActor
    func testNotesUnsavedDraftExitGuardBlocksSilentDiscard() async {
        let client = PreviewNotesClient()
        let vm = NotesViewModel(client: client)
        await vm.load()
        guard let target = vm.records.first else {
            return XCTFail("Expected preview notes")
        }

        // Clean draft closes immediately without prompting.
        vm.openNote(target)
        XCTAssertFalse(vm.hasUnsavedDraftChanges)
        XCTAssertTrue(vm.requestCloseEditor())
        XCTAssertNil(vm.editorState)
        XCTAssertFalse(vm.isDiscardDraftPromptPresented)

        // Dirty draft blocks immediate close and presents prompt.
        vm.openNote(target)
        vm.updateDraft(body: "Unsaved critical architecture note")
        XCTAssertTrue(vm.hasUnsavedDraftChanges)
        XCTAssertFalse(vm.requestCloseEditor())
        XCTAssertTrue(vm.isDiscardDraftPromptPresented)
        XCTAssertNotNil(vm.editorState)

        // Cancel prompt keeps editing.
        vm.cancelDiscardDraftPrompt()
        XCTAssertFalse(vm.isDiscardDraftPromptPresented)
        XCTAssertEqual(vm.editorState?.draft.body, "Unsaved critical architecture note")

        // Explicit confirm discards and closes.
        XCTAssertFalse(vm.requestCloseEditor())
        vm.confirmDiscardDraftAndClose()
        XCTAssertNil(vm.editorState)
        XCTAssertFalse(vm.isDiscardDraftPromptPresented)
    }

    @MainActor
    func testNotesReceiveRemoteNoteNeverInvokesSaveNoteOverwriteHack() async {
        let clock = Wave7GClock()
        let base = NoteRecord(
            noteId: "note-remote-1",
            kind: .note,
            title: "Original",
            body: "Base v1",
            tags: ["ios"],
            version: 1,
            updatedAtMs: 1_000
        )
        let client = SpyNotesClient(records: [base])
        let vm = NotesViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        vm.openNote(base)
        vm.updateDraft(title: "Local Draft", body: "Unsaved local edit")

        let remoteV2 = NoteRecord(
            noteId: "note-remote-1",
            kind: .note,
            title: "Remote V2",
            body: "Updated on desktop",
            tags: ["ios", "desktop"],
            version: 2,
            updatedAtMs: 2_000
        )
        await vm.receiveRemoteNote(remoteV2)

        let saveCalls = await client.saveNoteCallCount
        XCTAssertEqual(saveCalls, 0, "receiveRemoteNote must NEVER call saveNote as a conflict-priming hack")
        XCTAssertEqual(vm.activeConflict?.noteId, "note-remote-1")
        XCTAssertEqual(vm.activeConflict?.baseVersion, 1)
        XCTAssertEqual(vm.activeConflict?.remoteVersion, 2)

        // Conflict resolution still succeeds cleanly via client.recordRemoteConflict.
        let outcome = await vm.resolveConflict(.keepLocal)
        XCTAssertEqual(outcome?.resolution, .keepLocal)
        XCTAssertEqual(outcome?.updatedRecord?.version, 3)
        XCTAssertNil(vm.activeConflict)
    }

    @MainActor
    func testNotesCancellationAndStaleLoadGenerationDoNotDropNewerData() async {
        let newerRecord = NoteRecord(
            noteId: "note-newer", kind: .note, title: "Newer", body: "fresh", version: 2, updatedAtMs: 9_000
        )
        let staleRecord = NoteRecord(
            noteId: "note-stale", kind: .note, title: "Stale", body: "old", version: 1, updatedAtMs: 1_000
        )
        let client = SpyNotesClient(records: [newerRecord])
        let vm = NotesViewModel(client: client)

        // CancellationError must not set .failed
        await client.setCancelNextLoad(true)
        await vm.load()
        if case .failed = vm.loadState {
            XCTFail("CancellationError must not transition Notes loadState to .failed")
        }

        // Stale load returning after a newer load must be dropped.
        let gate = AsyncGate()
        await client.setNextLoadGate(gate, overrideRecords: [staleRecord])
        let slowLoad = Task { @MainActor in
            await vm.load()
        }
        await gate.waitUntilArrived()

        // Newer load completes first with newerRecord.
        await vm.load()
        XCTAssertEqual(vm.records.map(\.noteId), ["note-newer"])

        // Resume stale load and verify newerRecord is preserved.
        await gate.release()
        await slowLoad.value
        XCTAssertEqual(vm.records.map(\.noteId), ["note-newer"])
    }

    // MARK: - Memory Safety & Design P0s

    @MainActor
    func testMemoryDeleteAndFlushRequireExplicitConfirmationFlow() async {
        let clock = Wave7GClock()
        let client = PreviewMemoryClient(entries: MemoryEntry.previewCatalog)
        let vm = MemoryViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        guard let readOnly = vm.entries.first(where: { $0.readOnly }),
              let writable = vm.entries.first(where: { !$0.readOnly })
        else {
            return XCTFail("Missing preview memory entries")
        }

        // Read-only entry refuses delete confirmation.
        vm.requestDeleteConfirmation(for: readOnly)
        XCTAssertNil(vm.pendingDeleteConfirmation)
        XCTAssertNotNil(vm.actionErrorMessage)

        // Writable entry binds delete confirmation; cancelling leaves queue empty.
        vm.requestDeleteConfirmation(for: writable)
        XCTAssertEqual(vm.pendingDeleteConfirmation?.entryId, writable.entryId)
        XCTAssertEqual(vm.pendingDeleteConfirmation?.expectedRevision, writable.revision)
        vm.cancelDeleteConfirmation()
        XCTAssertNil(vm.pendingDeleteConfirmation)
        XCTAssertEqual(vm.pendingQueueCount, 0)

        // Confirming delete queues it; flush requires explicit flush confirmation.
        vm.requestDeleteConfirmation(for: writable)
        let queued = await vm.confirmPendingDelete(reason: "Obsolete")
        XCTAssertNotNil(queued)
        XCTAssertEqual(vm.pendingQueueCount, 1)

        vm.requestFlushConfirmation()
        XCTAssertEqual(vm.pendingFlushConfirmation?.deleteCount, 1)
        XCTAssertEqual(vm.pendingFlushConfirmation?.editCount, 0)
        vm.cancelFlushConfirmation()
        XCTAssertNil(vm.pendingFlushConfirmation)
        XCTAssertEqual(vm.pendingQueueCount, 1)

        vm.requestFlushConfirmation()
        let committed = await vm.confirmFlushPendingMutations()
        XCTAssertEqual(committed, 1)
        XCTAssertNil(vm.pendingFlushConfirmation)
        XCTAssertEqual(vm.pendingQueueCount, 0)
        XCTAssertNil(vm.entries.first(where: { $0.entryId == writable.entryId }))
    }

    @MainActor
    func testMemoryDuplicatePendingMutationsAreDeduplicatedWithoutCorruption() async {
        let clock = Wave7GClock()
        let client = PreviewMemoryClient(entries: MemoryEntry.previewCatalog)
        let vm = MemoryViewModel(client: client, nowProvider: {
            clock.advance(by: 10)
            return clock.now()
        })
        await vm.load()

        guard let target = vm.entries.first(where: { !$0.readOnly }) else {
            return XCTFail("Expected writable memory entry")
        }

        // Queue two edits and then a delete for the SAME entryId against the same revision.
        _ = await vm.queueEdit(
            entryId: target.entryId, expectedRevision: target.revision,
            title: "First edit", content: "Content 1", tags: ["a"]
        )
        _ = await vm.queueEdit(
            entryId: target.entryId, expectedRevision: target.revision,
            title: "Second edit", content: "Content 2", tags: ["b"]
        )
        XCTAssertEqual(vm.pendingQueueCount, 1, "Duplicate edit on same entryId must supersede prior queued mutation")

        _ = await vm.queueDelete(for: target, reason: "Replaced")
        XCTAssertEqual(vm.pendingQueueCount, 1, "Delete on same entryId must supersede prior queued edit")

        // Flush commits cleanly with zero spurious revision conflicts.
        let committed = await vm.flushPendingMutations()
        XCTAssertEqual(committed, 1)
        XCTAssertTrue(vm.conflictedMutations.isEmpty, "Deduplicated queue must not produce spurious conflicts")
        XCTAssertEqual(vm.pendingQueueCount, 0)
    }

    func testMemoryAndM4BRouteRegistryHaveZeroForbiddenAnatomicalBrainSymbols() {
        let forbidden = ["brain", "sparkles", "ghost", "rocket", "psychology"]
        for route in M4BRouteRegistry.allRoutes {
            let symbol = route.sfSymbol.lowercased()
            let androidIcon = route.androidIconToken.lowercased()
            for token in forbidden {
                XCTAssertFalse(symbol.contains(token), "M4BRoute.\(route) uses forbidden SF Symbol '\(route.sfSymbol)'")
                XCTAssertFalse(androidIcon.contains(token), "M4BRoute.\(route) uses forbidden Android icon '\(route.androidIconToken)'")
            }
        }
        XCTAssertEqual(M4BRoute.memory.sfSymbol, "archivebox")
    }

    @MainActor
    func testMemoryCancellationErrorDoesNotFailLoad() async {
        let client = SpyMemoryClient()
        let vm = MemoryViewModel(client: client)
        await client.setCancelNextLoad(true)

        await vm.load()
        if case .failed = vm.loadState {
            XCTFail("CancellationError must not transition Memory loadState to .failed")
        }
    }

    // MARK: - MediaStudio State P0s

    @MainActor
    func testMediaStudioStaleDeleteConfirmationCannotDeleteWrongAsset() async {
        let client = SpyMediaStudioClient()
        let vm = MediaStudioViewModel(client: client)
        await vm.load()

        guard let assetA = vm.assets.first(where: { $0.assetId == "asset-studio-01" }),
              let assetB = vm.assets.first(where: { $0.assetId == "asset-studio-02" })
        else {
            return XCTFail("Expected preview media assets")
        }

        // 1. Switching preview from assetA to assetB clears stale pending delete confirmation.
        vm.openPreview(for: assetA)
        vm.requestDeleteConfirmation(for: assetA)
        XCTAssertEqual(vm.deleteConfirmation.pendingAssetId, assetA.assetId)

        vm.openPreview(for: assetB)
        XCTAssertEqual(vm.deleteConfirmation, .none, "Switching preview must clear stale delete confirmation")
        let deletedAfterSwitch = await vm.confirmDeleteAsset(expectedAssetId: assetB.assetId)
        XCTAssertNil(deletedAfterSwitch)

        // 2. Mismatched expectedAssetId refuses delete and calls client 0 times.
        vm.openPreview(for: assetA)
        vm.requestDeleteConfirmation(for: assetA)
        let deletedOnMismatch = await vm.confirmDeleteAsset(expectedAssetId: assetB.assetId)
        XCTAssertNil(deletedOnMismatch)
        XCTAssertEqual(vm.deleteConfirmation, .none)

        // 3. Changing filter so assetA is excluded clears stale delete confirmation.
        vm.openPreview(for: assetA)
        vm.requestDeleteConfirmation(for: assetA)
        await vm.setKindFilter(.video)
        XCTAssertEqual(vm.deleteConfirmation, .none, "Filter change must clear stale pending delete confirmation")
        let deletedAfterFilter = await vm.confirmDeleteAsset()
        XCTAssertNil(deletedAfterFilter)

        let deletedIds = await client.deletedAssetIds
        XCTAssertTrue(deletedIds.isEmpty, "Stale delete confirmation must NEVER delete any asset")
    }

    @MainActor
    func testMediaStudioSearchFilterRaceCancelsStaleInFlightLoad() async {
        let client = SpyMediaStudioClient()
        let vm = MediaStudioViewModel(client: client)
        await vm.load()

        let slowQueryGate = AsyncGate()
        await client.setGate(slowQueryGate, forQuery: "a")

        // Start slow query "a" first.
        let staleSearchTask = Task { @MainActor in
            await vm.setSearchQuery("a")
        }
        await slowQueryGate.waitUntilArrived()

        // Newer query "telemetry" runs and finishes first (matches asset-studio-02 & asset-studio-03, unlike "a" which matches all 4).
        await vm.setSearchQuery("telemetry")
        XCTAssertEqual(vm.assets.map(\.assetId), ["asset-studio-02", "asset-studio-03"])

        // Resume older slow query "a" -> its stale snapshot MUST be dropped!
        await slowQueryGate.release()
        await staleSearchTask.value
        XCTAssertEqual(
            vm.assets.map(\.assetId),
            ["asset-studio-02", "asset-studio-03"],
            "Stale search load must not overwrite newer filter results"
        )
    }

    @MainActor
    func testMediaStudioCancellationErrorDoesNotFailLoad() async {
        let client = SpyMediaStudioClient()
        let vm = MediaStudioViewModel(client: client)
        await vm.load()
        XCTAssertEqual(vm.loadState, .loaded)

        await client.setCancelNextLoad(true)
        await vm.load()
        XCTAssertEqual(vm.loadState, .loaded, "Cancelled refresh must restore previous .loaded state")
    }

    // MARK: - C-Gate R1 Hardening Regression Proofs

    @MainActor
    func testLiveViewRefreshDuringPendingEmergencyStopCannotResurrectControl() async {
        let clock = Wave7GClock()
        let client = SpyLiveViewClient()
        let vm = LiveViewViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        await vm.takeControl(ttlMs: 60_000)
        XCTAssertTrue(vm.hasActiveLocalControlLease)

        // Delay emergencyStop RPC so a refresh runs WHILE emergencyStop is in flight.
        let stopGate = AsyncGate()
        await client.setEmergencyStopGate(stopGate)

        let stopTask = Task { @MainActor in
            await vm.emergencyStop()
        }
        await stopGate.waitUntilArrived()

        // Refresh starts AFTER emergencyStop incremented generation, while remote still has active lease.
        await vm.load()
        XCTAssertEqual(vm.selectedSession?.accessMode, .off)
        XCTAssertEqual(vm.selectedSession?.controlLease.holder, ControlLeaseHolder.none)
        XCTAssertTrue(vm.isCurtainOverlayVisible)
        let blockedTap = await vm.dispatchTap(x: 100, y: 100)
        XCTAssertNil(blockedTap, "Tap must be blocked while Emergency Stop is pending even after refresh")

        await stopGate.release()
        await stopTask.value
    }

    @MainActor
    func testLiveViewKeyTapCancellationMidFlightDispatchesKeyUpAndSelectSessionWipesSecret() async {
        let clock = Wave7GClock()
        let client = SpyLiveViewClient()
        let vm = LiveViewViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // Clear curtain on both lv-browser-01 and lv-phone-01 to test cross-session secret wiping.
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        await vm.takeControl(ttlMs: 60_000)

        // Buffer secret text on session A, switch to clear session B -> text MUST be wiped.
        vm.selectSession("lv-phone-01")
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 5, frameWidth: 393, frameHeight: 852, viewportWidth: 393, viewportHeight: 852,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        vm.selectSession("lv-browser-01")
        vm.pendingSecureText = "session-a-secret"
        vm.selectSession("lv-phone-01")
        XCTAssertEqual(vm.pendingSecureText, "", "Switching between clear sessions must unconditionally wipe pendingSecureText")

        // Switch back to lv-browser-01 and cancel sendRedactedKeyTap AFTER server accepted key-down.
        vm.selectSession("lv-browser-01")
        let keyDownGate = AsyncGate()
        let keyUpGate = AsyncGate()
        await client.setKeyDownGate(keyDownGate)
        await client.setKeyUpArrivedGate(keyUpGate)

        let tapTask = Task { @MainActor in
            _ = await vm.sendRedactedKeyTap(key: "Control")
        }
        await keyDownGate.waitUntilArrived()
        tapTask.cancel()
        await keyDownGate.release()
        await tapTask.value

        // Deterministically await the scheduled uncancelled key-up dispatch without any fixed sleep.
        await keyUpGate.arriveAndWait()

        let actions = await client.dispatchedActions
        XCTAssertEqual(actions, [
            .keyPress(key: "Control", down: true),
            .keyPress(key: "Control", down: false),
        ], "Mid-flight task cancellation after key-down must still send matching key-up")
    }

    @MainActor
    func testGitWriteConfirmationFailsClosedWithoutSnapshotAndRevalidatesStashAffectedSet() async {
        let clock = Wave7GClock()
        let client = SpyGitWriteClient(snapshot: .previewDefault)
        let vm = GitWriteViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // 1. Fail closed if snapshot becomes unavailable (e.g. failed refresh) while challenge is open.
        await vm.requestDiscardConfirmation(paths: ["crates/goat2-client-core/src/domains/git_write/store.rs"])
        vm.setConfirmationArmed(true)
        await client.setFailNextLoad(true)
        await vm.load()
        XCTAssertNil(vm.snapshot)

        await vm.confirmPendingChallenge(requireArmed: true)
        XCTAssertEqual(vm.lastError, .invalidConfirmationToken)
        let discardCount = await client.discardCallCount
        XCTAssertEqual(discardCount, 0, "Destructive confirmation must fail closed when snapshot is nil")

        // 2. Stash revalidates affected file set: newly staged file absent from confirmation rejects stash.
        await vm.load()
        await vm.requestStashConfirmation(message: "wip", includeUntracked: false)
        vm.setConfirmationArmed(true)
        // Stage the untracked file AFTER confirmation was requested (so it wasn't in tracked stash set!).
        await vm.stageSingleFile("apps/mobile-ios/Tests/GoatMobileiOSTests/M4BGitWriteTests.swift")
        await vm.confirmPendingChallenge(requireArmed: true)
        XCTAssertEqual(vm.lastError, .invalidConfirmationToken)
        let stashCount = await client.stashCallCount
        XCTAssertEqual(stashCount, 0, "Stash confirmation must reject if newly staged files were not in the approved set")
    }

    @MainActor
    func testNotesPreservesNewerEditsDuringSaveChecksDeleteRevisionAndBlocksStaleLoadOverMutation() async {
        let clock = Wave7GClock()
        let base = NoteRecord(
            noteId: "note-guard-1", kind: .note, title: "Title v1", body: "Body v1",
            tags: ["ios"], version: 1, updatedAtMs: 1_000
        )
        let client = SpyNotesClient(records: [base])
        let vm = NotesViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // 1. Continue typing during in-flight save -> newer local edits must be preserved with dirty == true.
        vm.openNote(base)
        vm.updateDraft(body: "Body v2 submitted")
        let saveGate = AsyncGate()
        await client.setSaveGate(saveGate)

        let saveTask = Task { @MainActor in
            _ = await vm.saveActiveDraft()
        }
        await saveGate.waitUntilArrived()
        vm.updateDraft(body: "Body v2 submitted + newer typing")
        await saveGate.release()
        await saveTask.value

        XCTAssertEqual(vm.editorState?.draft.baseVersion, 2)
        XCTAssertEqual(vm.editorState?.draft.body, "Body v2 submitted + newer typing")
        XCTAssertEqual(vm.editorState?.draft.dirty, true)

        // 1b. Deleting while dirty MUST be blocked until unsaved edits are saved or discarded.
        vm.requestDeleteConfirmation(for: "note-guard-1")
        XCTAssertNil(vm.pendingDeleteConfirmation, "Dirty draft must block delete confirmation")
        vm.confirmDiscardDraftAndClose()

        // 2. Delete confirmation checks revision: confirming captured v2 after remote bumped to v3 fails closed.
        vm.requestDeleteConfirmation(for: "note-guard-1")
        guard let capturedV2 = vm.pendingDeleteConfirmation else {
            return XCTFail("Expected delete confirmation target")
        }
        XCTAssertEqual(capturedV2.version, 2)

        let remoteV3 = NoteRecord(
            noteId: "note-guard-1", kind: .note, title: "Title v3", body: "Remote v3",
            tags: ["ios"], version: 3, updatedAtMs: 3_000
        )
        await vm.receiveRemoteNote(remoteV3)
        let deletedStale = await vm.confirmDelete(target: capturedV2)
        XCTAssertFalse(deletedStale, "Delete confirmation bound to v2 must not delete remote v3")
        XCTAssertEqual(vm.records.first(where: { $0.noteId == "note-guard-1" })?.version, 3)

        // 3. Stale catalog load returning after receiveRemoteNote(v4) must NOT overwrite v4 with v1.
        let loadGate = AsyncGate()
        await client.setNextLoadGate(loadGate, overrideRecords: [base])
        let staleLoad = Task { @MainActor in
            await vm.load()
        }
        await loadGate.waitUntilArrived()

        let remoteV4 = NoteRecord(
            noteId: "note-guard-1", kind: .note, title: "Title v4", body: "Remote v4",
            tags: ["ios"], version: 4, updatedAtMs: 4_000
        )
        await vm.receiveRemoteNote(remoteV4)
        await loadGate.release()
        await staleLoad.value

        XCTAssertEqual(vm.records.first(where: { $0.noteId == "note-guard-1" })?.version, 4)
    }

    @MainActor
    func testMemoryFlushRejectsUnapprovedDeletionAndInvalidReplacementPreservesQueuedEdit() async {
        let clock = Wave7GClock()
        let client = PreviewMemoryClient(entries: MemoryEntry.previewCatalog)
        let vm = MemoryViewModel(client: client, nowProvider: {
            clock.advance(by: 10)
            return clock.now()
        })
        await vm.load()

        guard let writable = vm.entries.first(where: { !$0.readOnly }) else {
            return XCTFail("Expected writable memory entry")
        }

        // 1. Valid queued edit must survive a subsequent invalid (empty-content) replacement attempt.
        let validEdit = await vm.queueEdit(
            entryId: writable.entryId, expectedRevision: writable.revision,
            title: "Valid title", content: "Valid body", tags: ["safe"]
        )
        XCTAssertNotNil(validEdit)
        XCTAssertEqual(vm.pendingQueueCount, 1)

        let invalidReplacement = await vm.queueEdit(
            entryId: writable.entryId, expectedRevision: writable.revision,
            title: "Broken", content: "   ", tags: []
        )
        XCTAssertNil(invalidReplacement)
        XCTAssertEqual(vm.pendingQueueCount, 1, "Invalid replacement must NOT destroy existing valid queued edit")
        XCTAssertEqual(vm.pendingMutations.first?.mutationId, validEdit?.mutationId)

        // 2. Flush confirmation captured with 0 deletes MUST reject if queue mutated to contain an unapproved delete.
        vm.requestFlushConfirmation()
        guard let approvedZeroDeleteSummary = vm.pendingFlushConfirmation else {
            return XCTFail("Expected flush confirmation summary")
        }
        XCTAssertEqual(approvedZeroDeleteSummary.editCount, 1)
        XCTAssertEqual(approvedZeroDeleteSummary.deleteCount, 0)

        // Replace edit with a delete after confirmation was opened.
        _ = await vm.queueDelete(for: writable, reason: "Unapproved delete")
        let committed = await vm.confirmFlush(summary: approvedZeroDeleteSummary)
        XCTAssertEqual(committed, 0, "Flush confirmation with 0 deletes must never commit an unapproved deletion")
        XCTAssertNotNil(vm.entries.first(where: { $0.entryId == writable.entryId }))
    }

    @MainActor
    func testConfirmationCapturedTargetsSurviveSwiftUIDismissalOrdering() async {
        // Notes: dialog dismissal clears pendingDeleteConfirmation before Task runs, captured target still succeeds.
        let notesVM = NotesViewModel(client: PreviewNotesClient())
        await notesVM.load()
        guard let note = notesVM.records.first else { return XCTFail("Missing note") }
        notesVM.requestDeleteConfirmation(for: note.noteId)
        guard let capturedNote = notesVM.pendingDeleteConfirmation else { return XCTFail("Missing target") }
        notesVM.cancelDeleteConfirmation()
        let deletedNote = await notesVM.confirmDelete(target: capturedNote)
        XCTAssertTrue(deletedNote)

        // MediaStudio: dialog dismissal clears deleteConfirmation before Task runs, captured (asset, epoch) still succeeds.
        let mediaVM = MediaStudioViewModel(client: SpyMediaStudioClient())
        await mediaVM.load()
        guard let asset = mediaVM.assets.first else { return XCTFail("Missing asset") }
        mediaVM.openPreview(for: asset)
        mediaVM.requestDeleteConfirmation(for: asset)
        let capturedAsset = mediaVM.deleteConfirmation.pendingAsset
        let capturedEpoch = mediaVM.deleteConfirmationEpoch
        mediaVM.cancelDeleteConfirmation()
        let plan = await mediaVM.confirmDeleteAsset(
            expectedAssetId: asset.assetId,
            capturedAsset: capturedAsset,
            confirmationEpoch: capturedEpoch
        )
        XCTAssertEqual(plan?.assetId, asset.assetId)
    }

    // MARK: - C-Gate R2 Hardening Regression Proofs

    @MainActor
    func testLiveViewTelemetryDuringPendingEmergencyStopAndAutomaticRefreshFallbackSafety() async {
        let clock = Wave7GClock()
        let client = SpyLiveViewClient()
        let vm = LiveViewViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        await vm.takeControl(ttlMs: 60_000)

        // 1. Delay emergencyStop RPC, refresh, and attempt clear telemetry -> must NEVER re-enable control.
        let stopGate = AsyncGate()
        await client.setEmergencyStopGate(stopGate)
        let stopTask = Task { @MainActor in
            await vm.emergencyStop()
        }
        await stopGate.waitUntilArrived()

        await vm.load()
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 3, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now() + 16, ageMs: 8, curtainEngaged: false, curtainReason: nil
            )
        )
        XCTAssertEqual(vm.selectedSession?.accessMode, .off)
        XCTAssertTrue(vm.isCurtainOverlayVisible)
        let blockedTap = await vm.dispatchTap(x: 100, y: 100)
        XCTAssertNil(blockedTap, "Telemetry during pending Emergency Stop must never permit taps")

        await stopGate.release()
        await stopTask.value

        // 2. Refresh fallback when selected session A disappears MUST wipe buffered secure text before adopting B.
        vm.selectSession("lv-phone-01")
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 5, frameWidth: 393, frameHeight: 852, viewportWidth: 393, viewportHeight: 852,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        vm.pendingSecureText = "phone-only-secret"
        await client.setDropSessionIdOnNextList("lv-phone-01")
        await vm.load()
        XCTAssertNotEqual(vm.selectedSession?.sessionId, "lv-phone-01")
        XCTAssertEqual(vm.pendingSecureText, "", "Automatic fallback to another session during load() must wipe pendingSecureText")
    }

    @MainActor
    func testLiveViewKeyUpCancellationRecoversAndNeverCrossesSessions() async {
        let clock = Wave7GClock()
        let client = SpyLiveViewClient()
        let vm = LiveViewViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // Make both browser and phone sessions clear and controllable.
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        await vm.takeControl(ttlMs: 60_000)

        vm.selectSession("lv-phone-01")
        await vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 5, frameWidth: 393, frameHeight: 852, viewportWidth: 393, viewportHeight: 852,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        await vm.takeControl(ttlMs: 60_000)

        // 1. Switch from browser to phone while browser key-down is paused -> key-up MUST go to browser, NOT phone.
        vm.selectSession("lv-browser-01")
        let keyDownGate = AsyncGate()
        let keyUpArrived = AsyncGate()
        await client.setKeyDownGate(keyDownGate)
        await client.setKeyUpArrivedGate(keyUpArrived)

        let tapTask = Task { @MainActor in
            _ = await vm.sendRedactedKeyTap(key: "Meta")
        }
        await keyDownGate.waitUntilArrived()
        vm.selectSession("lv-phone-01")
        await keyDownGate.release()
        await tapTask.value
        await keyUpArrived.arriveAndWait()

        let events = await client.dispatchedEvents
        let phoneMetaEvents = events.filter { $0.sessionId == "lv-phone-01" }
        XCTAssertTrue(phoneMetaEvents.isEmpty, "Key-up from session A must NEVER be dispatched to newly selected session B")
        XCTAssertTrue(events.contains(where: { $0.sessionId == "lv-browser-01" && $0.action == .keyPress(key: "Meta", down: false) }))

        // 2. Cancellation during key-up itself still schedules recovery key-up.
        vm.selectSession("lv-phone-01")
        let cancelKeyUpGate = AsyncGate()
        let recoveryKeyUpArrived = AsyncGate()
        await client.setKeyUpGate(cancelKeyUpGate)
        await client.setKeyUpArrivedGate(recoveryKeyUpArrived)

        let tapPhone = Task { @MainActor in
            _ = await vm.sendRedactedKeyTap(key: "Alt")
        }
        await cancelKeyUpGate.waitUntilArrived()
        await cancelKeyUpGate.release()
        await tapPhone.value
        await recoveryKeyUpArrived.arriveAndWait()

        let finalEvents = await client.dispatchedEvents
        let phoneAltUps = finalEvents.filter { $0.sessionId == "lv-phone-01" && $0.action == .keyPress(key: "Alt", down: false) }
        XCTAssertGreaterThanOrEqual(phoneAltUps.count, 2, "Cancelled key-up must trigger best-effort recovery key-up")
    }

    @MainActor
    func testGitWriteExternalBranchAndFileChangesRejectConfirmationAuthoritatively() async throws {
        let clock = Wave7GClock()
        let client = PreviewGitWriteClient(snapshot: .previewDefault)
        let vm = GitWriteViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // Request discard on feat/m4b-git-write, then change branch externally directly on client!
        let targetFile = "crates/goat2-client-core/src/domains/git_write/store.rs"
        await vm.requestDiscardConfirmation(paths: [targetFile])
        vm.setConfirmationArmed(true)
        _ = try await client.checkoutBranch(name: "goat2")

        await vm.confirmPendingChallenge(requireArmed: true)
        XCTAssertEqual(vm.lastError, .invalidConfirmationToken, "External branch switch must invalidate cached confirmation")
        let liveAfterBranch = try await client.loadSnapshot()
        XCTAssertTrue(liveAfterBranch.files.contains(where: { $0.path == targetFile }))

        // Request stash (tracked only), then externally stage untracked file directly on client!
        await vm.load()
        await vm.requestStashConfirmation(message: "wip", includeUntracked: false)
        vm.setConfirmationArmed(true)
        _ = try await client.stage(paths: ["apps/mobile-ios/Tests/GoatMobileiOSTests/M4BGitWriteTests.swift"])

        await vm.confirmPendingChallenge(requireArmed: true)
        XCTAssertEqual(vm.lastError, .invalidConfirmationToken, "Externally staged unlisted file must invalidate stash confirmation")
    }

    @MainActor
    func testNotesAtomicDeleteRejectsRevisionMismatchAndMediaStudioFilterRejectsCapturedDelete() async {
        // 1. Notes atomic client delete rejects deleting v2 when expectedVersion == 1.
        let noteV1 = NoteRecord(noteId: "note-atomic", kind: .note, title: "V1", body: "body", version: 1, updatedAtMs: 1_000)
        let noteV2 = NoteRecord(noteId: "note-atomic", kind: .note, title: "V2", body: "body2", version: 2, updatedAtMs: 2_000)
        let notesClient = PreviewNotesClient(records: [noteV1])
        let notesVM = NotesViewModel(client: notesClient)
        await notesVM.load()
        _ = try? await notesClient.upsertRemoteNote(noteV2)

        // VM still thinks local cache has v1, but authoritative client has v2 -> atomic delete MUST fail!
        notesVM.requestDeleteConfirmation(for: "note-atomic")
        let deletedAtomic = await notesVM.confirmPendingDelete()
        XCTAssertFalse(deletedAtomic, "Atomic delete must reject when authoritative revision advanced to v2")
        let catalogAfter = (try? await notesClient.loadCatalog()) ?? []
        XCTAssertEqual(catalogAfter.first?.version, 2)

        // 2. MediaStudio: after dialog dismissal clears .pending, a filter change MUST still invalidate captured delete!
        let mediaClient = SpyMediaStudioClient()
        let mediaVM = MediaStudioViewModel(client: mediaClient)
        await mediaVM.load()
        guard let imageAsset = mediaVM.assets.first(where: { $0.kind == .image }) else {
            return XCTFail("Expected image asset")
        }
        mediaVM.openPreview(for: imageAsset)
        mediaVM.requestDeleteConfirmation(for: imageAsset)
        let capturedAsset = mediaVM.deleteConfirmation.pendingAsset
        let capturedEpoch = mediaVM.deleteConfirmationEpoch
        // Dialog dismissal clears .pending first, then user filters to .video (excluding imageAsset).
        mediaVM.cancelDeleteConfirmation()
        mediaVM.filter.kind = .video
        mediaVM.scheduleFilterLoad()

        let deletedExcluded = await mediaVM.confirmDeleteAsset(
            expectedAssetId: imageAsset.assetId,
            capturedAsset: capturedAsset,
            confirmationEpoch: capturedEpoch
        )
        XCTAssertNil(deletedExcluded, "Captured confirmation must fail closed once filter excludes the asset")
        mediaVM.cancelPendingLoads()
        XCTAssertEqual(mediaVM.loadState, .loaded, "cancelPendingLoads must restore stable .loaded state")
    }

    @MainActor
    func testFinalCGateEdgeCasesOverlappingStopsNewDraftIdentityAndStaleMediaEpoch() async throws {
        // 1. LiveView: two TRULY overlapping emergency stops stay locked until BOTH finish.
        let clock = Wave7GClock()
        let liveClient = SpyLiveViewClient()
        let liveVM = LiveViewViewModel(client: liveClient, nowProvider: { clock.now() })
        await liveVM.load()
        await liveVM.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        await liveVM.takeControl(ttlMs: 60_000)

        let stop1Gate = AsyncGate()
        let stop2Gate = AsyncGate()
        await liveClient.setEmergencyStopGate(stop1Gate)
        await liveClient.setEmergencyStopGate(stop2Gate)
        let stop1Task = Task { @MainActor in await liveVM.emergencyStop() }
        await stop1Gate.waitUntilArrived()
        let stop2Task = Task { @MainActor in await liveVM.emergencyStop() }
        await stop2Gate.waitUntilArrived()

        // Complete stop 1 while stop 2 is still pending -> re-enable MUST still be blocked!
        await stop1Gate.release()
        await stop1Task.value
        await liveVM.updateAccessMode(.control)
        XCTAssertEqual(liveVM.selectedSession?.accessMode, .off)
        await stop2Gate.release()
        await stop2Task.value

        // 1b. LiveView: releaseControl() while key-down is suspended awaits key-down and sends key-up BEFORE revoking lease!
        let liveClient2 = SpyLiveViewClient()
        let liveVM2 = LiveViewViewModel(client: liveClient2, nowProvider: { clock.now() })
        await liveVM2.load()
        await liveVM2.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        await liveVM2.takeControl(ttlMs: 60_000)
        let sessionId2 = try XCTUnwrap(liveVM2.selectedSession?.sessionId)
        let downGate = AsyncGate()
        await liveClient2.setKeyDownGate(downGate)
        let tapTask = Task { @MainActor in _ = await liveVM2.sendRedactedKeyTap(key: "Shift") }
        await downGate.waitUntilArrived()
        let releaseTask = Task { @MainActor in await liveVM2.releaseControl() }
        while !liveVM2.isReleasingControl {
            await Task.yield()
        }
        let rejectedWhileReleasing = await liveVM2.dispatchTap(x: 100, y: 100)
        XCTAssertNil(rejectedWhileReleasing, "releaseControl must block new input while draining in-flight key-downs")
        await downGate.release()
        await tapTask.value
        await releaseTask.value
        let timeline2 = await liveClient2.acceptedTimeline
        XCTAssertEqual(timeline2, [
            "down:\(sessionId2):Shift",
            "up:\(sessionId2):Shift",
            "releaseControl:\(sessionId2)",
        ], "Accepted timeline must strictly order key-down -> key-up -> lease revocation")
        let leaseErrors2 = await liveClient2.controlLeaseRequiredErrors
        XCTAssertEqual(leaseErrors2, 0)

        // 2. Notes: truly overlapping create A -> discard -> open new draft B -> complete A -> B never adopts A's ID.
        let notesClient = SpyNotesClient(records: [])
        let notesVM = NotesViewModel(client: notesClient)
        await notesVM.load()
        let createGate = AsyncGate()
        await notesClient.setCreateGate(createGate)
        notesVM.openNewNote(kind: .note)
        notesVM.updateDraft(title: "Draft A", body: "Body A")
        let saveATask = Task { @MainActor in _ = await notesVM.saveActiveDraft() }
        await createGate.waitUntilArrived()
        notesVM.confirmDiscardDraftAndClose()
        notesVM.openNewNote(kind: .note)
        notesVM.updateDraft(title: "Draft B", body: "Body B")
        await createGate.release()
        await saveATask.value
        XCTAssertEqual(notesVM.editorState?.isNewNote, true)
        XCTAssertEqual(notesVM.editorState?.draft.title, "Draft B")
        XCTAssertEqual(notesVM.editorState?.draft.noteId, "")

        // 2b. Notes: typing while confirmed delete is in flight preserves dirty edits as a new draft (never silently erased).
        let noteAId = try XCTUnwrap(notesVM.records.first?.noteId)
        guard let noteA = notesVM.records.first else { return XCTFail("Missing note A") }
        notesVM.closeEditor()
        notesVM.openNote(noteA)
        notesVM.requestDeleteConfirmation(for: noteAId)
        let delGate = AsyncGate()
        await notesClient.setDeleteGate(delGate)
        let delTask = Task { @MainActor in _ = await notesVM.confirmPendingDelete() }
        await delGate.waitUntilArrived()
        notesVM.updateDraft(body: "Typed during delete")
        await delGate.release()
        await delTask.value
        XCTAssertNotNil(notesVM.editorState, "Dirty edits typed during delete must be preserved as a detached draft")
        XCTAssertEqual(notesVM.editorState?.isNewNote, true)
        XCTAssertEqual(notesVM.editorState?.draft.body, "Typed during delete")

        // 3. MediaStudio: stale epoch 1 approval MUST be rejected even if a newer confirmation exists for the same asset!
        let mediaClient = SpyMediaStudioClient()
        let mediaVM = MediaStudioViewModel(client: mediaClient)
        await mediaVM.load()
        guard let assetA = mediaVM.assets.first(where: { $0.assetId == "asset-studio-01" }),
              let assetB = mediaVM.assets.first(where: { $0.assetId == "asset-studio-02" })
        else {
            return XCTFail("Expected preview assets")
        }
        mediaVM.openPreview(for: assetA)
        mediaVM.requestDeleteConfirmation(for: assetA)
        let staleEpoch = mediaVM.deleteConfirmationEpoch
        mediaVM.cancelDeleteConfirmation()
        mediaVM.openPreview(for: assetB)
        mediaVM.openPreview(for: assetA)
        mediaVM.requestDeleteConfirmation(for: assetA)
        XCTAssertNotEqual(mediaVM.deleteConfirmationEpoch, staleEpoch)

        let deletedWithStaleEpoch = await mediaVM.confirmDeleteAsset(
            expectedAssetId: assetA.assetId,
            capturedAsset: assetA,
            confirmationEpoch: staleEpoch
        )
        XCTAssertNil(deletedWithStaleEpoch, "Stale approval epoch must be rejected even when a newer confirmation is pending")
        let deletedIds = await mediaClient.deletedAssetIds
        XCTAssertTrue(deletedIds.isEmpty)
    }

    @MainActor
    func testCancelledReleaseKeyUpStaleConflictRefreshAndConflictTypingPreservation() async throws {
        // 1. LiveView: cancelling releaseControl()'s first key-up before acceptance must await uncancelled retry BEFORE lease revocation.
        let clock = Wave7GClock()
        let liveClient = SpyLiveViewClient()
        let liveVM = LiveViewViewModel(client: liveClient, nowProvider: { clock.now() })
        await liveVM.load()
        await liveVM.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        await liveVM.takeControl(ttlMs: 60_000)
        let sessionId = try XCTUnwrap(liveVM.selectedSession?.sessionId)

        let downGate = AsyncGate()
        let retryGate = AsyncGate()
        await liveClient.setKeyDownGate(downGate)
        await liveClient.setCancelNextKeyUpBeforeAccept(true)
        await liveClient.setKeyUpRetryGate(retryGate)

        let tapTask = Task { @MainActor in _ = await liveVM.sendRedactedKeyTap(key: "Meta") }
        await downGate.waitUntilArrived()
        let releaseTask = Task { @MainActor in await liveVM.releaseControl() }
        while !liveVM.isReleasingControl {
            await Task.yield()
        }
        let blocked = await liveVM.dispatchTap(x: 50, y: 50)
        XCTAssertNil(blocked)
        await downGate.release()
        await tapTask.value

        // Retry key-up is now gated; lease MUST NOT be revoked yet!
        await retryGate.waitUntilArrived()
        let timelineBeforeRetry = await liveClient.acceptedTimeline
        XCTAssertEqual(timelineBeforeRetry, ["down:\(sessionId):Meta"], "Lease must not be revoked while key-up recovery is in flight")
        await retryGate.release()
        await releaseTask.value

        let finalTimeline = await liveClient.acceptedTimeline
        XCTAssertEqual(finalTimeline, [
            "down:\(sessionId):Meta",
            "up:\(sessionId):Meta",
            "releaseControl:\(sessionId)",
        ], "Uncancelled key-up retry must complete BEFORE releaseControl revokes the lease")
        let leaseErrors = await liveClient.controlLeaseRequiredErrors
        XCTAssertEqual(leaseErrors, 0, "Key-up retry must never fail with controlLeaseRequired")
        XCTAssertTrue(liveVM.activePressedKeys.isEmpty)

        // 2. Notes: when remote advances v2 -> v3 and conflict refresh returns stale v2 OR CancellationError,
        //    ViewModel must NEVER register a fabricated v3 conflict with v2 body, and a second Keep Local must stay rejected.
        let v1 = NoteRecord(
            noteId: "note-conflict-v3",
            kind: .note,
            title: "Original",
            body: "v1 body",
            tags: ["ops"],
            version: 1,
            updatedAtMs: 1_700_000_000_000
        )
        let v2 = NoteRecord(
            noteId: "note-conflict-v3",
            kind: .note,
            title: "Remote v2",
            body: "v2 body",
            tags: ["ops"],
            version: 2,
            updatedAtMs: 1_700_000_001_000
        )
        let v3 = NoteRecord(
            noteId: "note-conflict-v3",
            kind: .note,
            title: "Remote v3 unseen",
            body: "CRITICAL v3 body",
            tags: ["ops"],
            version: 3,
            updatedAtMs: 1_700_000_002_000
        )
        let notesClient = SpyNotesClient(records: [v1])
        let notesVM = NotesViewModel(client: notesClient)
        await notesVM.load()
        notesVM.openNote(v1)
        notesVM.updateDraft(body: "Local v1 edit")
        await notesVM.receiveRemoteNote(v2)
        XCTAssertEqual(notesVM.activeConflict?.remoteVersion, 2)

        // Advance server to v3 behind the UI's back, and make loadCatalog return stale v2!
        _ = try await notesClient.upsertRemoteNote(v3)
        await notesClient.setNextImmediateLoadOverride([v2])
        let staleKeepResult = await notesVM.resolveConflict(.keepLocal)
        XCTAssertNil(staleKeepResult)
        XCTAssertEqual(notesVM.activeConflict?.remoteVersion, 2, "Stale v2 reload must NEVER upgrade UI conflict to fabricated v3")
        XCTAssertEqual(notesVM.activeConflict?.remoteBody, "v2 body")

        // Second Keep Local with CancellationError on refresh must ALSO stay rejected and NEVER overwrite unseen v3!
        await notesClient.setCancelNextLoad(true)
        let secondKeepResult = await notesVM.resolveConflict(.keepLocal)
        XCTAssertNil(secondKeepResult, "Second Keep Local must remain rejected while unseen v3 has not been displayed")
        let catalogAfterReject = try await notesClient.loadCatalog()
        let latestServerNote = try XCTUnwrap(catalogAfterReject.first(where: { $0.noteId == "note-conflict-v3" }))
        XCTAssertEqual(latestServerNote.version, 3)
        XCTAssertEqual(latestServerNote.body, "CRITICAL v3 body")

        // 3. Notes: typing during in-flight .saveAsCopy or .keepRemote must preserve post-submit edits (never replace & mark clean).
        // First refresh properly so v3 is displayed and recorded:
        let refreshAttempt = await notesVM.resolveConflict(.keepLocal)
        XCTAssertNil(refreshAttempt)
        XCTAssertEqual(notesVM.activeConflict?.remoteVersion, 3)
        XCTAssertEqual(notesVM.activeConflict?.remoteBody, "CRITICAL v3 body")

        let copyGate = AsyncGate()
        await notesClient.setResolveConflictGate(copyGate)
        let copyTask = Task { @MainActor in await notesVM.resolveConflict(.saveAsCopy) }
        await copyGate.waitUntilArrived()
        notesVM.updateDraft(body: "Typed while Save As Copy in flight")
        await copyGate.release()
        let copyOutcome = await copyTask.value
        XCTAssertNotNil(copyOutcome)
        XCTAssertEqual(notesVM.editorState?.draft.body, "Typed while Save As Copy in flight")
        XCTAssertEqual(notesVM.editorState?.draft.dirty, true, "Post-submit typing during Save As Copy must remain dirty and preserved")

        // Trigger another conflict and test typing during .keepRemote
        let v4 = NoteRecord(
            noteId: "note-conflict-v3",
            kind: .note,
            title: "Remote v4",
            body: "v4 remote body",
            tags: ["ops"],
            version: 4,
            updatedAtMs: 1_700_000_003_000
        )
        await notesVM.receiveRemoteNote(v4)
        XCTAssertEqual(notesVM.activeConflict?.remoteVersion, 4)
        let keepRemoteGate = AsyncGate()
        await notesClient.setResolveConflictGate(keepRemoteGate)
        let keepRemoteTask = Task { @MainActor in await notesVM.resolveConflict(.keepRemote) }
        await keepRemoteGate.waitUntilArrived()
        notesVM.updateDraft(body: "Typed while Keep Remote in flight")
        await keepRemoteGate.release()
        let keepRemoteOutcome = await keepRemoteTask.value
        XCTAssertNotNil(keepRemoteOutcome)
        XCTAssertEqual(notesVM.editorState?.draft.body, "Typed while Keep Remote in flight")
        XCTAssertEqual(notesVM.editorState?.draft.dirty, true, "Post-submit typing during Keep Remote must remain dirty and preserved")
    }

    @MainActor
    func testDoubleCancelledKeyUpBlocksLeaseRevokeAndSaveNoteNeverPreApprovesUnseenConflict() async throws {
        // 1. LiveView: if BOTH first key-up and uncancelled retry throw CancellationError before acceptance,
        //    releaseControl() must keep the lease active, never call client.releaseControl, and surface a danger error.
        let clock = Wave7GClock()
        let liveClient = SpyLiveViewClient()
        let liveVM = LiveViewViewModel(client: liveClient, nowProvider: { clock.now() })
        await liveVM.load()
        await liveVM.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq: 2, frameWidth: 1440, frameHeight: 900, viewportWidth: 1440, viewportHeight: 900,
                capturedAtMs: clock.now(), ageMs: 10, curtainEngaged: false, curtainReason: nil
            )
        )
        await liveVM.takeControl(ttlMs: 60_000)
        let sessionId = try XCTUnwrap(liveVM.selectedSession?.sessionId)

        let downGate = AsyncGate()
        await liveClient.setKeyDownGate(downGate)
        await liveClient.setCancelKeyUpBeforeAcceptCount(2)

        let tapTask = Task { @MainActor in _ = await liveVM.sendRedactedKeyTap(key: "Alt") }
        await downGate.waitUntilArrived()
        let releaseTask = Task { @MainActor in await liveVM.releaseControl() }
        while !liveVM.isReleasingControl {
            await Task.yield()
        }
        await downGate.release()
        await tapTask.value
        await releaseTask.value

        let timeline = await liveClient.acceptedTimeline
        XCTAssertEqual(timeline, ["down:\(sessionId):Alt"], "Lease must NOT be revoked when held keys failed to drain")
        XCTAssertTrue(liveVM.hasActiveLocalControlLease, "Control lease must remain active until held keys are released")
        XCTAssertEqual(liveVM.activePressedKeys, ["Alt"])
        XCTAssertEqual(liveVM.feedback?.tone, .danger)

        // 1b. LiveView: transient LiveViewDomainError.offline on key-up must ALSO retain held key and refuse lease revocation!
        await liveClient.setOfflineNextKeyUp(true)
        await liveVM.releaseControl()
        let timelineAfterOffline = await liveClient.acceptedTimeline
        XCTAssertEqual(timelineAfterOffline, ["down:\(sessionId):Alt"], "Transient offline key-up error must NOT clear held key or revoke lease")
        XCTAssertTrue(liveVM.hasActiveLocalControlLease)
        XCTAssertEqual(liveVM.activePressedKeys, ["Alt"])
        XCTAssertEqual(liveVM.feedback?.tone, .danger)

        // Once connectivity recovers, releaseControl() drains key-up and THEN revokes the lease cleanly.
        await liveVM.releaseControl()
        let timelineAfterRecovery = await liveClient.acceptedTimeline
        XCTAssertEqual(timelineAfterRecovery, [
            "down:\(sessionId):Alt",
            "up:\(sessionId):Alt",
            "releaseControl:\(sessionId)",
        ])
        XCTAssertFalse(liveVM.hasActiveLocalControlLease)
        XCTAssertTrue(liveVM.activePressedKeys.isEmpty)

        // 2. Notes: showing v2 conflict on dirty v1, server advances to v3, user taps Save while loadCatalog is gated/cancelled/stale:
        //    saveNote must NOT pre-approve v3 behind the UI's back, and Keep Local on the v2 banner must stay rejected!
        let v1 = NoteRecord(
            noteId: "note-save-conflict",
            kind: .note,
            title: "Original",
            body: "v1 body",
            tags: ["ops"],
            version: 1,
            updatedAtMs: 1_700_000_000_000
        )
        let v2 = NoteRecord(
            noteId: "note-save-conflict",
            kind: .note,
            title: "Remote v2",
            body: "v2 body",
            tags: ["ops"],
            version: 2,
            updatedAtMs: 1_700_000_001_000
        )
        let v3 = NoteRecord(
            noteId: "note-save-conflict",
            kind: .note,
            title: "Remote v3",
            body: "UNSEEN v3 body",
            tags: ["ops"],
            version: 3,
            updatedAtMs: 1_700_000_002_000
        )
        let notesClient = SpyNotesClient(records: [v1])
        let notesVM = NotesViewModel(client: notesClient)
        await notesVM.load()
        notesVM.openNote(v1)
        notesVM.updateDraft(body: "Local dirty edit")
        await notesVM.receiveRemoteNote(v2)
        XCTAssertEqual(notesVM.activeConflict?.remoteVersion, 2)

        _ = try await notesClient.upsertRemoteNote(v3)
        // Case A: Save triggers revisionConflict(v3) and its refresh returns stale v2 -> Keep Local on v2 banner must reject!
        await notesClient.setNextImmediateLoadOverride([v2])
        let savedStale = await notesVM.saveActiveDraft()
        XCTAssertFalse(savedStale)
        XCTAssertEqual(notesVM.activeConflict?.remoteVersion, 2)
        await notesClient.setNextImmediateLoadOverride([v2])
        let keepAfterStaleSave = await notesVM.resolveConflict(.keepLocal)
        XCTAssertNil(keepAfterStaleSave, "Keep Local on v2 banner must be rejected against server v3 even after saveActiveDraft")

        // Case B: Save triggers revisionConflict(v3) and its refresh throws CancellationError -> Keep Local must still reject!
        await notesClient.setCancelNextLoad(true)
        let savedCancelled = await notesVM.saveActiveDraft()
        XCTAssertFalse(savedCancelled)
        await notesClient.setCancelNextLoad(true)
        let keepAfterCancelledSave = await notesVM.resolveConflict(.keepLocal)
        XCTAssertNil(keepAfterCancelledSave, "Keep Local must still reject when saveActiveDraft conflict refresh was cancelled")

        let serverCatalog = try await notesClient.loadCatalog()
        let serverNote = try XCTUnwrap(serverCatalog.first(where: { $0.noteId == "note-save-conflict" }))
        XCTAssertEqual(serverNote.version, 3)
        XCTAssertEqual(serverNote.body, "UNSEEN v3 body")
    }
}
