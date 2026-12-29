import Foundation

#if canImport(AVFoundation)
import AVFoundation
#endif

/// Reason why the live voice audio session was torn down.
public enum LiveVoiceAudioTeardownReason: String, Sendable, Equatable {
    case userEnded = "user_ended"
    case enteredBackground = "entered_background"
    case audioInterruption = "audio_interruption"
    case routeLost = "route_lost"
    case sessionFailed = "session_failed"
    case deallocated
}

/// Events surfaced by `LiveVoiceAudioSessionManaging` to `LiveVoiceV2SessionController`.
public enum LiveVoiceAudioEvent: Sendable, Equatable {
    case inputLevel(Double)
    case capturedPcm16(Data, sampleRateHz: Int)
    case interruptionBegan
    case interruptionEnded(shouldResume: Bool)
    case routeChangedOldDeviceUnavailable
    case engineConfigurationChanged
}

/// Hardware execution mode for `AVFoundationLiveVoiceAudioManager`.
/// On iOS, defaults to `.liveHardware` (full `AVAudioSession` + `AVAudioEngine` + `AVAudioPlayerNode`
/// + `inputNode` tap). On macOS SwiftPM tests, defaults to `.headlessEngine` so real `AVAudioEngine`
/// / `AVAudioPlayerNode` / PCM16 codec & backpressure paths execute deterministically without
/// triggering macOS TCC microphone prompts.
public enum LiveVoiceAudioHardwareMode: Sendable, Equatable {
    case liveHardware
    case headlessEngine

    public static var platformDefault: LiveVoiceAudioHardwareMode {
        #if os(iOS)
        return .liveHardware
        #else
        return .headlessEngine
        #endif
    }
}

/// Testable abstraction over iOS `AVAudioSession` + `AVAudioEngine` + `AVAudioPlayerNode`
/// full-duplex voice capture, downlink PCM playback, barge-in flush, and deterministic teardown.
public protocol LiveVoiceAudioSessionManaging: AnyObject, Sendable {
    func activateFullDuplex(
        speakerEnabled: Bool,
        onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void
    ) async throws
    /// The call's audio session without the native engine: a WebRTC page owns the microphone and the sound.
    func activateForWebRTC(
        speakerEnabled: Bool,
        onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void
    ) async throws
    func setMuted(_ muted: Bool) async
    func setSpeakerEnabled(_ enabled: Bool) async
    func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async
    func cutAssistantPlayback() async
    /// Suspends active audio capture/playback on a system interruption while preserving
    /// interruption observers so a later `.interruptionEnded` event can still be delivered.
    func pauseForInterruption() async
    /// Builds the engine again after the system stopped it. Throws when the call has no sound and no microphone afterwards.
    func recoverFromConfigurationChange() async throws
    func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async
    func audioDiagnosticsSnapshot() async -> LiveVoiceAudioDiagnostics
}

public extension LiveVoiceAudioSessionManaging {
    func activateForWebRTC(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {}
    func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async {}
    func recoverFromConfigurationChange() async throws {}
    func audioDiagnosticsSnapshot() async -> LiveVoiceAudioDiagnostics { .empty }
}

/// Production iOS full-duplex audio session manager built on `AVAudioSession` (`.playAndRecord` +
/// `.voiceChat`), `AVAudioEngine`, `AVAudioPlayerNode`, hardware Voice Processing IO (AEC where
/// available), 16 kHz mono PCM16 uplink `inputNode` tap capture, bounded downlink PCM16 playback
/// with instant barge-in flush, interruption/route/configuration-change recovery, and idempotent
/// teardown.
///
/// Concurrency invariants:
/// - Every `AVAudioEngine` / `AVAudioPlayerNode` / `AVAudioSession` graph mutation, playback
///   schedule, format switch, flush, pause, and teardown runs serialized on `engineQueue` so
///   graph mutations can never race or trigger AVFoundation `NSException`s.
/// - The real-time CoreAudio `inputNode` tap NEVER dispatches onto `engineQueue`; it reads
///   lightweight atomic state under `stateLock` and converts PCM16 under a dedicated
///   `uplinkConverterLock` so resampling never delays barge-in flushes.
public final class AVFoundationLiveVoiceAudioManager: LiveVoiceAudioSessionManaging, @unchecked Sendable {
    private let engineQueue: DispatchQueue
    private let sessionID = UUID()
    private static let sessionOwner = LiveVoiceSessionOwner()
    private let stateLock = NSLock()
    private let uplinkConverterLock = NSLock()
    private let hardwareMode: LiveVoiceAudioHardwareMode

    // Lightweight state shared between engineQueue, audio tap, and playback completion callbacks.
    private var isActivated = false
    private var isAudioSessionActive = false
    private var isPausedForInterruption = false
    private var isPerformingSelfConfig = false
    private var isMuted = false
    private var isSpeakerEnabled = true
    private var isVoiceProcessingEnabled = false
    private var configuredDownlinkSampleRateHz = LiveVoicePcmConstants.defaultDownlinkSampleRateHz
    private var eventHandler: (@Sendable (LiveVoiceAudioEvent) -> Void)?
    private var sessionObserverTokens: [any NSObjectProtocol] = []
    private var engineConfigObserverToken: (any NSObjectProtocol)?
    private var downlinkGate: LiveVoiceDownlinkBufferGate
    private var capturedUplinkBuffers = 0
    private var capturedUplinkBytes = 0

    // Owned exclusively by `engineQueue` (except `uplinkConverter`, owned by `uplinkConverterLock`).
    #if canImport(AVFoundation)
    private var graph: LiveVoiceEngineGraph?
    private var uplinkConverter: AVAudioConverter?
    /// The call runs on this engine. It stays true while a restart failed and there is none.
    private var needsEngine = false
    /// The call started with a microphone, so a restart without one is a failure.
    private var needsMicrophone = false
    /// Engines given up since the last sound that one of them took.
    private var lostGraphs = 0
    private static let maxLostGraphs = 3
    private let startEngine: (@Sendable (AVAudioEngine) throws -> Void)?
    #endif

    /// `startEngine` replaces the start of the engine in tests. Nil starts it on live hardware only. Tests can hold `engineQueue`.
    public init(
        hardwareMode: LiveVoiceAudioHardwareMode = .platformDefault,
        maxPendingDownlinkBuffers: Int = LiveVoicePcmConstants.maxDownlinkPendingBuffers,
        maxPendingDownlinkBytes: Int = LiveVoicePcmConstants.maxDownlinkPendingBytes,
        engineQueue: DispatchQueue = DispatchQueue(label: "si.goat.mobile.livevoice.audio.engine", qos: .userInitiated),
        startEngine: (@Sendable (AVAudioEngine) throws -> Void)? = nil
    ) {
        self.engineQueue = engineQueue
        self.startEngine = startEngine
        self.hardwareMode = hardwareMode
        self.downlinkGate = LiveVoiceDownlinkBufferGate(
            maxPendingBuffers: maxPendingDownlinkBuffers,
            maxPendingBytes: maxPendingDownlinkBytes
        )
    }

    deinit {
        removeObserversSync()
        #if canImport(AVFoundation)
        // The last owner can let go on any thread, and only the engine queue may touch the engine and the session.
        let graph = UncheckedSendableBox(graph), sessionID = sessionID
        let endsSession = isAudioSessionActive && hardwareMode == .liveHardware
        engineQueue.async {
            graph.value?.tearDown()
            if endsSession { Self.endAudioSession(of: sessionID) }
        }
        #endif
    }

    /// The app has one audio session. A call that ends late leaves it alone once a newer call has taken it.
    private static func endAudioSession(of sessionID: UUID) {
        #if os(iOS) && canImport(AVFoundation)
        sessionOwner.release(sessionID) {
            let session = AVAudioSession.sharedInstance()
            try? session.overrideOutputAudioPort(.none)
            try? session.setActive(false, options: [.notifyOthersOnDeactivation])
        }
        #endif
    }

    // MARK: - Serial Engine Queue Helpers

    private func onEngineQueue<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
        await withCheckedContinuation { continuation in
            engineQueue.async {
                continuation.resume(returning: work())
            }
        }
    }

    private func onEngineQueueThrowing<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            engineQueue.async {
                do {
                    continuation.resume(returning: try work())
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    // MARK: - LiveVoiceAudioSessionManaging

    public func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {
        try await activate(withEngine: true, speakerEnabled: speakerEnabled, onEvent: onEvent)
    }

    public func activateForWebRTC(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {
        try await activate(withEngine: false, speakerEnabled: speakerEnabled, onEvent: onEvent)
    }

    private func activate(
        withEngine: Bool, speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void
    ) async throws {
        try await onEngineQueueThrowing { [self] in
            stateLock.withLock {
                isSpeakerEnabled = speakerEnabled
                isMuted = false
                isPausedForInterruption = false
                eventHandler = onEvent
                isPerformingSelfConfig = true
            }
            defer {
                stateLock.withLock { isPerformingSelfConfig = false }
            }

            do {
                #if os(iOS) && canImport(AVFoundation)
                if hardwareMode == .liveHardware {
                    try configureAndActivateIOSAudioSessionOnQueue(speakerEnabled: speakerEnabled, forEngine: withEngine)
                }
                #endif

                #if canImport(AVFoundation)
                needsEngine = withEngine
                if withEngine {
                    let rate = stateLock.withLock { configuredDownlinkSampleRateHz }
                    needsMicrophone = false
                    lostGraphs = 0
                    try prepareAndStartAudioEngineOnQueue(sampleRateHz: rate)
                    needsMicrophone = graph?.hasMicrophone == true
                    installEngineConfigurationObserverOnQueue()
                } else {
                    teardownEngineOnlyOnQueue()
                }
                #endif

                #if os(iOS) && canImport(AVFoundation)
                if hardwareMode == .liveHardware {
                    installIOSSessionObserversOnQueue()
                }
                #endif

                stateLock.withLock {
                    isActivated = true
                    isPausedForInterruption = false
                }
            } catch {
                teardownAllOnQueue(deactivateAudioSession: true)
                throw error
            }
        }
    }

    public func setMuted(_ muted: Bool) async {
        let handler = stateLock.withLock { () -> (@Sendable (LiveVoiceAudioEvent) -> Void)? in
            isMuted = muted
            return eventHandler
        }
        if muted {
            handler?(.inputLevel(0))
        }
    }

    public func setSpeakerEnabled(_ enabled: Bool) async {
        await onEngineQueue { [self] in
            stateLock.withLock {
                isSpeakerEnabled = enabled
                isPerformingSelfConfig = true
            }
            #if os(iOS) && canImport(AVFoundation)
            if hardwareMode == .liveHardware {
                let session = AVAudioSession.sharedInstance()
                // The category goes first: with .defaultToSpeaker left in it, clearing the override keeps the speaker.
                if stateLock.withLock({ isAudioSessionActive }) {
                    try? session.setCategory(.playAndRecord, mode: .voiceChat, options: Self.categoryOptions(speakerEnabled: enabled))
                    try? session.overrideOutputAudioPort(enabled ? .speaker : .none)
                }
            }
            #endif
            stateLock.withLock { isPerformingSelfConfig = false }
        }
    }

    public func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async {
        let aligned = LiveVoiceV2PcmAudioCodec.sanitizePcm16Data(data)
        guard !aligned.isEmpty else { return }
        let safeRate = LiveVoiceV2PcmAudioCodec.sanitizedSampleRateHz(sampleRateHz)

        #if canImport(AVFoundation)
        guard let buffer = LiveVoiceV2PcmAudioCodec.pcm16DataToFloat32Buffer(aligned, sampleRateHz: safeRate) else {
            return
        }
        let boxedBuffer = UncheckedSendableBox(buffer)

        await onEngineQueue { [self] in
            let canAccept = stateLock.withLock { isActivated && !isPausedForInterruption }
            guard canAccept, let graph else { return }

            do {
                if stateLock.withLock({ configuredDownlinkSampleRateHz }) != safeRate {
                    // Flushed first, so the callbacks of buffers from before the switch are ignored.
                    // The rate is kept first too: an engine that takes the place of this one starts with it.
                    stateLock.withLock {
                        _ = downlinkGate.flush()
                        configuredDownlinkSampleRateHz = safeRate
                    }
                    try graph.switchPlayback(toSampleRateHz: safeRate)
                }
                try graph.resume()
            } catch let error as LiveVoiceV2Error {
                loseGraphOnQueue(error)
                return
            } catch {
                // The system does not let the engine start now. The next sound tries again.
                GoatCoreLog.warning("Live voice audio engine did not start: \(error.localizedDescription)")
                return
            }

            let decision = stateLock.withLock {
                downlinkGate.tryBeginEnqueue(byteCount: aligned.count)
            }
            guard case .schedule(let generation) = decision else { return }

            if hardwareMode == .liveHardware {
                do {
                    try graph.play(boxedBuffer.value) { [weak self] in
                        self?.markDownlinkBufferCompleted(generation: generation, byteCount: aligned.count)
                    }
                } catch {
                    loseGraphOnQueue(error)
                    return
                }
            } else {
                // Headless macOS test mode: buffer decoded and accounted in `downlinkGate` without
                // starting CoreAudio output hardware.
                _ = boxedBuffer.value
            }
            lostGraphs = 0
        }
        #endif
    }

    public func cutAssistantPlayback() async {
        await onEngineQueue { [self] in
            stateLock.withLock {
                _ = downlinkGate.flush()
            }
            #if canImport(AVFoundation)
            graph?.silence()
            #endif
        }
    }

    public func pauseForInterruption() async {
        await onEngineQueue { [self] in
            let shouldDeactivate = stateLock.withLock { () -> Bool in
                isActivated = false
                isPausedForInterruption = true
                isMuted = true
                _ = downlinkGate.flush()
                let activeSession = isAudioSessionActive
                isAudioSessionActive = false
                return activeSession
            }

            #if canImport(AVFoundation)
            graph?.pause()
            #endif

            if shouldDeactivate, hardwareMode == .liveHardware { Self.endAudioSession(of: sessionID) }
        }
    }

    public func recoverFromConfigurationChange() async throws {
        try await onEngineQueueThrowing { [self] in
            let snapshot = stateLock.withLock { () -> (Bool, Bool, Bool, Int) in
                (isActivated, isPausedForInterruption, isSpeakerEnabled, configuredDownlinkSampleRateHz)
            }
            guard snapshot.0, !snapshot.1 else { return }
            #if canImport(AVFoundation)
            guard needsEngine else { return }
            // Each new engine starts and then refuses the sound. The call ends with a reason instead of going on like that.
            guard lostGraphs < Self.maxLostGraphs else {
                throw LiveVoiceV2Error.transportUnavailable("The audio engine keeps refusing the sound.")
            }
            #endif

            stateLock.withLock { isPerformingSelfConfig = true }
            defer { stateLock.withLock { isPerformingSelfConfig = false } }

            #if canImport(AVFoundation)
            do {
                #if os(iOS)
                if hardwareMode == .liveHardware {
                    try configureAndActivateIOSAudioSessionOnQueue(speakerEnabled: snapshot.2, forEngine: true)
                }
                #endif
                try prepareAndStartAudioEngineOnQueue(sampleRateHz: snapshot.3)
            } catch {
                GoatCoreLog.warning("Live voice audio engine did not restart: \(error.localizedDescription)")
                throw error
            }
            installEngineConfigurationObserverOnQueue()
            #endif
        }
    }

    public func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async {
        _ = reason
        await onEngineQueue { [self] in
            teardownAllOnQueue(deactivateAudioSession: true)
        }
    }

    public func audioDiagnosticsSnapshot() async -> LiveVoiceAudioDiagnostics {
        await onEngineQueue { [self] in
            stateLock.withLock {
                #if canImport(AVFoundation)
                let running = graph?.isRunning ?? false
                let playing = graph?.isPlaying ?? false
                #else
                let running = false
                let playing = false
                #endif
                return LiveVoiceAudioDiagnostics(
                    isActivated: isActivated,
                    isAudioSessionActive: isAudioSessionActive,
                    isEngineRunning: running,
                    isPlayerPlaying: playing,
                    isVoiceProcessingEnabled: isVoiceProcessingEnabled,
                    configuredDownlinkSampleRateHz: configuredDownlinkSampleRateHz,
                    playbackGeneration: downlinkGate.generation,
                    pendingDownlinkBuffers: downlinkGate.pendingBuffers,
                    pendingDownlinkBytes: downlinkGate.pendingBytes,
                    scheduledDownlinkBuffers: downlinkGate.scheduledBuffers,
                    scheduledDownlinkBytes: downlinkGate.scheduledBytes,
                    completedDownlinkBuffers: downlinkGate.completedBuffers,
                    droppedBackpressureBuffers: downlinkGate.droppedBackpressureBuffers,
                    flushCount: downlinkGate.flushCount,
                    capturedUplinkBuffers: capturedUplinkBuffers,
                    capturedUplinkBytes: capturedUplinkBytes
                )
            }
        }
    }

    #if canImport(AVFoundation)
    /// Entry point invoked by `inputNode.installTap` on live hardware AND directly by unit tests
    /// to exercise real 48 kHz -> 16 kHz PCM16 resampling, RMS metering, mute suppression, and
    /// chunking end-to-end without contending with `engineQueue` or `stateLock` during resampling.
    public func processCapturedInputBuffer(_ buffer: AVAudioPCMBuffer) {
        let state = stateLock.withLock { () -> (Bool, Bool, (@Sendable (LiveVoiceAudioEvent) -> Void)?) in
            (isActivated && !isPausedForInterruption, isMuted, eventHandler)
        }
        guard state.0, let handler = state.2 else { return }

        if state.1 {
            handler(.inputLevel(0))
            return
        }

        let pcmData: Data? = uplinkConverterLock.withLock {
            LiveVoiceV2PcmAudioCodec.convertInputBufferToPcm16Data(
                buffer,
                targetSampleRateHz: LiveVoicePcmConstants.canonicalUplinkSampleRateHz,
                converterCache: &uplinkConverter
            )
        }
        guard let pcmData, !pcmData.isEmpty else { return }

        let level = LiveVoiceV2PcmAudioCodec.normalizedRmsLevel(pcm16Data: pcmData)
        handler(.inputLevel(level))

        let chunks = LiveVoiceV2PcmAudioCodec.splitUplinkChunks(
            pcmData,
            maxChunkBytes: LiveVoicePcmConstants.preferredUplinkChunkBytes
        )
        guard !chunks.isEmpty else { return }
        let totalBytes = chunks.reduce(0) { $0 + $1.count }
        stateLock.withLock {
            capturedUplinkBuffers += chunks.count
            capturedUplinkBytes += totalBytes
        }
        for chunk in chunks {
            handler(.capturedPcm16(chunk, sampleRateHz: LiveVoicePcmConstants.canonicalUplinkSampleRateHz))
        }
    }

    /// Simulates playback completion for a buffer in `.headlessEngine` tests.
    internal func simulateHeadlessPlaybackDrain(generation: UInt64, byteCount: Int) {
        markDownlinkBufferCompleted(generation: generation, byteCount: byteCount)
    }

    private func markDownlinkBufferCompleted(generation: UInt64, byteCount: Int) {
        stateLock.withLock {
            downlinkGate.markCompleted(generation: generation, byteCount: byteCount)
        }
    }

    private func prepareAndStartAudioEngineOnQueue(sampleRateHz: Int) throws {
        teardownEngineOnlyOnQueue()
        let safeRate = LiveVoiceV2PcmAudioCodec.sanitizedSampleRateHz(sampleRateHz)
        let graph = try LiveVoiceEngineGraph(
            sampleRateHz: safeRate, isLive: hardwareMode == .liveHardware, needsMicrophone: needsMicrophone, startEngine: startEngine
        ) { [weak self] buffer in self?.processCapturedInputBuffer(buffer) }
        self.graph = graph
        stateLock.withLock {
            configuredDownlinkSampleRateHz = safeRate
            isVoiceProcessingEnabled = graph.usesVoiceProcessing
        }
    }

    /// An engine that refused a change is not used again. The call hears that it needs a new one, as after a change by the system, and
    /// ends with a reason when that does not work either.
    private func loseGraphOnQueue(_ error: any Error) {
        GoatCoreLog.warning("Live voice gives up its audio engine: \(error.localizedDescription)")
        teardownEngineOnlyOnQueue()
        lostGraphs += 1
        let handler = stateLock.withLock { eventHandler }
        handler?(.engineConfigurationChanged)
    }

    private func teardownEngineOnlyOnQueue() {
        stateLock.withLock {
            _ = downlinkGate.flush()
            isVoiceProcessingEnabled = false
        }
        uplinkConverterLock.withLock {
            uplinkConverter = nil
        }
        graph?.tearDown()
        graph = nil
    }

    private func installEngineConfigurationObserverOnQueue() {
        let oldToken = stateLock.withLock { () -> (any NSObjectProtocol)? in
            let prev = engineConfigObserverToken
            engineConfigObserverToken = nil
            return prev
        }
        if let oldToken {
            NotificationCenter.default.removeObserver(oldToken)
        }
        guard let engine = graph?.engine else { return }
        let token = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange,
            object: engine,
            queue: nil
        ) { [weak self] _ in
            guard let self else { return }
            let handler = self.stateLock.withLock { () -> (@Sendable (LiveVoiceAudioEvent) -> Void)? in
                guard self.isActivated, !self.isPerformingSelfConfig else { return nil }
                return self.eventHandler
            }
            handler?(.engineConfigurationChanged)
        }
        stateLock.withLock {
            engineConfigObserverToken = token
        }
    }
    #endif

    private func teardownAllOnQueue(deactivateAudioSession: Bool) {
        let shouldDeactivate = stateLock.withLock { () -> Bool in
            isActivated = false
            isPausedForInterruption = false
            isMuted = true
            eventHandler = nil
            _ = downlinkGate.flush()
            let activeSession = isAudioSessionActive
            if deactivateAudioSession {
                isAudioSessionActive = false
            }
            return activeSession
        }

        removeObserversSync()

        #if canImport(AVFoundation)
        needsEngine = false
        teardownEngineOnlyOnQueue()
        #endif

        if deactivateAudioSession, shouldDeactivate, hardwareMode == .liveHardware { Self.endAudioSession(of: sessionID) }
    }

    private func removeObserversSync() {
        let (sessionTokens, engineToken) = stateLock.withLock { () -> ([any NSObjectProtocol], (any NSObjectProtocol)?) in
            let current = sessionObserverTokens
            let eng = engineConfigObserverToken
            sessionObserverTokens.removeAll()
            engineConfigObserverToken = nil
            return (current, eng)
        }
        for token in sessionTokens {
            NotificationCenter.default.removeObserver(token)
        }
        if let engineToken {
            NotificationCenter.default.removeObserver(engineToken)
        }
    }

    #if os(iOS) && canImport(AVFoundation)
    static func categoryOptions(speakerEnabled: Bool) -> AVAudioSession.CategoryOptions {
        speakerEnabled
            ? [.allowBluetoothHFP, .allowBluetoothA2DP, .defaultToSpeaker]
            : [.allowBluetoothHFP, .allowBluetoothA2DP]
    }

    private func configureAndActivateIOSAudioSessionOnQueue(speakerEnabled: Bool, forEngine: Bool) throws {
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .voiceChat, options: Self.categoryOptions(speakerEnabled: speakerEnabled))
        if forEngine {
            try? session.setPreferredSampleRate(Double(LiveVoicePcmConstants.canonicalUplinkSampleRateHz))
            try? session.setPreferredIOBufferDuration(0.02)
        }
        try Self.sessionOwner.take(sessionID) { try session.setActive(true) }
        stateLock.withLock { isAudioSessionActive = true }
        try? session.overrideOutputAudioPort(speakerEnabled ? .speaker : .none)
    }

    private func installIOSSessionObserversOnQueue() {
        let previousTokens = stateLock.withLock { () -> [any NSObjectProtocol] in
            let current = sessionObserverTokens
            sessionObserverTokens.removeAll()
            return current
        }
        for token in previousTokens {
            NotificationCenter.default.removeObserver(token)
        }
        let center = NotificationCenter.default
        let interruptionToken = center.addObserver(
            forName: AVAudioSession.interruptionNotification,
            object: AVAudioSession.sharedInstance(),
            queue: nil
        ) { [weak self] notification in
            guard let self,
                  let info = notification.userInfo,
                  let rawType = info[AVAudioSessionInterruptionTypeKey] as? UInt,
                  let type = AVAudioSession.InterruptionType(rawValue: rawType)
            else {
                return
            }
            let handler = self.stateLock.withLock { self.eventHandler }
            switch type {
            case .began:
                handler?(.interruptionBegan)
            case .ended:
                let rawOptions = info[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
                let options = AVAudioSession.InterruptionOptions(rawValue: rawOptions)
                handler?(.interruptionEnded(shouldResume: options.contains(.shouldResume)))
            @unknown default:
                break
            }
        }
        // Only handle `.oldDeviceUnavailable` here; hardware graph format/route rebuilds are
        // already driven by `.AVAudioEngineConfigurationChange` without self-reinforcing loops
        // from `.override` or `.categoryChange`.
        let routeToken = center.addObserver(
            forName: AVAudioSession.routeChangeNotification,
            object: AVAudioSession.sharedInstance(),
            queue: nil
        ) { [weak self] notification in
            guard let self,
                  let info = notification.userInfo,
                  let rawReason = info[AVAudioSessionRouteChangeReasonKey] as? UInt,
                  let reason = AVAudioSession.RouteChangeReason(rawValue: rawReason),
                  reason == .oldDeviceUnavailable
            else {
                return
            }
            let handler = self.stateLock.withLock { self.eventHandler }
            handler?(.routeChangedOldDeviceUnavailable)
        }
        stateLock.withLock {
            sessionObserverTokens = [interruptionToken, routeToken]
        }
    }
    #endif
}

/// Which call the app's one audio session belongs to. The session changes with the lock held, so the end of one call and the start of the
/// next cannot come between each other.
final class LiveVoiceSessionOwner: @unchecked Sendable {
    private let lock = NSLock()
    private var owner: UUID?

    func take(_ id: UUID, activate: () throws -> Void) rethrows {
        try lock.withLock {
            try activate()
            owner = id
        }
    }

    /// Runs `deactivate` only when `id` still has the session.
    func release(_ id: UUID, deactivate: () -> Void) {
        lock.withLock {
            guard owner == id else { return }
            owner = nil
            deactivate()
        }
    }
}

private struct UncheckedSendableBox<T>: @unchecked Sendable {
    let value: T
    init(_ value: T) { self.value = value }
}
