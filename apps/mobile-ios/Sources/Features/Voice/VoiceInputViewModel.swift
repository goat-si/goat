import Foundation
import Observation

/// `@Observable` state-machine coordinator for native iOS composer voice dictation.
///
/// Mirrors `VoiceInputController` (`packages/client-runtime/src/voice-input/controller.ts`) and
/// `VoiceInputProvider.tsx`:
/// - Monotonic operation tokens + explicit recorder ownership serialization prevent a cancelled
///   session's late failure or cleanup from terminating a replacement recording.
/// - Live draft reads occur immediately before committing a transcript so edits made during
///   transcription are never overwritten.
/// - Owns a cancellable recording-session task for live dBFS metering, elapsed time updates,
///   and automatic stop-and-transcribe at `maxDurationSeconds`.
@Observable
@MainActor
public final class VoiceInputViewModel {
    private let permissionAuthorizer: any VoicePermissionAuthorizing
    private let recorder: any VoiceAudioRecording
    private let staticTranscriber: (any VoiceAudioTranscribing)?
    private let transcriberResolver: (@MainActor () -> (any VoiceAudioTranscribing)?)?
    private let defaultDraftReader: (@MainActor () -> VoiceDraftSnapshot?)?
    private let defaultCommitHandler: (@MainActor (String, Int) -> Void)?
    private let maxDurationSeconds: Int
    private let meterIntervalNanoseconds: UInt64
    private let availabilityOverride: Bool
    private let microphoneBlocker: @MainActor (VoiceInputViewModel) -> String?

    public private(set) var state: VoiceInputState { didSet { awake.set(state.blocksSubmission) } }
    @ObservationIgnored private let awake: VoiceScreenAwake.Hold
    public private(set) var audioLevels: [Double]
    public private(set) var elapsedSeconds: Int
    public private(set) var activeRecordingSessionID: UUID?

    private var operationToken: UInt64 = 0
    private var recorderOwnerToken: UInt64?
    private var pendingTeardownTask: Task<Void, Never>?
    private var recordingSessionTask: Task<Void, Never>?
    private var activePrewarmTask: Task<Void, Never>?
    private var activeTranscriptionTask: Task<String, any Error>?
    private var activeSessionTranscriber: (any VoiceAudioTranscribing)?
    private var activeDraftReader: (@MainActor () -> VoiceDraftSnapshot?)?
    private var activeCommitHandler: (@MainActor (String, Int) -> Void)?
    private var capturedDraft: VoiceDraftSnapshot?
    private var isFinishing: Bool = false

    public init(
        permissionAuthorizer: any VoicePermissionAuthorizing = SystemVoicePermissionAuthorizer(),
        recorder: any VoiceAudioRecording = AVFoundationVoiceRecorder(),
        transcriber: (any VoiceAudioTranscribing)? = nil,
        transcriberResolver: (@MainActor () -> (any VoiceAudioTranscribing)?)? = nil,
        draftReader: (@MainActor () -> VoiceDraftSnapshot?)? = nil,
        onCommitTranscript: (@MainActor (String, Int) -> Void)? = nil,
        maxDurationSeconds: Int = VoiceInputMetering.recordingLimitSeconds,
        meterIntervalNanoseconds: UInt64 = 100_000_000,
        isAvailable: Bool = true,
        initialState: VoiceInputState = .idle,
        initialAudioLevels: [Double]? = nil,
        initialElapsedSeconds: Int = 0,
        microphoneBlocker: @escaping @MainActor (VoiceInputViewModel) -> String? = { GlobalVoiceInputStore.microphoneBlocker(for: $0) },
        screenAwake: VoiceScreenAwake? = nil
    ) {
        self.awake = VoiceScreenAwake.Hold(screenAwake ?? .shared)
        self.microphoneBlocker = microphoneBlocker
        self.permissionAuthorizer = permissionAuthorizer
        self.recorder = recorder
        self.staticTranscriber = transcriber
        self.transcriberResolver = transcriberResolver
        self.defaultDraftReader = draftReader
        self.defaultCommitHandler = onCommitTranscript
        self.maxDurationSeconds = max(1, maxDurationSeconds)
        self.meterIntervalNanoseconds = meterIntervalNanoseconds
        self.availabilityOverride = isAvailable
        self.state = initialState
        if let initialAudioLevels {
            var padded = Array(initialAudioLevels.suffix(VoiceInputMetering.waveformSampleCount))
            if padded.count < VoiceInputMetering.waveformSampleCount {
                padded = Array(repeating: 0.0, count: VoiceInputMetering.waveformSampleCount - padded.count) + padded
            }
            self.audioLevels = padded
        } else {
            self.audioLevels = Array(repeating: 0.0, count: VoiceInputMetering.waveformSampleCount)
        }
        self.elapsedSeconds = max(0, initialElapsedSeconds)
    }

    private func resolveCurrentTranscriber() -> (any VoiceAudioTranscribing)? {
        transcriberResolver?() ?? staticTranscriber
    }

    /// True only when explicitly enabled AND a real transcriber (on-device or remote host) is available.
    public var isAvailable: Bool {
        availabilityOverride && (activeSessionTranscriber != nil || resolveCurrentTranscriber() != nil)
    }

    public var presentation: VoiceComposerPresentation {
        VoiceComposerPresentation.resolve(state: state, elapsedSeconds: elapsedSeconds)
    }

    public var blocksSubmission: Bool {
        state.blocksSubmission
    }

    // MARK: - Lifecycle Actions

    /// Begins a voice dictation session: verifies availability and draft presence, serializes behind
    /// any abandoned recorder teardown, checks microphone permission, prepares transcriber and
    /// recorder, and starts the live metering/timer session loop.
    public func start(
        draftSnapshot: VoiceDraftSnapshot? = nil,
        readDraft: (@MainActor () -> VoiceDraftSnapshot?)? = nil,
        onCommit: (@MainActor (String, Int) -> Void)? = nil
    ) async {
        guard canStartFromCurrentPhase else { return }

        // A call or dictation that outlived its thread still holds the microphone, on every screen with a composer.
        if let reason = microphoneBlocker(self) {
            clearSessionCallbacks()
            state = VoiceInputState(phase: .error, errorMessage: reason, errorAction: .retry)
            return
        }

        guard availabilityOverride, let transcriber = resolveCurrentTranscriber() else {
            clearSessionCallbacks()
            state = VoiceInputState(
                phase: .error,
                errorMessage: VoiceInputError.transcriberUnavailable.localizedDescription,
                errorAction: nil
            )
            return
        }

        // Scope draft reader and commit callback strictly to this start session so a cancelled
        // session's callbacks can never bleed into a subsequent session.
        let sessionDraftReader = readDraft ?? defaultDraftReader
        let sessionCommitHandler = onCommit ?? defaultCommitHandler

        let initialDraft: VoiceDraftSnapshot?
        if let draftSnapshot {
            initialDraft = draftSnapshot
        } else if let sessionDraftReader {
            guard let liveDraft = sessionDraftReader() else {
                clearSessionCallbacks()
                state = VoiceInputState(
                    phase: .error,
                    errorMessage: GoatL10n.sourceText("This draft is no longer available."),
                    errorAction: .retry
                )
                return
            }
            initialDraft = liveDraft
        } else {
            initialDraft = nil
        }

        operationToken &+= 1
        let token = operationToken
        let sessionID = UUID()
        isFinishing = false
        activeSessionTranscriber = transcriber
        activeDraftReader = sessionDraftReader
        activeCommitHandler = sessionCommitHandler
        capturedDraft = initialDraft
        activeRecordingSessionID = nil
        elapsedSeconds = 0
        audioLevels = Array(repeating: 0.0, count: VoiceInputMetering.waveformSampleCount)
        state = VoiceInputState(phase: .preparing)

        // Wait for any abandoned session's recorder cleanup before preparing a replacement capture.
        if let teardown = pendingTeardownTask {
            await teardown.value
            guard isCurrent(token) else { return }
        }

        let permission = await permissionAuthorizer.requestMicrophonePermission()
        guard isCurrent(token) else { return }
        guard permission.granted else {
            clearSessionCallbacks()
            capturedDraft = nil
            state = VoiceInputState(
                phase: .permissionDenied,
                errorMessage: permission.reason ?? GoatL10n.sourceText("Microphone access is required for voice input."),
                errorAction: permission.canAskAgain ? .retry : .openSettings
            )
            return
        }

        do {
            activePrewarmTask?.cancel()
            activePrewarmTask = nil
            if transcriber.preparesInBackground {
                // Fire remote `/api/voice/prewarm` non-blocking in parallel so mic startup is never stalled up to 10s.
                activePrewarmTask = Task {
                    try? await transcriber.prepare()
                }
            } else {
                try await transcriber.prepare()
                guard isCurrent(token) else { return }
            }

            // Re-serialize if teardown started while transcriber prepared.
            if let teardown = pendingTeardownTask {
                await teardown.value
                guard isCurrent(token) else { return }
            }

            recorderOwnerToken = token
            try await recorder.prepareToRecord()
            guard isCurrent(token) else {
                await releaseOwnedRecorderIfStillOwner(token)
                return
            }

            // Re-validate live draft immediately before opening the mic.
            if let sessionDraftReader {
                guard let latestDraft = sessionDraftReader(),
                      initialDraft == nil || latestDraft.ownerKey == initialDraft?.ownerKey
                else {
                    await releaseOwnedRecorderIfStillOwner(token)
                    guard isCurrent(token) else { return }
                    clearSessionCallbacks()
                    capturedDraft = nil
                    state = VoiceInputState(
                        phase: .error,
                        errorMessage: GoatL10n.sourceText("This draft is no longer available."),
                        errorAction: .retry
                    )
                    return
                }
                capturedDraft = latestDraft
            }

            await recorder.setEventHandler { [weak self] event in
                Task { @MainActor [weak self] in
                    await self?.handleRecorderEvent(event)
                }
            }
            guard isCurrent(token) else {
                await releaseOwnedRecorderIfStillOwner(token)
                return
            }

            try await recorder.startRecording(sessionID: sessionID, maxDurationSeconds: maxDurationSeconds)
            guard isCurrent(token) else {
                await releaseOwnedRecorderIfStillOwner(token)
                return
            }

            activeRecordingSessionID = sessionID
            state = VoiceInputState(
                phase: .recording,
                location: transcriber.location
            )
            startRecordingSessionLoop(for: token)
        } catch let voiceError as VoiceInputError {
            await releaseOwnedRecorderIfStillOwner(token)
            guard isCurrent(token) else { return }
            clearSessionCallbacks()
            capturedDraft = nil
            activeRecordingSessionID = nil
            state = VoiceInputState(
                phase: .error,
                errorMessage: voiceError.localizedDescription,
                errorAction: voiceError == .transcriberUnavailable ? nil : .retry
            )
        } catch {
            await releaseOwnedRecorderIfStillOwner(token)
            guard isCurrent(token) else { return }
            clearSessionCallbacks()
            capturedDraft = nil
            activeRecordingSessionID = nil
            state = VoiceInputState(
                phase: .error,
                errorMessage: GoatL10n.sourceText("Could not start voice recording."),
                errorAction: .retry
            )
        }
    }

    /// Stops recording, transcribes audio, reads the LIVE draft immediately before committing,
    /// and delivers merged text + caret index via `onCommit` (or the bound commit handler).
    @discardableResult
    public func stopAndTranscribe(
        readCurrentDraft: (@MainActor () -> VoiceDraftSnapshot?)? = nil,
        onCommit: (@MainActor (String, Int) -> Void)? = nil
    ) async -> String? {
        await finishRecording(
            alreadyStoppedAudioURL: nil,
            alreadyStopped: false,
            readCurrentDraft: readCurrentDraft,
            onCommit: onCommit
        )
    }

    /// Handles a recorder completion event (e.g., reaching `maxDurationSeconds` natively).
    /// Rejects stale completions whose `sessionID` does not match the active recording session.
    @discardableResult
    public func handleRecorderDidFinish(
        audioURL: URL?,
        sessionID: UUID,
        readCurrentDraft: (@MainActor () -> VoiceDraftSnapshot?)? = nil,
        onCommit: (@MainActor (String, Int) -> Void)? = nil
    ) async -> String? {
        guard state.phase == .recording,
              let currentSessionID = activeRecordingSessionID,
              currentSessionID == sessionID
        else {
            return nil
        }
        guard let audioURL else {
            await handleRecordingInterruption(sessionID: sessionID)
            return nil
        }
        return await finishRecording(
            alreadyStoppedAudioURL: audioURL,
            alreadyStopped: true,
            readCurrentDraft: readCurrentDraft,
            onCommit: onCommit
        )
    }

    /// Handles a recorder delegate event bridged from `AVFoundationVoiceRecorder`.
    public func handleRecorderEvent(_ event: VoiceRecordingEvent) async {
        switch event {
        case .didFinish(let sessionID, let audioURL, let successfully):
            guard sessionID == activeRecordingSessionID else { return }
            if successfully {
                _ = await handleRecorderDidFinish(audioURL: audioURL, sessionID: sessionID)
            } else {
                await handleRecordingInterruption(sessionID: sessionID)
            }
        case .encodeError(let sessionID, let message):
            guard sessionID == activeRecordingSessionID else { return }
            await handleRecordingInterruption(sessionID: sessionID, message: message)
        }
    }

    /// Handles an audio session interruption while recording.
    public func handleRecordingInterruption(
        sessionID: UUID? = nil,
        message: String? = nil
    ) async {
        guard state.phase == .recording else { return }
        let message = message ?? GoatL10n.sourceText("Voice recording was interrupted.")
        if let sessionID, sessionID != activeRecordingSessionID {
            return
        }
        let previousToken = operationToken
        operationToken &+= 1
        activeRecordingSessionID = nil
        stopRecordingSessionLoop()
        activePrewarmTask?.cancel()
        activePrewarmTask = nil
        clearSessionCallbacks()
        capturedDraft = nil
        resetMetering()
        state = VoiceInputState(
            phase: .error,
            errorMessage: message,
            errorAction: .retry
        )
        await releaseOwnedRecorderIfStillOwner(previousToken)
    }

    /// Explicitly inserts the last recorded transcript into the provided draft snapshot.
    @discardableResult
    public func insertLastTranscript(
        into draft: VoiceDraftSnapshot,
        onCommit: (String, Int) -> Void
    ) -> Bool {
        guard let transcript = state.lastTranscript, !transcript.isEmpty else { return false }
        let result = VoiceTranscriptInserter.resolveCommit(
            captured: draft,
            current: draft,
            transcript: transcript,
            locale: resolveCurrentTranscriber()?.locale ?? "en-US"
        )
        guard case .commit(let mergedText, let cursor) = result else {
            return false
        }
        onCommit(mergedText, cursor)
        state = .idle
        return true
    }

    /// Cancels an active dictation session (setting `.cancelled`) or dismisses a resting error state.
    public func cancel() async {
        switch state.phase {
        case .idle:
            return
        case .cancelled, .error, .permissionDenied:
            capturedDraft = nil
            state = .idle
        case .preparing, .recording, .transcribing:
            let previousToken = operationToken
            operationToken &+= 1
            activeRecordingSessionID = nil
            stopRecordingSessionLoop()
            activePrewarmTask?.cancel()
            activePrewarmTask = nil
            activeTranscriptionTask?.cancel()
            activeTranscriptionTask = nil
            clearSessionCallbacks()
            capturedDraft = nil
            resetMetering()
            state = VoiceInputState(phase: .cancelled)
            await releaseOwnedRecorderIfStillOwner(previousToken)
        }
    }

    /// Dismisses any visible error, permission-denied, or cancelled banner back to `.idle`.
    public func dismissError() {
        switch state.phase {
        case .error, .permissionDenied, .cancelled:
            state = .idle
        case .idle, .preparing, .recording, .transcribing:
            break
        }
    }

    /// Resets any non-active state cleanly back to `.idle`.
    public func resetToIdle() {
        if !state.blocksSubmission {
            state = .idle
        }
    }

    /// Handles app moving to background: stops active capture and surfaces a recoverable retry error.
    public func handleBackgroundTransition() async {
        switch state.phase {
        case .preparing:
            let previousToken = operationToken
            operationToken &+= 1
            stopRecordingSessionLoop()
            activePrewarmTask?.cancel()
            activePrewarmTask = nil
            clearSessionCallbacks()
            capturedDraft = nil
            resetMetering()
            state = VoiceInputState(
                phase: .error,
                errorMessage: GoatL10n.sourceText("Voice input stopped when the app moved to the background."),
                errorAction: .retry
            )
            await releaseOwnedRecorderIfStillOwner(previousToken)
        case .recording:
            await handleRecordingInterruption()
        case .idle, .transcribing, .cancelled, .permissionDenied, .error:
            break
        }
    }

    // MARK: - Live Metering & Timer

    /// Polls the audio recorder once and appends the normalized level if this session is still current.
    public func pollMeterSample() async {
        guard state.phase == .recording else { return }
        let token = operationToken
        let decibels = await recorder.sampleDecibels()
        guard isCurrent(token), state.phase == .recording else { return }
        recordMeterSample(decibels: decibels)
    }

    /// Normalizes a raw dBFS reading and shifts it into the 64-sample monochrome waveform buffer.
    public func recordMeterSample(decibels: Double?) {
        let normalized = VoiceInputMetering.normalizeDecibels(decibels)
        audioLevels = VoiceInputMetering.appendNormalizedLevel(normalized, to: audioLevels)
    }

    /// Advances the recording timer; automatically triggers transcription at `maxDurationSeconds`.
    public func advanceElapsedSeconds(
        by delta: Int = 1,
        readCurrentDraft: (@MainActor () -> VoiceDraftSnapshot?)? = nil,
        onCommit: (@MainActor (String, Int) -> Void)? = nil
    ) async {
        guard state.phase == .recording, delta > 0 else { return }
        elapsedSeconds += delta
        if elapsedSeconds >= maxDurationSeconds {
            _ = await stopAndTranscribe(readCurrentDraft: readCurrentDraft, onCommit: onCommit)
        }
    }

    // MARK: - Private Implementation

    private func finishRecording(
        alreadyStoppedAudioURL: URL?,
        alreadyStopped: Bool,
        readCurrentDraft: (@MainActor () -> VoiceDraftSnapshot?)?,
        onCommit: (@MainActor (String, Int) -> Void)?
    ) async -> String? {
        guard state.phase == .recording, !isFinishing else { return nil }
        guard let transcriber = activeSessionTranscriber ?? resolveCurrentTranscriber() else {
            let previousToken = operationToken
            operationToken &+= 1
            stopRecordingSessionLoop()
            await releaseOwnedRecorderIfStillOwner(previousToken)
            state = VoiceInputState(
                phase: .error,
                errorMessage: VoiceInputError.transcriberUnavailable.localizedDescription,
                errorAction: nil
            )
            return nil
        }

        isFinishing = true
        defer { isFinishing = false }

        let token = operationToken
        let sessionDraftReader = activeDraftReader
        let sessionCommitHandler = activeCommitHandler
        activeRecordingSessionID = nil
        stopRecordingSessionLoop()
        state = VoiceInputState(
            phase: .transcribing,
            location: transcriber.location
        )

        do {
            let audioURL: URL?
            if alreadyStopped {
                audioURL = alreadyStoppedAudioURL
                if recorderOwnerToken == token {
                    recorderOwnerToken = nil
                }
                await recorder.releaseAudioSession()
            } else {
                audioURL = try await recorder.stopRecording()
                if recorderOwnerToken == token {
                    recorderOwnerToken = nil
                }
            }
            guard let audioURL else {
                guard isCurrent(token) else { return nil }
                clearSessionCallbacks()
                capturedDraft = nil
                state = VoiceInputState(
                    phase: .error,
                    errorMessage: GoatL10n.sourceText("Could not finish voice recording."),
                    errorAction: .retry
                )
                return nil
            }
            defer {
                try? FileManager.default.removeItem(at: audioURL)
            }
            guard isCurrent(token) else { return nil }

            let transcriptionTask = Task<String, any Error> {
                try await transcriber.transcribe(audioURL: audioURL)
            }
            activeTranscriptionTask = transcriptionTask
            let rawTranscript = try await transcriptionTask.value
            if activeTranscriptionTask == transcriptionTask {
                activeTranscriptionTask = nil
            }
            guard isCurrent(token) else { return nil }

            let trimmedTranscript = rawTranscript.trimmingCharacters(in: .whitespacesAndNewlines)
            let commitHandler = onCommit ?? sessionCommitHandler

            if let captured = capturedDraft {
                // Read the live draft AFTER transcription finishes; a missing draft is stale.
                let liveDraft = readCurrentDraft != nil ? readCurrentDraft?() : sessionDraftReader?()
                let commitResult = VoiceTranscriptInserter.resolveCommit(
                    captured: captured,
                    current: liveDraft,
                    transcript: rawTranscript,
                    locale: transcriber.locale
                )
                clearSessionCallbacks()
                capturedDraft = nil
                switch commitResult {
                case .stale:
                    state = VoiceInputState(
                        phase: .error,
                        errorMessage: GoatL10n.sourceText("The draft changed while voice input was running. The transcript was not added."),
                        errorAction: .retry
                    )
                    return nil
                case .empty:
                    state = VoiceInputState(
                        phase: .error,
                        errorMessage: GoatL10n.sourceText("No speech was detected."),
                        errorAction: .retry
                    )
                    return nil
                case .commit(let mergedText, let cursor):
                    commitHandler?(mergedText, cursor)
                    resetMetering()
                    state = VoiceInputState(
                        phase: .idle,
                        lastTranscript: trimmedTranscript
                    )
                    return trimmedTranscript
                }
            }

            clearSessionCallbacks()
            guard !trimmedTranscript.isEmpty else {
                state = VoiceInputState(
                    phase: .error,
                    errorMessage: GoatL10n.sourceText("No speech was detected."),
                    errorAction: .retry
                )
                return nil
            }

            commitHandler?(trimmedTranscript, trimmedTranscript.count)
            resetMetering()
            state = VoiceInputState(
                phase: .idle,
                lastTranscript: trimmedTranscript
            )
            return trimmedTranscript
        } catch is CancellationError {
            activeTranscriptionTask = nil
            return nil
        } catch let voiceError as VoiceInputError {
            activeTranscriptionTask = nil
            guard isCurrent(token) else { return nil }
            clearSessionCallbacks()
            capturedDraft = nil
            state = VoiceInputState(
                phase: .error,
                errorMessage: voiceError.localizedDescription,
                errorAction: voiceError == .transcriberUnavailable ? nil : .retry
            )
            return nil
        } catch {
            activeTranscriptionTask = nil
            guard isCurrent(token) else { return nil }
            clearSessionCallbacks()
            capturedDraft = nil
            state = VoiceInputState(
                phase: .error,
                errorMessage: GoatL10n.sourceText("Could not transcribe this recording."),
                errorAction: .retry
            )
            return nil
        }
    }

    private func startRecordingSessionLoop(for token: UInt64) {
        stopRecordingSessionLoop()
        guard meterIntervalNanoseconds > 0 else { return }
        let startTime = Date()
        let interval = meterIntervalNanoseconds
        let limit = maxDurationSeconds
        recordingSessionTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: interval)
                guard !Task.isCancelled, let self else { return }
                guard self.isCurrent(token), self.state.phase == .recording else { return }
                await self.pollMeterSample()
                guard self.isCurrent(token), self.state.phase == .recording else { return }
                let computedElapsed = max(0, Int(Date().timeIntervalSince(startTime)))
                if computedElapsed != self.elapsedSeconds {
                    self.elapsedSeconds = computedElapsed
                }
                if computedElapsed >= limit {
                    _ = await self.stopAndTranscribe()
                    return
                }
            }
        }
    }

    private func stopRecordingSessionLoop() {
        recordingSessionTask?.cancel()
        recordingSessionTask = nil
    }

    private func releaseOwnedRecorderIfStillOwner(_ token: UInt64) async {
        guard recorderOwnerToken == token else { return }
        recorderOwnerToken = nil
        let recorder = self.recorder
        let task = Task {
            await recorder.cancelRecording()
        }
        pendingTeardownTask = task
        await task.value
        if pendingTeardownTask == task {
            pendingTeardownTask = nil
        }
    }

    private var canStartFromCurrentPhase: Bool {
        switch state.phase {
        case .idle, .cancelled, .error, .permissionDenied:
            return true
        case .preparing, .recording, .transcribing:
            return false
        }
    }

    private func isCurrent(_ token: UInt64) -> Bool {
        token == operationToken
    }

    private func clearSessionCallbacks() {
        activeDraftReader = nil
        activeCommitHandler = nil
        activeSessionTranscriber = nil
    }

    private func resetMetering() {
        elapsedSeconds = 0
        audioLevels = Array(repeating: 0.0, count: VoiceInputMetering.waveformSampleCount)
    }
}
