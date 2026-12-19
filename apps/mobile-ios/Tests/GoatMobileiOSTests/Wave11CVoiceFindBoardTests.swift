import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif
#if canImport(ImageIO) && canImport(UniformTypeIdentifiers)
import ImageIO
import UniformTypeIdentifiers
#endif

// MARK: - Test Doubles

private struct StubVoicePermissionAuthorizer: VoicePermissionAuthorizing {
    let status: VoicePermissionStatus

    func requestMicrophonePermission() async -> VoicePermissionStatus {
        status
    }
}

private actor StubVoiceRecorder: VoiceAudioRecording {
    var shouldFailPrepare: Bool = false
    var shouldFailStart: Bool = false
    var stopReturnsNil: Bool = false
    var nextDecibels: Double? = -18.0
    private(set) var cancelCount: Int = 0
    private(set) var startCount: Int = 0

    func configure(
        shouldFailPrepare: Bool = false,
        shouldFailStart: Bool = false,
        stopReturnsNil: Bool = false,
        nextDecibels: Double? = -18.0
    ) {
        self.shouldFailPrepare = shouldFailPrepare
        self.shouldFailStart = shouldFailStart
        self.stopReturnsNil = stopReturnsNil
        self.nextDecibels = nextDecibels
    }

    func prepareToRecord() async throws {
        if shouldFailPrepare {
            throw VoiceInputError.recorderUnavailable
        }
    }

    func startRecording(maxDurationSeconds: Int) async throws {
        _ = maxDurationSeconds
        if shouldFailStart {
            throw VoiceInputError.recorderUnavailable
        }
        startCount += 1
    }

    func stopRecording() async throws -> URL? {
        if stopReturnsNil {
            return nil
        }
        let tempURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-wave11c-test-\(UUID().uuidString).wav")
        try Data([0x52, 0x49, 0x46, 0x46]).write(to: tempURL)
        return tempURL
    }

    func cancelRecording() async {
        cancelCount += 1
    }

    func sampleDecibels() async -> Double? {
        nextDecibels
    }
}

private actor ControlledVoiceTranscriber: VoiceAudioTranscribing {
    let location: VoiceTranscriptionLocation
    let locale: String
    private var result: Result<String, any Error>
    private var suspendNextPrepare: Bool = false
    private var prepareShouldThrowOnResume: Bool = false
    private var prepareGate: CheckedContinuation<Void, Never>?
    private var prepareStarted: CheckedContinuation<Void, Never>?
    private var shouldSuspendTranscribe: Bool = false
    private var transcribeGate: CheckedContinuation<Void, Never>?
    private var transcribeStarted: CheckedContinuation<Void, Never>?

    init(
        location: VoiceTranscriptionLocation = .thisDevice,
        locale: String = "en-US",
        result: Result<String, any Error> = .success("Ship native iOS voice input")
    ) {
        self.location = location
        self.locale = locale
        self.result = result
    }

    func setResult(_ next: Result<String, any Error>) {
        result = next
    }

    func suspendNextPrepareAndThrowOnResume() {
        suspendNextPrepare = true
        prepareShouldThrowOnResume = true
    }

    func waitUntilPrepareStarts() async {
        if prepareGate != nil { return }
        await withCheckedContinuation { continuation in
            prepareStarted = continuation
        }
    }

    func resumePrepare() {
        suspendNextPrepare = false
        prepareGate?.resume()
        prepareGate = nil
    }

    func enableSuspendOnTranscribe() {
        shouldSuspendTranscribe = true
    }

    func waitUntilTranscribeStarts() async {
        if transcribeGate != nil { return }
        await withCheckedContinuation { continuation in
            transcribeStarted = continuation
        }
    }

    func resumeTranscribe() {
        shouldSuspendTranscribe = false
        transcribeGate?.resume()
        transcribeGate = nil
    }

    func prepare() async throws {
        if suspendNextPrepare {
            suspendNextPrepare = false
            let shouldThrow = prepareShouldThrowOnResume
            await withCheckedContinuation { continuation in
                prepareGate = continuation
                prepareStarted?.resume()
                prepareStarted = nil
            }
            if shouldThrow {
                throw VoiceInputError.operationBusy
            }
        }
    }

    func transcribe(audioURL: URL) async throws -> String {
        _ = audioURL
        if shouldSuspendTranscribe {
            await withCheckedContinuation { continuation in
                transcribeGate = continuation
                transcribeStarted?.resume()
                transcribeStarted = nil
            }
        }
        return try result.get()
    }
}

private actor ControlledThreadBoardService: ThreadBoardServiceProtocol {
    private var snapshots: [String: ThreadBoardSnapshot]
    private var gatedThreads: Set<String> = []
    private var ignoreCancellationOnThreads: Set<String> = []
    private var fetchContinuations: [String: CheckedContinuation<Void, Never>] = [:]
    private var fetchStartedContinuations: [String: CheckedContinuation<Void, Never>] = [:]
    private var gateNextPost: Bool = false
    private var postGate: CheckedContinuation<Void, Never>?
    private var postStarted: CheckedContinuation<Void, Never>?
    private var gateNextResolve: Bool = false
    private var resolveGate: CheckedContinuation<Void, Never>?
    private var resolveStarted: CheckedContinuation<Void, Never>?
    private var failNextPost: Bool = false
    private(set) var recordedClientRequestIDs: [String] = []
    private(set) var resolvedPostIDsLog: [String] = []
    private(set) var markedReadSeqByBoardID: [String: Int] = [:]

    init(snapshots: [ThreadBoardSnapshot]) {
        var map: [String: ThreadBoardSnapshot] = [:]
        for snapshot in snapshots {
            map[snapshot.threadID] = snapshot
        }
        self.snapshots = map
    }

    func gateFetch(for threadID: String, ignoreCancellation: Bool = false) {
        gatedThreads.insert(threadID)
        if ignoreCancellation {
            ignoreCancellationOnThreads.insert(threadID)
        }
    }

    func waitUntilFetchStarts(for threadID: String) async {
        if fetchContinuations[threadID] != nil { return }
        await withCheckedContinuation { continuation in
            fetchStartedContinuations[threadID] = continuation
        }
    }

    func releaseFetch(for threadID: String) {
        gatedThreads.remove(threadID)
        fetchContinuations.removeValue(forKey: threadID)?.resume()
    }

    func enableGateNextPost() {
        gateNextPost = true
    }

    func waitUntilPostStarts() async {
        if postGate != nil { return }
        await withCheckedContinuation { continuation in
            postStarted = continuation
        }
    }

    func releasePost() {
        gateNextPost = false
        postGate?.resume()
        postGate = nil
    }

    func enableGateNextResolve() {
        gateNextResolve = true
    }

    func waitUntilResolveStarts() async {
        if resolveGate != nil { return }
        await withCheckedContinuation { continuation in
            resolveStarted = continuation
        }
    }

    func releaseResolve() {
        gateNextResolve = false
        resolveGate?.resume()
        resolveGate = nil
    }

    func setFailNextPost(_ fail: Bool) {
        failNextPost = fail
    }

    func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot {
        if gatedThreads.contains(threadID) {
            await withCheckedContinuation { continuation in
                fetchContinuations[threadID] = continuation
                fetchStartedContinuations.removeValue(forKey: threadID)?.resume()
            }
        }
        if !ignoreCancellationOnThreads.contains(threadID) {
            try Task.checkCancellation()
        }
        guard let snapshot = snapshots[threadID] else {
            throw ThreadBoardError.boardUnavailable
        }
        return snapshot
    }

    func postMessage(
        boardID: String,
        draft: ThreadBoardPostDraft,
        clientRequestID: String
    ) async throws -> ThreadBoardPost {
        recordedClientRequestIDs.append(clientRequestID)
        if gateNextPost {
            await withCheckedContinuation { continuation in
                postGate = continuation
                postStarted?.resume()
                postStarted = nil
            }
        }
        if failNextPost {
            failNextPost = false
            throw ThreadBoardError.transport("Temporary network interruption")
        }
        guard let (threadID, snapshot) = snapshots.first(where: { $0.value.boardID == boardID }) else {
            throw ThreadBoardError.boardUnavailable
        }
        let nextSeq = max(snapshot.highWaterSeq, snapshot.posts.map(\.seq).max() ?? 0) + 1
        let post = ThreadBoardPost(
            id: "evt_\(boardID)_\(nextSeq)",
            seq: nextSeq,
            authorID: "owner",
            authorName: "@owner",
            kind: draft.isUrgent ? .urgent : draft.kind,
            body: draft.body,
            channel: draft.channel,
            timestampLabel: "Just now",
            isUrgent: draft.isUrgent,
            isResolved: false,
            replyToSeq: draft.replyToSeq
        )
        snapshots[threadID] = ThreadBoardSnapshot(
            boardID: snapshot.boardID,
            threadID: snapshot.threadID,
            title: snapshot.title,
            goal: snapshot.goal,
            outcomes: snapshot.outcomes,
            members: snapshot.members,
            posts: snapshot.posts + [post],
            channels: snapshot.channels,
            isReadOnly: snapshot.isReadOnly,
            canResolve: snapshot.canResolve,
            highWaterSeq: nextSeq
        )
        return post
    }

    func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost {
        resolvedPostIDsLog.append("\(boardID):\(postID)")
        if gateNextResolve {
            await withCheckedContinuation { continuation in
                resolveGate = continuation
                resolveStarted?.resume()
                resolveStarted = nil
            }
        }
        guard let (threadID, snapshot) = snapshots.first(where: { $0.value.boardID == boardID }) else {
            throw ThreadBoardError.boardUnavailable
        }
        guard !snapshot.isReadOnly, snapshot.canResolve else {
            throw ThreadBoardError.forbidden
        }
        guard let idx = snapshot.posts.firstIndex(where: { $0.id == postID }) else {
            throw ThreadBoardError.postNotFound
        }
        var updated = snapshot.posts
        let resolved = updated[idx].resolving()
        updated[idx] = resolved
        snapshots[threadID] = ThreadBoardSnapshot(
            boardID: snapshot.boardID,
            threadID: snapshot.threadID,
            title: snapshot.title,
            goal: snapshot.goal,
            outcomes: snapshot.outcomes,
            members: snapshot.members,
            posts: updated,
            channels: snapshot.channels,
            isReadOnly: snapshot.isReadOnly,
            canResolve: snapshot.canResolve,
            highWaterSeq: snapshot.highWaterSeq
        )
        return resolved
    }

    func markRead(boardID: String, seq: Int) async throws {
        markedReadSeqByBoardID[boardID] = max(markedReadSeqByBoardID[boardID] ?? 0, seq)
    }
}

private final class SendableRequestCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var value = 0

    func nextID() -> String {
        lock.lock()
        defer { lock.unlock() }
        value += 1
        return "req-\(value)"
    }
}

// MARK: - Wave 11C Tests

@MainActor
final class Wave11CVoiceFindBoardTests: XCTestCase {

    // MARK: - 1. VoiceInput State Machine, Races, UTF-16 & Audio Normalization

    func testVoiceInputAudioLevelNormalizationAndRollingBuffer() {
        XCTAssertEqual(VoiceInputMetering.normalizeDecibels(nil), 0)
        XCTAssertEqual(VoiceInputMetering.normalizeDecibels(.nan), 0)
        XCTAssertEqual(VoiceInputMetering.normalizeDecibels(-.infinity), 0)
        XCTAssertEqual(VoiceInputMetering.normalizeDecibels(.infinity), 0)
        XCTAssertEqual(VoiceInputMetering.normalizeDecibels(-80), 0)
        XCTAssertEqual(VoiceInputMetering.normalizeDecibels(-60), 0)
        XCTAssertEqual(VoiceInputMetering.normalizeDecibels(0), 1)
        XCTAssertEqual(VoiceInputMetering.normalizeDecibels(6), 1)

        let quiet = VoiceInputMetering.normalizeDecibels(-40)
        let mid = VoiceInputMetering.normalizeDecibels(-20)
        let loud = VoiceInputMetering.normalizeDecibels(-6)
        XCTAssertGreaterThan(quiet, 0)
        XCTAssertGreaterThan(mid, quiet)
        XCTAssertGreaterThan(loud, mid)
        XCTAssertLessThan(loud, 1)

        // Exact RN voiceInputMetering.ts formula parity at -20 dB:
        XCTAssertEqual(mid, sqrt((0.1 - 0.001) / (1.0 - 0.001)), accuracy: 1e-6)

        var buffer = Array(repeating: 0.0, count: VoiceInputMetering.waveformSampleCount)
        buffer = VoiceInputMetering.appendNormalizedLevel(1.5, to: buffer)
        buffer = VoiceInputMetering.appendNormalizedLevel(-0.2, to: buffer)
        buffer = VoiceInputMetering.appendNormalizedLevel(0.65, to: buffer)
        XCTAssertEqual(buffer.count, VoiceInputMetering.waveformSampleCount)
        XCTAssertEqual(buffer[buffer.count - 3], 1.0)
        XCTAssertEqual(buffer[buffer.count - 2], 0.0)
        XCTAssertEqual(buffer[buffer.count - 1], 0.65)
    }

    func testVoiceInputHappyPathIdleRecordingTranscribingAndDraftInsert() async {
        let recorder = StubVoiceRecorder()
        let transcriber = ControlledVoiceTranscriber(
            location: .remote(label: "Mac Studio"),
            locale: "en-US",
            result: .success("run xcode tests")
        )
        let draft = VoiceDraftSnapshot(
            ownerKey: "thr_1",
            text: "Please",
            selectionStart: 6,
            selectionEnd: 6,
            revision: 1
        )
        let vm = VoiceInputViewModel(
            permissionAuthorizer: StubVoicePermissionAuthorizer(status: .granted),
            recorder: recorder,
            transcriber: transcriber,
            draftReader: { draft },
            meterIntervalNanoseconds: 0
        )

        XCTAssertTrue(vm.isAvailable)
        XCTAssertEqual(vm.state.phase, .idle)
        XCTAssertFalse(vm.blocksSubmission)

        await vm.start()
        XCTAssertEqual(vm.state.phase, .recording)
        XCTAssertTrue(vm.blocksSubmission)
        XCTAssertEqual(vm.presentation.statusLabel, "Recording 0:00 · on Mac Studio")
        XCTAssertTrue(vm.presentation.confirmationEnabled)

        await vm.pollMeterSample()
        XCTAssertGreaterThan(vm.audioLevels.last ?? 0, 0.3)

        await vm.advanceElapsedSeconds(by: 7)
        XCTAssertEqual(vm.elapsedSeconds, 7)
        XCTAssertEqual(vm.presentation.statusLabel, "Recording 0:07 · on Mac Studio")

        var committedText: String?
        var committedCursor: Int?
        let transcript = await vm.stopAndTranscribe(onCommit: { text, cursor in
            committedText = text
            committedCursor = cursor
        })

        XCTAssertEqual(transcript, "run xcode tests")
        XCTAssertEqual(committedText, "Please run xcode tests")
        XCTAssertEqual(committedCursor, "Please run xcode tests".count)
        XCTAssertEqual(vm.state.phase, .idle)
        XCTAssertEqual(vm.state.lastTranscript, "run xcode tests")
        XCTAssertEqual(vm.elapsedSeconds, 0)
    }

    func testVoiceInputPermissionDeniedFailClosedAndAvailabilityDerivedFromTranscriber() async {
        // Without a transcriber, availability is false (never advertises a broken mic button).
        let unconfiguredVM = VoiceInputViewModel(transcriber: nil, meterIntervalNanoseconds: 0)
        XCTAssertFalse(unconfiguredVM.isAvailable)

        // Missing Info.plist NSMicrophoneUsageDescription fails closed without crashing TCC.
        let failClosedAuthorizer = SystemVoicePermissionAuthorizer(hasUsageDescription: { false })
        let failClosedStatus = await failClosedAuthorizer.requestMicrophonePermission()
        XCTAssertFalse(failClosedStatus.granted)
        XCTAssertFalse(failClosedStatus.canAskAgain)
        XCTAssertNotNil(failClosedStatus.reason)

        let permanentVM = VoiceInputViewModel(
            permissionAuthorizer: StubVoicePermissionAuthorizer(status: .deniedPermanently),
            recorder: StubVoiceRecorder(),
            transcriber: ControlledVoiceTranscriber(),
            meterIntervalNanoseconds: 0
        )
        await permanentVM.start()
        XCTAssertEqual(permanentVM.state.phase, .permissionDenied)
        XCTAssertEqual(permanentVM.state.errorAction, .openSettings)
        XCTAssertEqual(permanentVM.presentation.trailingAction, .openSettings)
        XCTAssertEqual(permanentVM.presentation.statusKind, .permissionDenied)

        permanentVM.dismissError()
        XCTAssertEqual(permanentVM.state.phase, .idle)

        let retryableVM = VoiceInputViewModel(
            permissionAuthorizer: StubVoicePermissionAuthorizer(status: .deniedCanRetry),
            recorder: StubVoiceRecorder(),
            transcriber: ControlledVoiceTranscriber(),
            meterIntervalNanoseconds: 0
        )
        await retryableVM.start()
        XCTAssertEqual(retryableVM.state.phase, .permissionDenied)
        XCTAssertEqual(retryableVM.state.errorAction, .retry)
        XCTAssertEqual(retryableVM.presentation.trailingAction, .mic)
    }

    func testVoiceInputLiveDraftEditedDuringTranscriptionIsNeverOverwritten() async {
        @MainActor
        final class DraftBox {
            var snapshot: VoiceDraftSnapshot
            init(_ snapshot: VoiceDraftSnapshot) { self.snapshot = snapshot }
        }

        let transcriber = ControlledVoiceTranscriber(result: .success("dictated words"))
        await transcriber.enableSuspendOnTranscribe()

        let draftBox = DraftBox(
            VoiceDraftSnapshot(
                ownerKey: "thr_live",
                text: "hello",
                selectionStart: 5,
                selectionEnd: 5,
                revision: 1
            )
        )
        let vm = VoiceInputViewModel(
            permissionAuthorizer: StubVoicePermissionAuthorizer(status: .granted),
            recorder: StubVoiceRecorder(),
            transcriber: transcriber,
            draftReader: { draftBox.snapshot },
            meterIntervalNanoseconds: 0
        )

        await vm.start()
        XCTAssertEqual(vm.state.phase, .recording)

        var committed = false
        let stopTask = Task {
            await vm.stopAndTranscribe(onCommit: { _, _ in
                committed = true
            })
        }
        await transcriber.waitUntilTranscribeStarts()
        XCTAssertEqual(vm.state.phase, .transcribing)

        // User edits the draft while transcription is suspended in flight.
        draftBox.snapshot = VoiceDraftSnapshot(
            ownerKey: "thr_live",
            text: "edited",
            selectionStart: 6,
            selectionEnd: 6,
            revision: 2
        )

        await transcriber.resumeTranscribe()
        let result = await stopTask.value
        XCTAssertNil(result)
        XCTAssertFalse(committed)
        XCTAssertEqual(vm.state.phase, .error)
        XCTAssertTrue(vm.state.errorMessage?.contains("draft changed") == true)
    }

    func testVoiceInputCancelledPrepareFailureDoesNotStopReplacementRecording() async {
        let recorder = StubVoiceRecorder()
        let transcriber = ControlledVoiceTranscriber(result: .success("Session B"))
        await transcriber.suspendNextPrepareAndThrowOnResume()

        let vm = VoiceInputViewModel(
            permissionAuthorizer: StubVoicePermissionAuthorizer(status: .granted),
            recorder: recorder,
            transcriber: transcriber,
            meterIntervalNanoseconds: 0
        )

        // Start session A; it suspends in transcriber.prepare().
        let sessionA = Task { await vm.start() }
        await transcriber.waitUntilPrepareStarts()
        XCTAssertEqual(vm.state.phase, .preparing)

        // Cancel session A, then immediately start session B.
        await vm.cancel()
        XCTAssertEqual(vm.state.phase, .cancelled)

        await vm.start()
        XCTAssertEqual(vm.state.phase, .recording)
        let cancelsBeforeLateFailure = await recorder.cancelCount

        // Now let abandoned session A throw from its suspended prepare().
        await transcriber.resumePrepare()
        await sessionA.value

        // Session B must remain recording and its recorder must NOT have been cancelled by A.
        XCTAssertEqual(vm.state.phase, .recording)
        let cancelsAfterLateFailure = await recorder.cancelCount
        XCTAssertEqual(cancelsAfterLateFailure, cancelsBeforeLateFailure)
    }

    func testVoiceInputRejectsStaleSessionCompletionAndPreservesCallbacksOnAutoStop() async throws {
        @MainActor
        final class TextBox {
            var value: String?
        }

        let recorder = StubVoiceRecorder()
        let transcriber = ControlledVoiceTranscriber(result: .success("auto stopped"))
        let vm = VoiceInputViewModel(
            permissionAuthorizer: StubVoicePermissionAuthorizer(status: .granted),
            recorder: recorder,
            transcriber: transcriber,
            maxDurationSeconds: 1,
            meterIntervalNanoseconds: 0
        )

        // Nil draft from readDraft fails closed instead of bypassing draft validation.
        await vm.start(readDraft: { nil })
        XCTAssertEqual(vm.state.phase, .error)
        XCTAssertEqual(vm.state.errorMessage, "This draft is no longer available.")

        // Bind draft reader & commit handler at start (matching VoiceInputBarView).
        let draft = VoiceDraftSnapshot(ownerKey: "t_auto", text: "Note:", selectionStart: 5, selectionEnd: 5, revision: 1)
        let committedBox = TextBox()
        await vm.start(
            readDraft: { draft },
            onCommit: { text, _ in committedBox.value = text }
        )
        XCTAssertEqual(vm.state.phase, .recording)
        let sessionB = try XCTUnwrap(vm.activeRecordingSessionID)

        // A stale completion from an earlier session UUID must be ignored while session B records.
        let staleURL = FileManager.default.temporaryDirectory.appendingPathComponent("stale-\(UUID().uuidString).wav")
        let staleResult = await vm.handleRecorderDidFinish(audioURL: staleURL, sessionID: UUID())
        XCTAssertNil(staleResult)
        XCTAssertEqual(vm.state.phase, .recording)
        XCTAssertEqual(vm.activeRecordingSessionID, sessionB)

        // Advancing to maxDurationSeconds triggers automatic stop and still delivers to bound onCommit.
        await vm.advanceElapsedSeconds(by: 1)
        XCTAssertEqual(vm.state.phase, .idle)
        XCTAssertEqual(committedBox.value, "Note: auto stopped")
    }

    func testVoiceInputCancelledSessionCommitCallbackDoesNotBleedIntoNextSession() async {
        @MainActor
        final class DeliveryBox {
            var deliveredToA: String?
        }

        let recorder = StubVoiceRecorder()
        let transcriber = ControlledVoiceTranscriber(result: .success("Hello"))
        let vm = VoiceInputViewModel(
            permissionAuthorizer: StubVoicePermissionAuthorizer(status: .granted),
            recorder: recorder,
            transcriber: transcriber,
            maxDurationSeconds: 1,
            meterIntervalNanoseconds: 0
        )

        let draftA = VoiceDraftSnapshot(ownerKey: "alpha", text: "Alpha", selectionStart: 5, selectionEnd: 5, revision: 1)
        let draftB = VoiceDraftSnapshot(ownerKey: "beta", text: "Beta", selectionStart: 4, selectionEnd: 4, revision: 1)
        let box = DeliveryBox()

        // Session A binds an onCommit handler, then is cancelled.
        await vm.start(
            readDraft: { draftA },
            onCommit: { text, _ in box.deliveredToA = text }
        )
        await vm.cancel()
        XCTAssertEqual(vm.state.phase, .cancelled)

        // Session B supplies only readDraft (no onCommit): auto-stop MUST NOT deliver to A's callback!
        await vm.start(readDraft: { draftB })
        await vm.advanceElapsedSeconds(by: 1)
        XCTAssertEqual(vm.state.phase, .idle)
        XCTAssertNil(box.deliveredToA)
    }

    func testVoiceInputCancellationDuringTranscribingDiscardsLateTranscript() async {
        let recorder = StubVoiceRecorder()
        let transcriber = ControlledVoiceTranscriber(result: .success("Should not commit"))
        await transcriber.enableSuspendOnTranscribe()

        let vm = VoiceInputViewModel(
            permissionAuthorizer: StubVoicePermissionAuthorizer(status: .granted),
            recorder: recorder,
            transcriber: transcriber,
            meterIntervalNanoseconds: 0
        )
        await vm.start()
        XCTAssertEqual(vm.state.phase, .recording)

        var commitCalled = false
        let stopTask = Task {
            await vm.stopAndTranscribe(onCommit: { _, _ in
                commitCalled = true
            })
        }
        await transcriber.waitUntilTranscribeStarts()
        XCTAssertEqual(vm.state.phase, .transcribing)

        await vm.cancel()
        XCTAssertEqual(vm.state.phase, .cancelled)

        await transcriber.resumeTranscribe()
        let result = await stopTask.value
        XCTAssertNil(result)
        XCTAssertFalse(commitCalled)
        XCTAssertEqual(vm.state.phase, .cancelled)
    }

    func testVoiceInputUTF16EmojiConversionAndAutoLocaleSpacing() {
        // Emoji `📍` is 2 UTF-16 code units, 1 extended grapheme cluster.
        // Caret at UTF-16 offset 2 sits between `📍` and `한글` -> grapheme offset 1.
        let snapshot = VoiceDraftSnapshot.fromUTF16Selection(
            ownerKey: "ko",
            text: "📍한글",
            utf16Start: 2,
            utf16End: 2,
            revision: 1
        )
        XCTAssertEqual(snapshot.selectionStart, 1)
        XCTAssertEqual(snapshot.selectionEnd, 1)

        let autoCommit = VoiceTranscriptInserter.resolveCommit(
            captured: snapshot,
            current: snapshot,
            transcript: "X",
            locale: "auto"
        )
        XCTAssertEqual(autoCommit, .commit(text: "📍X한글", cursor: 2))

        // Spaceless language omits inserted spaces.
        let jpDraft = VoiceDraftSnapshot(ownerKey: "jp", text: "確認", selectionStart: 2, selectionEnd: 2, revision: 0)
        let jpCommit = VoiceTranscriptInserter.resolveCommit(
            captured: jpDraft,
            current: jpDraft,
            transcript: "完了",
            locale: "ja-JP"
        )
        XCTAssertEqual(jpCommit, .commit(text: "確認完了", cursor: 4))
    }

    // MARK: - 2. ConversationFind Matching, Wrap-Around, History Anchor & Unicode/Hangul

    func testConversationFindCaseInsensitiveMatchingWrapAroundAndDelayedHistoryAnchor() {
        let entries = [
            ConversationFindEntry(id: "m1", text: "Deploy the **Deployment** pipeline first."),
            ConversationFindEntry(id: "m2", text: "Second check without keyword."),
            ConversationFindEntry(id: "m3", text: "Final DEPLOY sign-off."),
        ]
        let vm = ConversationFindViewModel(entries: entries)

        XCTAssertEqual(vm.matches.count, 0)
        XCTAssertEqual(vm.counterLabel, "")
        XCTAssertNil(vm.activeMatch)

        vm.updateQuery("   \t ")
        XCTAssertEqual(vm.matches.count, 0)
        XCTAssertEqual(vm.counterLabel, "")

        vm.updateQuery("deploy")
        XCTAssertEqual(vm.matches.count, 3)
        XCTAssertEqual(vm.activeIndex, 2)
        XCTAssertEqual(vm.counterLabel, "3 of 3")
        XCTAssertEqual(vm.activeMatch?.entryId, "m3")

        // Auto-reveal fires once per settled query.
        XCTAssertEqual(vm.consumeAutoRevealIfNeeded()?.entryId, "m3")
        XCTAssertNil(vm.consumeAutoRevealIfNeeded())

        // Wrap forward: 3 of 3 -> 1 of 3.
        let wrappedForward = vm.stepNext()
        XCTAssertEqual(wrappedForward?.entryId, "m1")
        XCTAssertEqual(vm.counterLabel, "1 of 3")

        // Wrap backward: 1 of 3 -> 3 of 3.
        let wrappedBackward = vm.stepPrevious()
        XCTAssertEqual(wrappedBackward?.entryId, "m3")
        XCTAssertEqual(vm.counterLabel, "3 of 3")

        // Delayed history anchor: open targeting older entry `m0` before `m0` is loaded.
        vm.open(initialQuery: "deploy", startEntryID: "m0")
        XCTAssertNil(vm.consumeAutoRevealIfNeeded()) // History jump owns reveal while anchor is pending.
        let olderLoaded = [ConversationFindEntry(id: "m0", text: "Historical deploy commit")] + entries
        vm.updateEntries(olderLoaded)
        XCTAssertEqual(vm.activeMatch?.entryId, "m0")
        XCTAssertEqual(vm.counterLabel, "1 of 4")

        // Zero matches reports "0 of 0".
        vm.updateQuery("nonexistent-token")
        XCTAssertEqual(vm.counterLabel, "0 of 0")
        XCTAssertEqual(vm.statusMessage(hasOlderHistory: false), "No results")
        XCTAssertEqual(vm.statusMessage(hasOlderHistory: true), "No results in loaded messages")

        vm.clearQuery()
        XCTAssertEqual(vm.query, "")
        XCTAssertEqual(vm.counterLabel, "")
    }

    func testConversationFindUnicodeHangulApostropheSigmaAndTurkishDotSafety() {
        let nfc = "배포 확인 후 테스트를 실행하세요. 배포 완료!"
        let nfdQuery = "배포".decomposedStringWithCanonicalMapping
        let hangulEntries = [
            ConversationFindEntry(id: "ko1", text: nfc),
            ConversationFindEntry(id: "ko2", text: "GOAT 2 모바일 음성 입력 배포 점검"),
        ]
        let hangulMatches = ConversationFindEngine.findMatches(in: hangulEntries, query: nfdQuery)
        XCTAssertEqual(hangulMatches.count, 3)
        XCTAssertEqual(hangulMatches.map(\.entryId), ["ko1", "ko1", "ko2"])

        let excerpt = ConversationFindEngine.excerpt(for: hangulMatches[2], radius: 8)
        XCTAssertEqual(excerpt.match, "배포")
        XCTAssertTrue(excerpt.before.contains("입력 "))
        XCTAssertTrue(excerpt.after.contains(" 점검"))

        XCTAssertEqual(ConversationFindEngine.findOccurrences(in: "aaaa", query: "aa").map(\.offset), [0, 2])
        XCTAssertEqual(ConversationFindEngine.findOccurrences(in: "don't don’t don‘t", query: "don’t").map(\.offset), [0, 6, 12])
        XCTAssertEqual(ConversationFindEngine.findOccurrences(in: "ΟΣ ος οσ", query: "Σ").map(\.offset), [1, 4, 7])
        XCTAssertEqual(ConversationFindEngine.findOccurrences(in: "📍 İstanbul ıstanbul i\u{0307}stanbul", query: "istanbul").map(\.offset), [2, 20])
    }

    // MARK: - 3. ThreadBoard Post, Resolve, Scope Isolation, Retry Key & Stale-Load Cancellation

    func testThreadBoardPostResolveUrgentFilterAndReplyToSeqRetryIdentity() async {
        let snapshot = PreviewThreadBoardService.sampleSnapshot(threadID: "thr_board_1")
        let service = ControlledThreadBoardService(snapshots: [snapshot])
        let counter = SendableRequestCounter()
        let vm = ThreadBoardViewModel(
            threadID: "thr_board_1",
            service: service,
            idGenerator: { counter.nextID() }
        )

        await vm.load()
        XCTAssertEqual(vm.snapshot?.boardID, "brd_thr_board_1")
        XCTAssertEqual(vm.urgentEscalations.count, 1)
        XCTAssertEqual(vm.actionableAttentionCount, 2)
        let readSeq = await service.markedReadSeqByBoardID["brd_thr_board_1"]
        XCTAssertEqual(readSeq, 15)

        vm.selectedFilter = .urgent
        XCTAssertEqual(vm.filteredPosts.map(\.id), ["evt_14"])

        // Failed post preserves draft and reuses the SAME clientRequestID on identical retry.
        await service.setFailNextPost(true)
        vm.draft.body = "Escalate signing certificate renewal"
        vm.draft.isUrgent = true
        vm.draft.replyToSeq = 14
        let firstAttempt = await vm.submitDraft()
        XCTAssertFalse(firstAttempt)
        XCTAssertEqual(vm.draft.body, "Escalate signing certificate renewal")

        // Changing replyToSeq MUST produce a NEW clientRequestID (no collision on reply target change).
        await service.setFailNextPost(true)
        vm.draft.replyToSeq = 15
        let changedReplyAttempt = await vm.submitDraft()
        XCTAssertFalse(changedReplyAttempt)

        // Retrying the same replyToSeq = 15 payload reuses req-2.
        let retryAttempt = await vm.submitDraft()
        XCTAssertTrue(retryAttempt)
        let requestIDs = await service.recordedClientRequestIDs
        XCTAssertEqual(requestIDs, ["req-1", "req-2", "req-2"])
        XCTAssertEqual(vm.urgentEscalations.count, 2)

        let resolved = await vm.resolvePost(id: "evt_14")
        XCTAssertTrue(resolved)
        XCTAssertEqual(vm.urgentEscalations.count, 1)
        vm.selectedFilter = .resolved
        XCTAssertTrue(vm.filteredPosts.contains(where: { $0.id == "evt_14" && $0.isResolved }))

        let clearedCount = await vm.resolveAllUrgent()
        XCTAssertEqual(clearedCount, 1)
        XCTAssertTrue(vm.urgentEscalations.isEmpty)
    }

    func testThreadBoardSwitchThreadIsolatesInFlightPostsAndPreservesNewDrafts() async {
        let boardA = PreviewThreadBoardService.sampleSnapshot(threadID: "thr_A")
        let boardB = ThreadBoardSnapshot(
            boardID: "brd_thr_B",
            threadID: "thr_B",
            title: "Board B",
            posts: []
        )
        let service = ControlledThreadBoardService(snapshots: [boardA, boardB])
        let vm = ThreadBoardViewModel(threadID: "thr_A", service: service)
        await vm.load()

        // Start a suspended post on Board A.
        await service.enableGateNextPost()
        vm.draft.body = "Message meant only for Board A"
        let postOnA = Task { await vm.submitDraft() }
        await service.waitUntilPostStarts()

        // Switch to Board B and start typing a brand-new draft for Board B.
        await vm.switchThread(to: "thr_B")
        XCTAssertEqual(vm.snapshot?.boardID, "brd_thr_B")
        XCTAssertEqual(vm.draft.body, "")
        vm.draft.body = "Fresh draft on Board B"

        // Release Board A's delayed post completion.
        await service.releasePost()
        let postResult = await postOnA.value
        XCTAssertFalse(postResult)

        // Board B must NOT display A's post and must retain B's own draft!
        XCTAssertEqual(vm.snapshot?.boardID, "brd_thr_B")
        XCTAssertEqual(vm.snapshot?.posts.count, 0)
        XCTAssertEqual(vm.draft.body, "Fresh draft on Board B")
    }

    func testThreadBoardSameThreadDraftEditedWhileSendingIsPreserved() async {
        let board = PreviewThreadBoardService.sampleSnapshot(threadID: "thr_edit_race")
        let service = ControlledThreadBoardService(snapshots: [board])
        let vm = ThreadBoardViewModel(threadID: "thr_edit_race", service: service)
        await vm.load()

        await service.enableGateNextPost()
        vm.draft.body = "First message"
        let sendTask = Task { await vm.submitDraft() }
        await service.waitUntilPostStarts()

        // User edits the composer while the first message is still in flight.
        vm.draft.body = "Second follow-up typed while sending"
        await service.releasePost()
        let ok = await sendTask.value

        XCTAssertTrue(ok)
        XCTAssertEqual(vm.draft.body, "Second follow-up typed while sending")
    }

    func testThreadBoardStaleNonThrowingLoadIsDiscardedAndCancelRestoresState() async {
        let slowSnapshot = PreviewThreadBoardService.sampleSnapshot(threadID: "thr_slow")
        let fastSnapshot = ThreadBoardSnapshot(
            boardID: "brd_thr_fast",
            threadID: "thr_fast",
            title: "Fast Target Board",
            posts: [
                ThreadBoardPost(
                    id: "evt_fast_1",
                    seq: 1,
                    authorID: "bmb_fast",
                    authorName: "@fast-lane",
                    kind: .update,
                    body: "Fast board loaded cleanly"
                ),
            ]
        )

        let service = ControlledThreadBoardService(snapshots: [slowSnapshot, fastSnapshot])
        // ignoreCancellation: true forces the slow service to return a successful late snapshot
        // so we independently prove the generation guard discards it!
        await service.gateFetch(for: "thr_slow", ignoreCancellation: true)

        let vm = ThreadBoardViewModel(threadID: "thr_slow", service: service)
        let slowLoadTask = Task { await vm.load() }
        await service.waitUntilFetchStarts(for: "thr_slow")

        await vm.switchThread(to: "thr_fast")
        XCTAssertEqual(vm.snapshot?.threadID, "thr_fast")

        await service.releaseFetch(for: "thr_slow")
        await slowLoadTask.value

        XCTAssertEqual(vm.threadID, "thr_fast")
        XCTAssertEqual(vm.snapshot?.title, "Fast Target Board")

        // Explicit cancelPendingLoad restores last loaded snapshot instead of sticking on .loading.
        await service.gateFetch(for: "thr_fast", ignoreCancellation: true)
        let reloadTask = Task { await vm.load() }
        await service.waitUntilFetchStarts(for: "thr_fast")
        XCTAssertEqual(vm.loadState, .loading)
        vm.cancelPendingLoad()
        XCTAssertEqual(vm.snapshot?.title, "Fast Target Board")
        await service.releaseFetch(for: "thr_fast")
        await reloadTask.value
    }

    func testThreadBoardCancelledSwitchNeverRestoresPriorBoardAndRefreshDoesNotLockPosting() async {
        let boardA = PreviewThreadBoardService.sampleSnapshot(threadID: "thr_cancel_A")
        let boardB = ThreadBoardSnapshot(
            boardID: "brd_thr_cancel_B",
            threadID: "thr_cancel_B",
            title: "Board B",
            posts: []
        )
        let service = ControlledThreadBoardService(snapshots: [boardA, boardB])
        let vm = ThreadBoardViewModel(threadID: "thr_cancel_A", service: service)
        await vm.load()
        XCTAssertEqual(vm.snapshot?.boardID, "brd_thr_cancel_A")

        // Post completes during a same-thread refresh: must NOT permanently lock isPosting!
        await service.enableGateNextPost()
        vm.draft.body = "Posted during refresh"
        let postTask = Task { await vm.submitDraft() }
        await service.waitUntilPostStarts()

        await service.gateFetch(for: "thr_cancel_A", ignoreCancellation: true)
        let refreshTask = Task { await vm.load() }
        await service.waitUntilFetchStarts(for: "thr_cancel_A")
        XCTAssertEqual(vm.loadState, .loading)

        await service.releasePost()
        let postOK = await postTask.value
        XCTAssertTrue(postOK)
        XCTAssertFalse(vm.isPosting)

        await service.releaseFetch(for: "thr_cancel_A")
        await refreshTask.value

        // Cancelled switchThread(to: B) must land on .idle, NEVER restoring Board A under thread B!
        await service.gateFetch(for: "thr_cancel_B", ignoreCancellation: true)
        let switchTask = Task { await vm.switchThread(to: "thr_cancel_B") }
        await service.waitUntilFetchStarts(for: "thr_cancel_B")
        vm.cancelPendingLoad()
        XCTAssertEqual(vm.threadID, "thr_cancel_B")
        XCTAssertEqual(vm.loadState, .idle)
        XCTAssertNil(vm.snapshot)
        await service.releaseFetch(for: "thr_cancel_B")
        await switchTask.value
    }

    func testThreadBoardStaleDepartedNonUrgentAskExcludedFromActionableCount() async {
        let snapshot = ThreadBoardSnapshot(
            boardID: "brd_stale_test",
            threadID: "thr_stale_test",
            title: "Stale Attention Check",
            posts: [
                ThreadBoardPost(
                    id: "evt_stale_ask",
                    seq: 1,
                    authorID: "bmb_gone",
                    authorName: "@departed-worker",
                    kind: .question,
                    body: "Old question after worker left",
                    isUrgent: false,
                    isResolved: false,
                    isAuthorDepartedOrDone: true
                ),
                ThreadBoardPost(
                    id: "evt_urgent_departed",
                    seq: 2,
                    authorID: "bmb_gone",
                    authorName: "@departed-worker",
                    kind: .urgent,
                    body: "Emergency escalation never goes stale",
                    isUrgent: true,
                    isResolved: false,
                    isAuthorDepartedOrDone: true
                ),
            ]
        )
        let vm = ThreadBoardViewModel(
            threadID: "thr_stale_test",
            service: ControlledThreadBoardService(snapshots: [snapshot])
        )
        await vm.load()

        XCTAssertEqual(vm.actionableAttentionCount, 1)
        vm.selectedFilter = .unresolved
        XCTAssertEqual(vm.filteredPosts.map(\.id), ["evt_urgent_departed"])

        // Jumping to a post hidden by the active filter reveals it by resetting the filter.
        vm.jumpToPost(seq: 1)
        XCTAssertEqual(vm.highlightedSeq, 1)
        XCTAssertEqual(vm.selectedFilter, .all)
    }

    // MARK: - 4. NativeDesignGateTests Compliance on Wave 11C Files

    func testWave11CSourcesPassNativeDesignGateWithZeroViolations() throws {
        let root = NativeDesignGateTests.sourcesDirectory
        let wave11CFiles = [
            "Features/VoiceInput/VoiceInputModels.swift",
            "Features/VoiceInput/VoiceInputViewModel.swift",
            "Features/VoiceInput/VoiceInputBarView.swift",
            "Features/ConversationFind/ConversationFindModels.swift",
            "Features/ConversationFind/ConversationFindBarView.swift",
            "Features/ThreadBoard/ThreadBoardModels.swift",
            "Features/ThreadBoard/ThreadBoardViewModel.swift",
            "Features/ThreadBoard/ThreadBoardScreenView.swift",
        ]
        var allViolations: [String] = []
        for relative in wave11CFiles {
            let fileURL = root.appendingPathComponent(relative)
            let content = try String(contentsOf: fileURL, encoding: .utf8)
            allViolations += try NativeDesignGateTests.violations(in: content, path: "Sources/\(relative)")
        }
        XCTAssertEqual(allViolations, [], "Wave 11C design gate violations:\n" + allViolations.joined(separator: "\n"))
    }

    // MARK: - 5. Opt-in 2x Light & Dark Visual Proof

    func testRenderWave11CLightAndDarkImageRendererProof() async throws {
        guard let outputPath = ProcessInfo.processInfo.environment["GOAT_WAVE11C_SNAPSHOT_DIR"],
              !outputPath.isEmpty
        else {
            throw XCTSkip("Set GOAT_WAVE11C_SNAPSHOT_DIR to emit 2x Light/Dark ImageRenderer PNGs")
        }

        let directory = URL(fileURLWithPath: outputPath, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let previewTranscriber = ControlledVoiceTranscriber(location: .remote(label: "Mac Studio"))
        let voiceRecordingVM = VoiceInputViewModel(
            transcriber: previewTranscriber,
            meterIntervalNanoseconds: 0,
            initialState: VoiceInputState(phase: .recording, location: .remote(label: "Mac Studio")),
            initialAudioLevels: [
                0.15, 0.28, 0.45, 0.62, 0.85, 0.72, 0.40, 0.30, 0.55, 0.90,
                0.76, 0.48, 0.25, 0.60, 0.82, 0.95, 0.70, 0.44, 0.32, 0.50,
                0.78, 0.64, 0.38, 0.22, 0.48, 0.74, 0.58, 0.35,
            ],
            initialElapsedSeconds: 14
        )
        let voiceDeniedVM = VoiceInputViewModel(
            transcriber: previewTranscriber,
            meterIntervalNanoseconds: 0,
            initialState: VoiceInputState(
                phase: .permissionDenied,
                errorMessage: "Microphone access is required for voice input.",
                errorAction: .openSettings
            )
        )
        let voiceIdleVM = VoiceInputViewModel(
            transcriber: previewTranscriber,
            meterIntervalNanoseconds: 0,
            initialState: VoiceInputState(
                phase: .idle,
                lastTranscript: "Deploy Wave 11C stacked PR after Xcode gate passes."
            )
        )

        let findEntries = (1...12).map { index in
            ConversationFindEntry(
                id: "msg_\(index)",
                text: "Build step \(index): Deploy verification passed on iOS 18 simulator (배포 확인 #\(index))."
            )
        }
        let findVM = ConversationFindViewModel(entries: findEntries, initialQuery: "Deploy")
        _ = findVM.selectMatch(at: 2)

        let boardVM = ThreadBoardViewModel(
            threadID: "thr_wave11c_ios",
            service: PreviewThreadBoardService()
        )
        await boardVM.load()

        var writtenCount = 0
        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let voiceShowcase = VStack(spacing: 12) {
                VoiceInputBarView(viewModel: voiceRecordingVM)
                VoiceInputBarView(viewModel: voiceDeniedVM)
                VoiceInputBarView(viewModel: voiceIdleVM, onInsertLastTranscript: { _ in })
            }
            .padding(16)
            .frame(width: 390)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)

            try writeImageRendererPNG(
                voiceShowcase,
                to: directory.appendingPathComponent("wave11c-voice-input-\(themeName)@2x.png")
            )
            writtenCount += 1

            let findShowcase = VStack(spacing: 12) {
                ConversationFindBarView(
                    viewModel: findVM,
                    olderHistory: ConversationFindOlderHistory(hasMore: true, isLoading: false),
                    onLoadOlder: {},
                    onSearchHistory: { _ in }
                )
            }
            .padding(16)
            .frame(width: 390, height: 124)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)

            try writeHostedSnapshotPNG(
                findShowcase,
                size: CGSize(width: 390, height: 124),
                scheme: scheme,
                to: directory.appendingPathComponent("wave11c-conversation-find-\(themeName)@2x.png")
            )
            writtenCount += 1

            let boardShowcase = ThreadBoardScreenView(viewModel: boardVM, onClose: {})
                .frame(width: 390, height: 1180)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)

            try writeHostedSnapshotPNG(
                boardShowcase,
                size: CGSize(width: 390, height: 1180),
                scheme: scheme,
                to: directory.appendingPathComponent("wave11c-thread-board-\(themeName)@2x.png")
            )
            writtenCount += 1
        }

        XCTAssertEqual(writtenCount, 6)
    }

    private func writeImageRendererPNG<V: View>(_ view: V, to url: URL) throws {
        #if canImport(ImageIO) && canImport(UniformTypeIdentifiers)
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2.0
        guard let cgImage = renderer.cgImage else {
            XCTFail("ImageRenderer produced nil CGImage for \(url.lastPathComponent)")
            return
        }
        try writeCGImage(cgImage, to: url)
        #else
        _ = view
        _ = url
        throw XCTSkip("ImageIO unavailable on this platform")
        #endif
    }

    private func writeHostedSnapshotPNG<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        #if canImport(UIKit)
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.setNeedsLayout()
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2.0
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { ctx in
            controller.view.layer.render(in: ctx.cgContext)
        }
        let data = try XCTUnwrap(image.pngData())
        try data.write(to: url)
        window.isHidden = true
        #elseif canImport(AppKit)
        _ = NSApplication.shared
        let hosting = NSHostingView(rootView: view)
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        hosting.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: size),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.appearance = hosting.appearance
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.25))
        hosting.layoutSubtreeIfNeeded()
        let rep = try XCTUnwrap(
            NSBitmapImageRep(
                bitmapDataPlanes: nil,
                pixelsWide: Int(size.width * 2),
                pixelsHigh: Int(size.height * 2),
                bitsPerSample: 8,
                samplesPerPixel: 4,
                hasAlpha: true,
                isPlanar: false,
                colorSpaceName: .deviceRGB,
                bytesPerRow: 0,
                bitsPerPixel: 0
            )
        )
        rep.size = size
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        let cgImage = try XCTUnwrap(rep.cgImage)
        try writeCGImage(cgImage, to: url)
        window.orderOut(nil)
        #else
        try writeImageRendererPNG(view, to: url)
        #endif
    }

    #if canImport(ImageIO) && canImport(UniformTypeIdentifiers)
    private func writeCGImage(_ cgImage: CGImage, to url: URL) throws {
        guard let destination = CGImageDestinationCreateWithURL(
            url as CFURL,
            UTType.png.identifier as CFString,
            1,
            nil
        ) else {
            XCTFail("Failed to create PNG destination at \(url.path)")
            return
        }
        CGImageDestinationAddImage(destination, cgImage, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination), "Failed to finalize PNG at \(url.path)")
    }
    #endif
}
