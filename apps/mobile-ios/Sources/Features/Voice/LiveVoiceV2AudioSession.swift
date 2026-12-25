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
    private let engineQueue = DispatchQueue(label: "si.goat.mobile.livevoice.audio.engine", qos: .userInitiated)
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
    private var audioEngine: AVAudioEngine?
    private var playerNode: AVAudioPlayerNode?
    private var uplinkConverter: AVAudioConverter?
    private var isInputTapInstalled = false
    /// The call runs on this engine. It stays true while a restart failed and there is none.
    private var needsEngine = false
    /// The call started with a microphone, so a restart without one is a failure.
    private var needsMicrophone = false
    private let startEngine: (@Sendable (AVAudioEngine) throws -> Void)?
    #endif

    /// `startEngine` replaces the start of the engine in tests. Nil starts it on live hardware only.
    public init(
        hardwareMode: LiveVoiceAudioHardwareMode = .platformDefault,
        maxPendingDownlinkBuffers: Int = LiveVoicePcmConstants.maxDownlinkPendingBuffers,
        maxPendingDownlinkBytes: Int = LiveVoicePcmConstants.maxDownlinkPendingBytes,
        startEngine: (@Sendable (AVAudioEngine) throws -> Void)? = nil
    ) {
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
        let engine = audioEngine
        let player = playerNode
        let tap = isInputTapInstalled
        if let player {
            player.stop()
            player.reset()
        }
        if let engine {
            if tap { engine.inputNode.removeTap(onBus: 0) }
            if engine.isRunning { engine.stop() }
            engine.reset()
        }
        #endif
        #if os(iOS) && canImport(AVFoundation)
        if isAudioSessionActive, hardwareMode == .liveHardware {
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
                    try prepareAndStartAudioEngineOnQueue(sampleRateHz: rate)
                    needsMicrophone = isInputTapInstalled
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
            guard canAccept, let engine = audioEngine, let player = playerNode else { return }

            let currentRate = stateLock.withLock { configuredDownlinkSampleRateHz }
            if currentRate != safeRate {
                guard reconfigurePlayerNodeFormatOnQueue(engine: engine, player: player, sampleRateHz: safeRate) else {
                    return
                }
            }

            if hardwareMode == .liveHardware {
                if !engine.isRunning {
                    do {
                        try engine.start()
                    } catch {
                        return
                    }
                }
                guard engine.isRunning else { return }
            }

            let decision = stateLock.withLock {
                downlinkGate.tryBeginEnqueue(byteCount: aligned.count)
            }
            guard case .schedule(let generation) = decision else { return }

            if hardwareMode == .liveHardware {
                guard engine.isRunning else {
                    stateLock.withLock {
                        downlinkGate.rollbackEnqueue(generation: generation, byteCount: aligned.count)
                    }
                    return
                }
                player.scheduleBuffer(boxedBuffer.value, completionCallbackType: .dataPlayedBack) { [weak self] _ in
                    self?.markDownlinkBufferCompleted(generation: generation, byteCount: aligned.count)
                }
                if !player.isPlaying {
                    player.play()
                }
            } else {
                // Headless macOS test mode: buffer decoded and accounted in `downlinkGate` without
                // starting CoreAudio output hardware.
                _ = boxedBuffer.value
            }
        }
        #endif
    }

    public func cutAssistantPlayback() async {
        await onEngineQueue { [self] in
            stateLock.withLock {
                _ = downlinkGate.flush()
            }
            #if canImport(AVFoundation)
            if let player = playerNode {
                player.stop()
                player.reset()
            }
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
            pauseEngineOnQueue()
            #endif

            #if os(iOS) && canImport(AVFoundation)
            if shouldDeactivate, hardwareMode == .liveHardware {
                let session = AVAudioSession.sharedInstance()
                try? session.overrideOutputAudioPort(.none)
                try? session.setActive(false, options: [.notifyOthersOnDeactivation])
            }
            #else
            _ = shouldDeactivate
            #endif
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
                let running = audioEngine?.isRunning ?? false
                let playing = playerNode?.isPlaying ?? false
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

        let engine = AVAudioEngine()
        let player = AVAudioPlayerNode()
        engine.attach(player)

        let safeRate = LiveVoiceV2PcmAudioCodec.sanitizedSampleRateHz(sampleRateHz)
        guard let playbackFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: Double(safeRate),
            channels: 1,
            interleaved: false
        ) else {
            throw LiveVoiceV2Error.transportUnavailable("Unsupported downlink audio format.")
        }

        var vpEnabled = false
        var tapInstalled = false

        if hardwareMode == .liveHardware {
            #if os(iOS)
            do {
                try engine.inputNode.setVoiceProcessingEnabled(true)
                vpEnabled = true
            } catch {
                vpEnabled = false
            }
            #endif

            engine.connect(player, to: engine.mainMixerNode, format: playbackFormat)

            let inputNode = engine.inputNode
            let inputFormat = inputNode.outputFormat(forBus: 0)
            if inputFormat.sampleRate > 0 && inputFormat.channelCount > 0 {
                let tapFrames = AVAudioFrameCount(max(512, min(4096, Int(inputFormat.sampleRate * 0.04))))
                inputNode.installTap(onBus: 0, bufferSize: tapFrames, format: inputFormat) { [weak self] buffer, _ in
                    self?.processCapturedInputBuffer(buffer)
                }
                tapInstalled = true
            } else if needsMicrophone {
                throw LiveVoiceV2Error.transportUnavailable("The microphone did not come back.")
            }
        } else {
            engine.connect(player, to: engine.mainMixerNode, format: playbackFormat)
        }
        do {
            if let startEngine { try startEngine(engine) } else if hardwareMode == .liveHardware { engine.prepare(); try engine.start() }
        } catch {
            if tapInstalled { engine.inputNode.removeTap(onBus: 0) }
            throw error
        }

        audioEngine = engine
        playerNode = player
        isInputTapInstalled = tapInstalled
        stateLock.withLock {
            configuredDownlinkSampleRateHz = safeRate
            isVoiceProcessingEnabled = vpEnabled
        }
    }

    private func reconfigurePlayerNodeFormatOnQueue(
        engine: AVAudioEngine,
        player: AVAudioPlayerNode,
        sampleRateHz: Int
    ) -> Bool {
        let safeRate = LiveVoiceV2PcmAudioCodec.sanitizedSampleRateHz(sampleRateHz)
        guard let targetFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: Double(safeRate),
            channels: 1,
            interleaved: false
        ) else {
            return false
        }

        // Flush gate before disconnecting so pre-switch completion callbacks are ignored.
        stateLock.withLock {
            _ = downlinkGate.flush()
        }
        player.stop()
        player.reset()
        engine.disconnectNodeOutput(player)
        engine.connect(player, to: engine.mainMixerNode, format: targetFormat)
        stateLock.withLock {
            configuredDownlinkSampleRateHz = safeRate
        }
        if hardwareMode == .liveHardware && !engine.isRunning {
            try? engine.start()
        }
        return true
    }

    private func pauseEngineOnQueue() {
        if let player = playerNode {
            player.stop()
            player.reset()
        }
        if let engine = audioEngine {
            if isInputTapInstalled {
                engine.inputNode.removeTap(onBus: 0)
                isInputTapInstalled = false
            }
            if engine.isRunning {
                engine.pause()
            }
        }
    }

    private func teardownEngineOnlyOnQueue() {
        stateLock.withLock {
            _ = downlinkGate.flush()
            isVoiceProcessingEnabled = false
        }
        uplinkConverterLock.withLock {
            uplinkConverter = nil
        }
        if let player = playerNode {
            player.stop()
            player.reset()
        }
        if let engine = audioEngine {
            if isInputTapInstalled {
                engine.inputNode.removeTap(onBus: 0)
            }
            if engine.isRunning {
                engine.stop()
            }
            engine.reset()
        }
        audioEngine = nil
        playerNode = nil
        isInputTapInstalled = false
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
        guard let engine = audioEngine else { return }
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

        #if os(iOS) && canImport(AVFoundation)
        if deactivateAudioSession, shouldDeactivate, hardwareMode == .liveHardware {
            let session = AVAudioSession.sharedInstance()
            try? session.overrideOutputAudioPort(.none)
            try? session.setActive(false, options: [.notifyOthersOnDeactivation])
        }
        #else
        _ = deactivateAudioSession
        _ = shouldDeactivate
        #endif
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
        try session.setActive(true)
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

private struct UncheckedSendableBox<T>: @unchecked Sendable {
    let value: T
    init(_ value: T) { self.value = value }
}
