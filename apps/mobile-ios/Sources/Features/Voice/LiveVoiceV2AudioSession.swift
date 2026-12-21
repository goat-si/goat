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
    func setMuted(_ muted: Bool) async
    func setSpeakerEnabled(_ enabled: Bool) async
    func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async
    func cutAssistantPlayback() async
    /// Suspends active audio capture/playback on a system interruption while preserving
    /// interruption observers so a later `.interruptionEnded` event can still be delivered.
    func pauseForInterruption() async
    func recoverFromConfigurationChange() async
    func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async
    func audioDiagnosticsSnapshot() async -> LiveVoiceAudioDiagnostics
}

public extension LiveVoiceAudioSessionManaging {
    func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async {}
    func recoverFromConfigurationChange() async {}
    func audioDiagnosticsSnapshot() async -> LiveVoiceAudioDiagnostics { .empty }
}

/// Production iOS full-duplex audio session manager built on `AVAudioSession` (`.playAndRecord` +
/// `.voiceChat`), `AVAudioEngine`, `AVAudioPlayerNode`, hardware Voice Processing IO (AEC where
/// available), 16 kHz mono PCM16 uplink `inputNode` tap capture, bounded downlink PCM16 playback
/// with instant barge-in flush, interruption/route/configuration-change recovery, and idempotent
/// teardown.
public final class AVFoundationLiveVoiceAudioManager: LiveVoiceAudioSessionManaging, @unchecked Sendable {
    private let lock = NSLock()
    private let hardwareMode: LiveVoiceAudioHardwareMode
    private var isActivated = false
    private var isPausedForInterruption = false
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

    #if canImport(AVFoundation)
    private var audioEngine: AVAudioEngine?
    private var playerNode: AVAudioPlayerNode?
    private var uplinkConverter: AVAudioConverter?
    private var isInputTapInstalled = false
    private var isPlayerGraphConnected = false
    #endif

    public init(
        hardwareMode: LiveVoiceAudioHardwareMode = .platformDefault,
        maxPendingDownlinkBuffers: Int = LiveVoicePcmConstants.maxDownlinkPendingBuffers,
        maxPendingDownlinkBytes: Int = LiveVoicePcmConstants.maxDownlinkPendingBytes
    ) {
        self.hardwareMode = hardwareMode
        self.downlinkGate = LiveVoiceDownlinkBufferGate(
            maxPendingBuffers: maxPendingDownlinkBuffers,
            maxPendingBytes: maxPendingDownlinkBytes
        )
    }

    deinit {
        teardownEngineAndObserversSync(deactivateAudioSession: true)
    }

    public func activateFullDuplex(
        speakerEnabled: Bool,
        onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void
    ) async throws {
        lock.withLock {
            isSpeakerEnabled = speakerEnabled
            isMuted = false
            isPausedForInterruption = false
            eventHandler = onEvent
        }

        do {
            #if os(iOS) && canImport(AVFoundation)
            if hardwareMode == .liveHardware {
                try configureAndActivateIOSAudioSession(speakerEnabled: speakerEnabled)
            }
            #endif

            #if canImport(AVFoundation)
            try prepareAndStartAudioEngine(sampleRateHz: configuredDownlinkSampleRateHz)
            installEngineConfigurationObserver()
            #endif

            #if os(iOS) && canImport(AVFoundation)
            if hardwareMode == .liveHardware {
                installIOSSessionObservers()
            }
            #endif

            lock.withLock {
                isActivated = true
                isPausedForInterruption = false
            }
        } catch {
            teardownEngineAndObserversSync(deactivateAudioSession: true)
            throw error
        }
    }

    public func setMuted(_ muted: Bool) async {
        let handler = lock.withLock { () -> (@Sendable (LiveVoiceAudioEvent) -> Void)? in
            isMuted = muted
            return eventHandler
        }
        if muted {
            handler?(.inputLevel(0))
        }
    }

    public func setSpeakerEnabled(_ enabled: Bool) async {
        lock.withLock {
            isSpeakerEnabled = enabled
        }
        #if os(iOS) && canImport(AVFoundation)
        if hardwareMode == .liveHardware {
            let session = AVAudioSession.sharedInstance()
            try? session.overrideOutputAudioPort(enabled ? .speaker : .none)
        }
        #endif
    }

    public func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async {
        let aligned = LiveVoiceV2PcmAudioCodec.sanitizePcm16Data(data)
        guard !aligned.isEmpty else { return }
        let safeRate = LiveVoiceV2PcmAudioCodec.sanitizedSampleRateHz(sampleRateHz)

        #if canImport(AVFoundation)
        guard let buffer = LiveVoiceV2PcmAudioCodec.pcm16DataToFloat32Buffer(aligned, sampleRateHz: safeRate) else {
            return
        }

        let decision = lock.withLock { () -> (LiveVoiceDownlinkBufferGate.EnqueueDecision, Bool, Int) in
            guard isActivated, !isPausedForInterruption else {
                return (.dropBackpressure, false, configuredDownlinkSampleRateHz)
            }
            let d = downlinkGate.tryBeginEnqueue(byteCount: aligned.count)
            return (d, true, configuredDownlinkSampleRateHz)
        }

        guard decision.1, case .schedule(let generation) = decision.0 else {
            return
        }

        if decision.2 != safeRate {
            reconfigurePlayerNodeFormatSync(sampleRateHz: safeRate)
        }

        let player: AVAudioPlayerNode? = lock.withLock {
            guard isActivated, !isPausedForInterruption, downlinkGate.generation == generation else {
                return nil
            }
            return playerNode
        }
        guard let player else {
            lock.withLock {
                downlinkGate.rollbackEnqueue(generation: generation, byteCount: aligned.count)
            }
            return
        }

        if hardwareMode == .liveHardware {
            if let engine = lock.withLock({ audioEngine }), !engine.isRunning {
                try? engine.start()
            }
            player.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { [weak self] _ in
                self?.markDownlinkBufferCompleted(generation: generation, byteCount: aligned.count)
            }
            if !player.isPlaying {
                player.play()
            }
        } else {
            // In headlessEngine mode (macOS SwiftPM tests), the real AVAudioPCMBuffer was decoded
            // and accounted in `downlinkGate`; avoid calling `player.play()` on an unstarted CoreAudio graph.
            _ = buffer
        }
        #endif
    }

    public func cutAssistantPlayback() async {
        #if canImport(AVFoundation)
        let player = lock.withLock { () -> AVAudioPlayerNode? in
            _ = downlinkGate.flush()
            return playerNode
        }
        if let player {
            player.stop()
            player.reset()
        }
        #else
        lock.withLock { _ = downlinkGate.flush() }
        #endif
    }

    public func pauseForInterruption() async {
        let shouldDeactivate = lock.withLock { () -> Bool in
            let wasActive = isActivated
            isActivated = false
            isPausedForInterruption = true
            isMuted = true
            _ = downlinkGate.flush()
            return wasActive
        }

        #if canImport(AVFoundation)
        pauseEngineSync()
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

    public func recoverFromConfigurationChange() async {
        let snapshot = lock.withLock { () -> (Bool, Bool, Bool, Int) in
            (isActivated, isPausedForInterruption, isSpeakerEnabled, configuredDownlinkSampleRateHz)
        }
        guard snapshot.0, !snapshot.1 else { return }

        #if os(iOS) && canImport(AVFoundation)
        if hardwareMode == .liveHardware {
            try? configureAndActivateIOSAudioSession(speakerEnabled: snapshot.2)
        }
        #endif

        #if canImport(AVFoundation)
        if hardwareMode == .liveHardware {
            teardownEngineOnlySync()
            if (try? prepareAndStartAudioEngine(sampleRateHz: snapshot.3)) != nil {
                installEngineConfigurationObserver()
            }
        }
        #endif
    }

    public func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async {
        _ = reason
        teardownEngineAndObserversSync(deactivateAudioSession: true)
    }

    public func audioDiagnosticsSnapshot() async -> LiveVoiceAudioDiagnostics {
        lock.withLock {
            #if canImport(AVFoundation)
            let running = audioEngine?.isRunning ?? false
            let playing = playerNode?.isPlaying ?? false
            #else
            let running = false
            let playing = false
            #endif
            return LiveVoiceAudioDiagnostics(
                isActivated: isActivated,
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

    #if canImport(AVFoundation)
    /// Entry point invoked by `inputNode.installTap` on live hardware AND directly by unit tests
    /// to exercise real 48 kHz -> 16 kHz PCM16 resampling, RMS metering, mute suppression, and
    /// chunking end-to-end.
    public func processCapturedInputBuffer(_ buffer: AVAudioPCMBuffer) {
        let state = lock.withLock { () -> (Bool, Bool, (@Sendable (LiveVoiceAudioEvent) -> Void)?) in
            (isActivated && !isPausedForInterruption, isMuted, eventHandler)
        }
        guard state.0, let handler = state.2 else { return }

        if state.1 {
            handler(.inputLevel(0))
            return
        }

        let pcmData: Data? = lock.withLock {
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
        lock.withLock {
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
        lock.withLock {
            downlinkGate.markCompleted(generation: generation, byteCount: byteCount)
        }
    }

    private func prepareAndStartAudioEngine(sampleRateHz: Int) throws {
        teardownEngineOnlySync()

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
                // ~40 ms tap window at hardware sample rate (e.g. 1920 frames @ 48 kHz).
                let tapFrames = AVAudioFrameCount(max(512, min(4096, Int(inputFormat.sampleRate * 0.04))))
                inputNode.installTap(onBus: 0, bufferSize: tapFrames, format: inputFormat) { [weak self] buffer, _ in
                    self?.processCapturedInputBuffer(buffer)
                }
                tapInstalled = true
            }

            engine.prepare()
            try engine.start()
        } else {
            engine.connect(player, to: engine.mainMixerNode, format: playbackFormat)
        }

        lock.withLock {
            audioEngine = engine
            playerNode = player
            configuredDownlinkSampleRateHz = safeRate
            isVoiceProcessingEnabled = vpEnabled
            isInputTapInstalled = tapInstalled
            isPlayerGraphConnected = true
        }
    }

    private func reconfigurePlayerNodeFormatSync(sampleRateHz: Int) {
        let safeRate = LiveVoiceV2PcmAudioCodec.sanitizedSampleRateHz(sampleRateHz)
        guard let targetFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: Double(safeRate),
            channels: 1,
            interleaved: false
        ) else {
            return
        }

        let pair = lock.withLock { () -> (AVAudioEngine?, AVAudioPlayerNode?) in
            guard configuredDownlinkSampleRateHz != safeRate else { return (nil, nil) }
            configuredDownlinkSampleRateHz = safeRate
            return (audioEngine, playerNode)
        }
        guard let engine = pair.0, let player = pair.1 else { return }

        player.stop()
        player.reset()
        engine.disconnectNodeOutput(player)
        engine.connect(player, to: engine.mainMixerNode, format: targetFormat)
        if hardwareMode == .liveHardware && !engine.isRunning {
            try? engine.start()
        }
    }

    private func pauseEngineSync() {
        let resources = lock.withLock { () -> (AVAudioEngine?, AVAudioPlayerNode?, Bool) in
            let tap = isInputTapInstalled
            isInputTapInstalled = false
            return (audioEngine, playerNode, tap)
        }
        if let player = resources.1 {
            player.stop()
            player.reset()
        }
        if let engine = resources.0 {
            if resources.2 {
                engine.inputNode.removeTap(onBus: 0)
            }
            if engine.isRunning {
                engine.pause()
            }
        }
    }

    private func teardownEngineOnlySync() {
        let resources = lock.withLock { () -> (AVAudioEngine?, AVAudioPlayerNode?, Bool) in
            let e = audioEngine
            let p = playerNode
            let tap = isInputTapInstalled
            audioEngine = nil
            playerNode = nil
            uplinkConverter = nil
            isInputTapInstalled = false
            isPlayerGraphConnected = false
            isVoiceProcessingEnabled = false
            return (e, p, tap)
        }
        if let player = resources.1 {
            player.stop()
            player.reset()
        }
        if let engine = resources.0 {
            if resources.2 {
                engine.inputNode.removeTap(onBus: 0)
            }
            if engine.isRunning {
                engine.stop()
            }
            engine.reset()
        }
    }

    private func installEngineConfigurationObserver() {
        let oldToken = lock.withLock { () -> (any NSObjectProtocol)? in
            let prev = engineConfigObserverToken
            engineConfigObserverToken = nil
            return prev
        }
        if let oldToken {
            NotificationCenter.default.removeObserver(oldToken)
        }
        guard let engine = lock.withLock({ audioEngine }) else { return }
        let token = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange,
            object: engine,
            queue: nil
        ) { [weak self] _ in
            guard let self else { return }
            let handler = self.lock.withLock { self.isActivated ? self.eventHandler : nil }
            handler?(.engineConfigurationChanged)
        }
        lock.withLock {
            engineConfigObserverToken = token
        }
    }
    #endif

    private func teardownEngineAndObserversSync(deactivateAudioSession: Bool) {
        let shouldDeactivate = lock.withLock { () -> Bool in
            let wasActive = isActivated || isPausedForInterruption
            isActivated = false
            isPausedForInterruption = false
            isMuted = true
            eventHandler = nil
            _ = downlinkGate.flush()
            return wasActive
        }

        removeObserversSync()

        #if canImport(AVFoundation)
        teardownEngineOnlySync()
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
        let (sessionTokens, engineToken) = lock.withLock { () -> ([any NSObjectProtocol], (any NSObjectProtocol)?) in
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
    private func configureAndActivateIOSAudioSession(speakerEnabled: Bool) throws {
        let session = AVAudioSession.sharedInstance()
        var options: AVAudioSession.CategoryOptions = [.allowBluetoothHFP, .allowBluetoothA2DP]
        if speakerEnabled {
            options.insert(.defaultToSpeaker)
        }
        try session.setCategory(.playAndRecord, mode: .voiceChat, options: options)
        try? session.setPreferredSampleRate(Double(LiveVoicePcmConstants.canonicalUplinkSampleRateHz))
        try? session.setPreferredIOBufferDuration(0.02)
        try session.setActive(true)
        try? session.overrideOutputAudioPort(speakerEnabled ? .speaker : .none)
    }

    private func installIOSSessionObservers() {
        let previousTokens = lock.withLock { () -> [any NSObjectProtocol] in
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
            let handler = self.lock.withLock { self.eventHandler }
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
        let routeToken = center.addObserver(
            forName: AVAudioSession.routeChangeNotification,
            object: AVAudioSession.sharedInstance(),
            queue: nil
        ) { [weak self] notification in
            guard let self,
                  let info = notification.userInfo,
                  let rawReason = info[AVAudioSessionRouteChangeReasonKey] as? UInt,
                  let reason = AVAudioSession.RouteChangeReason(rawValue: rawReason)
            else {
                return
            }
            let handler = self.lock.withLock { self.eventHandler }
            switch reason {
            case .oldDeviceUnavailable:
                handler?(.routeChangedOldDeviceUnavailable)
            case .newDeviceAvailable, .categoryChange, .override:
                handler?(.engineConfigurationChanged)
            default:
                break
            }
        }
        lock.withLock {
            sessionObserverTokens = [interruptionToken, routeToken]
        }
    }
    #endif
}
