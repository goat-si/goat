#if canImport(AVFoundation)
import AVFoundation
import Foundation
import GoatObjCExceptionGuard

/// The audio engine of one call: the player of the answers, and on live hardware the microphone.
///
/// AVFoundation answers a graph it cannot build with an Objective-C exception, for example while a headset changes the sample rate. Every
/// change of the graph therefore runs under a guard and throws instead. Only the engine queue may use it.
final class LiveVoiceEngineGraph {
    let engine = AVAudioEngine()
    private let player = AVAudioPlayerNode()
    private let isLive: Bool
    private(set) var hasMicrophone = false
    private(set) var usesVoiceProcessing = false

    var isRunning: Bool { engine.isRunning }
    var isPlaying: Bool { player.isPlaying }

    /// Builds the graph and starts it. `startEngine` replaces the start in tests. Without one only live hardware is started.
    init(
        sampleRateHz: Int, isLive: Bool, needsMicrophone: Bool, startEngine: ((AVAudioEngine) throws -> Void)?,
        onInput: @escaping @Sendable (AVAudioPCMBuffer) -> Void
    ) throws {
        self.isLive = isLive
        let format = try Self.playbackFormat(sampleRateHz: sampleRateHz)
        do {
            try Self.guarded { engine.attach(player) }
            if isLive { useVoiceProcessing() }
            try Self.guarded { engine.connect(player, to: engine.mainMixerNode, format: format) }
            if isLive { try openMicrophone(isNeeded: needsMicrophone, onInput: onInput) }
            if let startEngine {
                try Self.guarded { try startEngine(engine) }
            } else if isLive {
                try Self.guarded {
                    engine.prepare()
                    try engine.start()
                }
            }
        } catch {
            tearDown()
            throw error
        }
    }

    private func useVoiceProcessing() {
        #if os(iOS)
        do {
            try Self.guarded { try engine.inputNode.setVoiceProcessingEnabled(true) }
            usesVoiceProcessing = true
        } catch {
            GoatCoreLog.warning("Live voice runs without voice processing: \(error.localizedDescription)")
        }
        #endif
    }

    private func openMicrophone(isNeeded: Bool, onInput: @escaping @Sendable (AVAudioPCMBuffer) -> Void) throws {
        var frames: AVAudioFrameCount?
        try Self.guarded {
            let input = engine.inputNode
            let format = input.outputFormat(forBus: 0)
            frames = Self.tapFrames(of: format)
            guard let frames else { return }
            Self.installTap(on: input, frames: frames, format: format, onInput: onInput)
        }
        hasMicrophone = frames != nil
        if isNeeded, !hasMicrophone { throw LiveVoiceV2Error.transportUnavailable("The microphone did not come back.") }
    }

    /// Takes the place of a tap that is there. A second one on the same bus is an exception.
    static func installTap(
        on node: AVAudioNode, frames: AVAudioFrameCount, format: AVAudioFormat, onInput: @escaping @Sendable (AVAudioPCMBuffer) -> Void
    ) {
        node.removeTap(onBus: 0)
        node.installTap(onBus: 0, bufferSize: frames, format: format) { @Sendable buffer, _ in onInput(buffer) }
    }

    /// 40 ms of sound, or nil for a format that has none. A route that is changing reports such a format.
    static func tapFrames(of format: AVAudioFormat) -> AVAudioFrameCount? {
        guard format.commonFormat != .otherFormat, format.channelCount > 0 else { return nil }
        return tapFrames(sampleRate: format.sampleRate)
    }

    static func tapFrames(sampleRate: Double) -> AVAudioFrameCount? {
        guard sampleRate.isFinite, sampleRate > 0 else { return nil }
        return AVAudioFrameCount(min(4096, max(512, sampleRate * 0.04)))
    }

    private static func playbackFormat(sampleRateHz: Int) throws -> AVAudioFormat {
        guard let format = AVAudioFormat(
            commonFormat: .pcmFormatFloat32, sampleRate: Double(sampleRateHz), channels: 1, interleaved: false
        ) else { throw LiveVoiceV2Error.transportUnavailable("Unsupported downlink audio format.") }
        return format
    }

    // MARK: - While the call runs

    /// Starts live hardware that the system stopped.
    func resume() throws {
        guard isLive, !engine.isRunning else { return }
        try Self.guarded { try engine.start() }
        guard engine.isRunning else { throw LiveVoiceV2Error.transportUnavailable("The audio engine did not start.") }
    }

    /// Plays answers of another sample rate from now on. The engine rests while its player is connected again.
    func switchPlayback(toSampleRateHz sampleRateHz: Int) throws {
        let format = try Self.playbackFormat(sampleRateHz: sampleRateHz)
        try Self.guarded {
            player.stop()
            player.reset()
            if engine.isRunning { engine.pause() }
            engine.disconnectNodeOutput(player)
            engine.connect(player, to: engine.mainMixerNode, format: format)
        }
        try resume()
    }

    func play(_ buffer: AVAudioPCMBuffer, onPlayed: @escaping @Sendable () -> Void) throws {
        try Self.guarded {
            player.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { @Sendable _ in onPlayed() }
            if !player.isPlaying { player.play() }
        }
    }

    /// Stops the answer that plays and forgets what comes after it.
    func silence() {
        attempt {
            player.stop()
            player.reset()
        }
    }

    func pause() {
        silence()
        closeMicrophone()
        attempt { if engine.isRunning { engine.pause() } }
    }

    func tearDown() {
        silence()
        closeMicrophone()
        attempt {
            if engine.isRunning { engine.stop() }
            engine.reset()
        }
    }

    private func closeMicrophone() {
        guard hasMicrophone else { return }
        hasMicrophone = false
        attempt { engine.inputNode.removeTap(onBus: 0) }
    }

    // MARK: - Guard

    /// For the way down, where nothing is left to do about a failure but to write it to the log.
    private func attempt(_ work: () -> Void) {
        try? Self.guarded(work)
    }

    /// Runs `work` at once and throws what it throws, or an error for an Objective-C exception.
    static func guarded(_ work: () throws -> Void) throws {
        var failure: (any Error)?
        do {
            try GoatObjCExceptionGuard.perform {
                do { try work() } catch { failure = error }
            }
        } catch {
            GoatCoreLog.warning("Live voice audio engine refused a change: \(error.localizedDescription)")
            throw LiveVoiceV2Error.transportUnavailable("The audio engine refused the change.")
        }
        if let failure { throw failure }
    }
}
#endif
