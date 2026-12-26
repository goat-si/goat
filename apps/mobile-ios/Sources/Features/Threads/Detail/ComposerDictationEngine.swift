import Foundation
#if canImport(UIKit)
import UIKit
#endif
#if canImport(AVFoundation)
import AVFoundation
#endif
#if os(iOS) && canImport(Speech)
import Speech
#endif

/// Wraps an audio recorder with immediate app-background (`willResignActive` / `didEnterBackground`)
/// and `AVAudioSession` interruption teardown so live microphone capture never stays open in background
/// under `UIBackgroundModes = [audio]` (`IOS-P0-11`).
actor BackgroundGuardedVoiceRecorder: VoiceAudioRecording {
    private final class LifecycleState: @unchecked Sendable {
        private let lock = NSLock()
        private var backgrounded = false
        private var recordingActive = false
        private var generation: UInt64 = 0
        private var observers: [any NSObjectProtocol] = []
        private var onBackgroundStop: (@Sendable () -> Void)?
        private var onInterruptionStop: (@Sendable () -> Void)?
        private let notificationCenter: NotificationCenter
        private let underlying: any VoiceAudioRecording

        init(
            underlying: any VoiceAudioRecording,
            notificationCenter: NotificationCenter
        ) {
            self.underlying = underlying
            self.notificationCenter = notificationCenter
        }

        deinit {
            let toRemove: [any NSObjectProtocol] = lock.withLock {
                let current = observers
                observers.removeAll()
                return current
            }
            for token in toRemove {
                notificationCenter.removeObserver(token)
            }
            let wasActive = lock.withLock { recordingActive }
            if wasActive {
                let recorder = underlying
                Task.detached(priority: .userInitiated) {
                    await recorder.cancelRecording()
                }
            }
        }

        var isBackgrounded: Bool { lock.withLock { backgrounded } }
        var currentGeneration: UInt64 { lock.withLock { generation } }

        func setBackgrounded(_ value: Bool) {
            lock.withLock { backgrounded = value }
        }

        func setRecordingActive(_ value: Bool) {
            lock.withLock { recordingActive = value }
        }

        /// Atomically clears `recordingActive`, bumps the lifecycle generation (fencing any in-flight
        /// `prepareToRecord`/`startRecording` await), optionally updates `backgrounded`, and returns
        /// `true` iff recording was active so idle app switches never deactivate `AVAudioSession`.
        func takeRecordingActiveAndBumpGeneration(setBackgrounded newBackgrounded: Bool?) -> Bool {
            lock.withLock {
                if let newBackgrounded {
                    backgrounded = newBackgrounded
                }
                generation &+= 1
                let wasActive = recordingActive
                recordingActive = false
                return wasActive
            }
        }

        func setHandlers(
            onBackgroundStop: (@Sendable () -> Void)?,
            onInterruptionStop: (@Sendable () -> Void)?
        ) {
            lock.withLock {
                self.onBackgroundStop = onBackgroundStop
                self.onInterruptionStop = onInterruptionStop
            }
        }

        func installObservers(
            backgroundNames: [Notification.Name],
            foregroundNames: [Notification.Name],
            onBackgroundEvent: @escaping @Sendable () -> Void,
            onInterruptionEvent: @escaping @Sendable () -> Void
        ) {
            var installed: [any NSObjectProtocol] = []
            for name in backgroundNames {
                let token = notificationCenter.addObserver(forName: name, object: nil, queue: nil) { [weak self] _ in
                    guard let self else { return }
                    let wasActive = self.takeRecordingActiveAndBumpGeneration(setBackgrounded: true)
                    if wasActive {
                        onBackgroundEvent()
                    }
                    let cb = self.lock.withLock { self.onBackgroundStop }
                    cb?()
                }
                installed.append(token)
            }
            for name in foregroundNames {
                let token = notificationCenter.addObserver(forName: name, object: nil, queue: nil) { [weak self] _ in
                    self?.setBackgrounded(false)
                }
                installed.append(token)
            }
            #if os(iOS) && canImport(AVFoundation)
            let interruptionToken = notificationCenter.addObserver(
                forName: AVAudioSession.interruptionNotification,
                object: nil,
                queue: nil
            ) { [weak self] notification in
                guard let self else { return }
                let rawType = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
                guard rawType == AVAudioSession.InterruptionType.began.rawValue else { return }
                let wasActive = self.takeRecordingActiveAndBumpGeneration(setBackgrounded: nil)
                if wasActive {
                    onInterruptionEvent()
                }
                let cb = self.lock.withLock { self.onInterruptionStop }
                cb?()
            }
            installed.append(interruptionToken)
            #endif
            lock.withLock {
                observers.append(contentsOf: installed)
            }
        }
    }

    private let underlying: any VoiceAudioRecording
    private let lifecycle: LifecycleState

    init(
        underlying: any VoiceAudioRecording,
        notificationCenter: NotificationCenter = .default,
        backgroundNotifications: [Notification.Name] = [
            ComposerDictationEngine.appWillResignActiveNotification,
            ComposerDictationEngine.appDidEnterBackgroundNotification,
        ],
        foregroundNotifications: [Notification.Name] = [
            ComposerDictationEngine.appDidBecomeActiveNotification,
        ]
    ) {
        self.underlying = underlying
        let state = LifecycleState(underlying: underlying, notificationCenter: notificationCenter)
        self.lifecycle = state
        let underlyingRecorder = underlying
        state.installObservers(
            backgroundNames: backgroundNotifications,
            foregroundNames: foregroundNotifications,
            onBackgroundEvent: {
                Task.detached(priority: .userInitiated) {
                    await underlyingRecorder.cancelRecording()
                }
            },
            onInterruptionEvent: {
                Task.detached(priority: .userInitiated) {
                    await underlyingRecorder.cancelRecording()
                }
            }
        )
    }

    nonisolated func attachLifecycleHandlers(
        onBackgroundStop: (@Sendable () -> Void)?,
        onInterruptionStop: (@Sendable () -> Void)?
    ) {
        lifecycle.setHandlers(onBackgroundStop: onBackgroundStop, onInterruptionStop: onInterruptionStop)
    }

    func setEventHandler(_ handler: (@Sendable (VoiceRecordingEvent) -> Void)?) async {
        await underlying.setEventHandler(handler)
    }

    func prepareToRecord() async throws {
        guard !lifecycle.isBackgrounded else {
            lifecycle.setRecordingActive(false)
            await underlying.cancelRecording()
            throw VoiceInputError.recordingInterrupted(GoatL10n.sourceText("Voice input stopped when the app moved to the background."))
        }
        let startGeneration = lifecycle.currentGeneration
        lifecycle.setRecordingActive(true)
        do {
            try await underlying.prepareToRecord()
        } catch {
            lifecycle.setRecordingActive(false)
            throw error
        }
        if lifecycle.isBackgrounded || lifecycle.currentGeneration != startGeneration {
            lifecycle.setRecordingActive(false)
            await underlying.cancelRecording()
            throw VoiceInputError.recordingInterrupted(GoatL10n.sourceText("Voice input stopped when the app moved to the background."))
        }
    }

    func startRecording(maxDurationSeconds: Int) async throws {
        try await startRecording(sessionID: UUID(), maxDurationSeconds: maxDurationSeconds)
    }

    func startRecording(sessionID: UUID, maxDurationSeconds: Int) async throws {
        guard !lifecycle.isBackgrounded else {
            lifecycle.setRecordingActive(false)
            await underlying.cancelRecording()
            throw VoiceInputError.recordingInterrupted(GoatL10n.sourceText("Voice input stopped when the app moved to the background."))
        }
        let startGeneration = lifecycle.currentGeneration
        lifecycle.setRecordingActive(true)
        do {
            try await underlying.startRecording(sessionID: sessionID, maxDurationSeconds: maxDurationSeconds)
        } catch {
            lifecycle.setRecordingActive(false)
            throw error
        }
        if lifecycle.isBackgrounded || lifecycle.currentGeneration != startGeneration {
            lifecycle.setRecordingActive(false)
            await underlying.cancelRecording()
            throw VoiceInputError.recordingInterrupted(GoatL10n.sourceText("Voice input stopped when the app moved to the background."))
        }
    }

    func stopRecording() async throws -> URL? {
        lifecycle.setRecordingActive(false)
        return try await underlying.stopRecording()
    }

    func cancelRecording() async {
        lifecycle.setRecordingActive(false)
        await underlying.cancelRecording()
    }

    func releaseAudioSession() async {
        lifecycle.setRecordingActive(false)
        await underlying.releaseAudioSession()
    }

    func sampleDecibels() async -> Double? {
        guard !lifecycle.isBackgrounded else { return nil }
        return await underlying.sampleDecibels()
    }
}

/// Builds the composer's dictation model with Settings > Microphone environment selection,
/// on-device Apple iOS 26 `SpeechTranscriber`, and Pen HTTP `/api/voice/transcribe` fallback (`P1-09`).
@MainActor
enum ComposerDictationEngine {
    #if canImport(UIKit)
    nonisolated static let appWillResignActiveNotification = UIApplication.willResignActiveNotification
    nonisolated static let appDidEnterBackgroundNotification = UIApplication.didEnterBackgroundNotification
    nonisolated static let appDidBecomeActiveNotification = UIApplication.didBecomeActiveNotification
    #else
    nonisolated static let appWillResignActiveNotification = Notification.Name("si.goat.native.dictation.willResignActive")
    nonisolated static let appDidEnterBackgroundNotification = Notification.Name("si.goat.native.dictation.didEnterBackground")
    nonisolated static let appDidBecomeActiveNotification = Notification.Name("si.goat.native.dictation.didBecomeActive")
    #endif

    /// Lazily registered workspace client so composers outside Settings can resolve connected
    /// remote voice transcription targets without touching SQLite/Keychain pre-cutover.
    private static var sharedClientProvider: (@MainActor () -> (any GoatCoreClientProtocol)?)?

    static func registerClientProvider(_ provider: (@MainActor () -> (any GoatCoreClientProtocol)?)?) {
        sharedClientProvider = provider
    }

    static func makeVoiceInput(
        client: (any GoatCoreClientProtocol)? = nil,
        preferences: SettingsPreferences = .app,
        locale: Locale = .current,
        recorder: (any VoiceAudioRecording)? = nil,
        permissionAuthorizer: any VoicePermissionAuthorizing = SystemVoicePermissionAuthorizer(),
        notificationCenter: NotificationCenter = .default,
        onDeviceFactory: @escaping @MainActor (Locale) -> (any VoiceAudioTranscribing)? = { onDeviceTranscriber(locale: $0) }
    ) -> VoiceInputViewModel {
        let baseRecorder: any VoiceAudioRecording = recorder ?? AVFoundationVoiceRecorder(preferredMicrophoneOrder: {
            await MainActor.run { preferences.document.resolvedMicrophones }
        })
        let guardedRecorder = BackgroundGuardedVoiceRecorder(
            underlying: baseRecorder,
            notificationCenter: notificationCenter
        )
        let viewModel = VoiceInputViewModel(
            permissionAuthorizer: permissionAuthorizer,
            recorder: guardedRecorder,
            transcriberResolver: {
                resolveTranscriber(
                    client: client ?? sharedClientProvider?(),
                    preferences: preferences,
                    locale: locale,
                    onDeviceFactory: onDeviceFactory
                )
            }
        )
        guardedRecorder.attachLifecycleHandlers(
            onBackgroundStop: { [weak viewModel] in
                Task { @MainActor in
                    await viewModel?.handleBackgroundTransition()
                }
            },
            onInterruptionStop: { [weak viewModel] in
                Task { @MainActor in
                    await viewModel?.handleRecordingInterruption(message: GoatL10n.sourceText("Voice recording was interrupted."))
                }
            }
        )
        return viewModel
    }

    /// Resolves the active transcriber in RN priority order (`SettingsMicrophonePageModel.swift:41-47`,
    /// `voiceTranscription.ios.ts`, `mobileSpeechRequest.ts`):
    /// 1. Explicit Settings > Microphone `voiceTranscriptionEnvironmentId` when connected AND advertising `"speech"`.
    /// 2. On-device iOS 26 `SpeechTranscriber` when available.
    /// 3. Connected host advertising `"speech"` via Pen HTTP `/api/voice/transcribe`.
    static func resolveTranscriber(
        client: (any GoatCoreClientProtocol)?,
        preferences: SettingsPreferences = .app,
        locale: Locale = .current,
        onDeviceFactory: @MainActor (Locale) -> (any VoiceAudioTranscribing)? = { onDeviceTranscriber(locale: $0) }
    ) -> (any VoiceAudioTranscribing)? {
        let voiceClient = client as? any GoatCoreVoiceTranscribing
        let targets = voiceClient?.availableVoiceTranscriptionTargets() ?? []
        let selectedEnvID = preferences.document.voiceTranscriptionEnvironmentId?
            .trimmingCharacters(in: .whitespacesAndNewlines)

        if let voiceClient, let selectedEnvID, !selectedEnvID.isEmpty,
           let matched = targets.first(where: { $0.id == selectedEnvID }),
           matched.speechAvailable {
            return RemoteEnvironmentVoiceTranscriber(
                environmentID: matched.id,
                label: matched.label,
                locale: locale.identifier,
                client: voiceClient
            )
        }

        if let onDevice = onDeviceFactory(locale) {
            return onDevice
        }

        if let voiceClient, let fallback = targets.first(where: \.speechAvailable) {
            return RemoteEnvironmentVoiceTranscriber(
                environmentID: fallback.id,
                label: fallback.label,
                locale: locale.identifier,
                client: voiceClient
            )
        }
        return nil
    }

    static func onDeviceTranscriber(locale: Locale) -> (any VoiceAudioTranscribing)? {
        #if os(iOS) && canImport(Speech)
        if #available(iOS 26.0, *), SpeechTranscriber.isAvailable {
            return AppleOnDeviceVoiceTranscriber(locale: locale.identifier)
        }
        #endif
        return nil
    }
}

#if os(iOS) && canImport(Speech)
/// On-device transcription with `SpeechAnalyzer` + `SpeechTranscriber` (iOS 26), the native counterpart of RN's
/// `AppleTranscription` this-device path. Audio comes from the 11C recorder as a finished file.
@available(iOS 26.0, *)
struct AppleOnDeviceVoiceTranscriber: VoiceAudioTranscribing {
    let location: VoiceTranscriptionLocation = .thisDevice
    let locale: String

    func prepare() async throws {
        let transcriber = try await makeTranscriber()
        if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
            try await request.downloadAndInstall()
        }
    }

    func transcribe(audioURL: URL) async throws -> String {
        let transcriber = try await makeTranscriber()
        let analyzer = SpeechAnalyzer(modules: [transcriber])
        let file = try AVAudioFile(forReading: audioURL)
        async let text: String = transcriber.results.reduce(into: "") { partial, result in
            partial += String(result.text.characters)
        }
        if let lastSample = try await analyzer.analyzeSequence(from: file) {
            try await analyzer.finalizeAndFinish(through: lastSample)
        } else {
            await analyzer.cancelAndFinishNow()
        }
        return try await text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func makeTranscriber() async throws -> SpeechTranscriber {
        guard let supported = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: locale)) else {
            throw VoiceInputError.transcriberUnavailable
        }
        return SpeechTranscriber(locale: supported, preset: .transcription)
    }
}
#endif
