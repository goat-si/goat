import Foundation
#if canImport(AVFoundation)
import AVFoundation
#endif

/// Canonical PCM16 wire constants matching `crates/goat2-host-speech/src/speech/realtime/v2.rs`,
/// `v2/media.rs`, and `ws.rs`.
public enum LiveVoicePcmConstants {
    /// Host uplink expectation for `gemini_pcm`, `xai_pcm`, and `local_stt` (16 kHz mono Int16 LE).
    public static let canonicalUplinkSampleRateHz: Int = 16_000
    /// Host downlink default for `gemini_pcm` and `xai_pcm` (24 kHz mono Int16 LE).
    public static let defaultDownlinkSampleRateHz: Int = 24_000
    public static let minSupportedSampleRateHz: Int = 8_000
    public static let maxSupportedSampleRateHz: Int = 48_000
    /// 100 ms of 16 kHz mono PCM16 LE (1,600 samples = 3,200 bytes), well under 32 KiB wire cap.
    public static let preferredUplinkChunkBytes: Int = 3_200
    /// Hard wire cap matching `LIVE_V2_CLIENT_MAX_BYTES` (`LiveVoiceV2Wire.maxClientFrameBytes`).
    public static let maxWireFrameBytes: Int = LiveVoiceV2Wire.maxClientFrameBytes
    /// Max queued uplink chunks before newest-wins backpressure drops stale frames.
    public static let maxUplinkQueueChunks: Int = 32
    /// Downlink playback queue ceiling (~32 buffers / ~2 s @ 24 kHz mono PCM16 LE).
    public static let maxDownlinkPendingBuffers: Int = 32
    public static let maxDownlinkPendingBytes: Int = 96_000
}

/// Pure, cross-platform PCM16 little-endian mono codec, bounds sanitizer, RMS meter, and
/// `AVAudioPCMBuffer` converter shared by `AVFoundationLiveVoiceAudioManager` and tests.
public enum LiveVoiceV2PcmAudioCodec {
    /// Clamps any sample rate into the valid supported audio range (`8_000...48_000`).
    public static func sanitizedSampleRateHz(_ sampleRateHz: Int, fallback: Int = LiveVoicePcmConstants.defaultDownlinkSampleRateHz) -> Int {
        guard sampleRateHz >= LiveVoicePcmConstants.minSupportedSampleRateHz,
              sampleRateHz <= LiveVoicePcmConstants.maxSupportedSampleRateHz else {
            return fallback
        }
        return sampleRateHz
    }

    /// Ensures PCM16 byte alignment (even byte length >= 2). Drops a stray trailing byte if odd.
    public static func sanitizePcm16Data(_ data: Data) -> Data {
        let alignedCount = data.count & ~1
        guard alignedCount >= 2 else { return Data() }
        if alignedCount == data.count { return data }
        return data.prefix(alignedCount)
    }

    /// Splits PCM16 data into even-aligned non-empty chunks bounded strictly by `maxChunkBytes`
    /// and `LiveVoicePcmConstants.maxWireFrameBytes` (`32 KiB`).
    public static func splitUplinkChunks(
        _ data: Data,
        maxChunkBytes: Int = LiveVoicePcmConstants.preferredUplinkChunkBytes
    ) -> [Data] {
        let aligned = sanitizePcm16Data(data)
        guard !aligned.isEmpty else { return [] }
        let rawCap = min(max(2, maxChunkBytes), LiveVoicePcmConstants.maxWireFrameBytes)
        let cap = rawCap & ~1
        if aligned.count <= cap {
            return [aligned]
        }
        var chunks: [Data] = []
        chunks.reserveCapacity((aligned.count + cap - 1) / cap)
        var offset = aligned.startIndex
        while offset < aligned.endIndex {
            let remaining = aligned.distance(from: offset, to: aligned.endIndex)
            let take = min(cap, remaining) & ~1
            guard take >= 2 else { break }
            let next = aligned.index(offset, offsetBy: take)
            chunks.append(Data(aligned[offset..<next]))
            offset = next
        }
        return chunks
    }

    /// Computes a perceptual `0.0...1.0` metering level from signed 16-bit little-endian mono PCM.
    public static func normalizedRmsLevel(pcm16Data: Data) -> Double {
        let sampleCount = pcm16Data.count / 2
        guard sampleCount > 0 else { return 0 }
        var sumSquares: Double = 0
        pcm16Data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return }
            let bytes = base.assumingMemoryBound(to: UInt8.self)
            for i in 0..<sampleCount {
                let lo = UInt16(bytes[i * 2])
                let hi = UInt16(bytes[i * 2 + 1])
                let sample = Int16(bitPattern: lo | (hi << 8))
                let normalized = Double(sample) / 32_768.0
                sumSquares += normalized * normalized
            }
        }
        let rms = sqrt(sumSquares / Double(sampleCount))
        guard rms > 0, rms.isFinite else { return 0 }
        let decibels = 20.0 * log10(rms)
        return VoiceInputMetering.normalizeDecibels(decibels)
    }

    #if canImport(AVFoundation)
    /// Converts raw signed 16-bit little-endian mono PCM bytes into a non-interleaved Float32
    /// `AVAudioPCMBuffer` ready for `AVAudioPlayerNode` playback at `sampleRateHz`.
    public static func pcm16DataToFloat32Buffer(
        _ data: Data,
        sampleRateHz: Int
    ) -> AVAudioPCMBuffer? {
        let aligned = sanitizePcm16Data(data)
        let frameCount = aligned.count / 2
        guard frameCount > 0 else { return nil }
        let rate = Double(sanitizedSampleRateHz(sampleRateHz))
        guard let format = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: rate,
            channels: 1,
            interleaved: false
        ),
        let buffer = AVAudioPCMBuffer(
            pcmFormat: format,
            frameCapacity: AVAudioFrameCount(frameCount)
        ),
        let channelData = buffer.floatChannelData else {
            return nil
        }

        buffer.frameLength = AVAudioFrameCount(frameCount)
        let dst = channelData[0]
        aligned.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return }
            let bytes = base.assumingMemoryBound(to: UInt8.self)
            for i in 0..<frameCount {
                let lo = UInt16(bytes[i * 2])
                let hi = UInt16(bytes[i * 2 + 1])
                let sample = Int16(bitPattern: lo | (hi << 8))
                dst[i] = Float(sample) / 32_768.0
            }
        }
        return buffer
    }

    /// Converts an input `AVAudioPCMBuffer` (any hardware sample rate / channel layout) into
    /// canonical 16 kHz mono signed 16-bit little-endian PCM `Data`.
    public static func convertInputBufferToPcm16Data(
        _ inputBuffer: AVAudioPCMBuffer,
        targetSampleRateHz: Int = LiveVoicePcmConstants.canonicalUplinkSampleRateHz,
        converterCache: inout AVAudioConverter?
    ) -> Data? {
        let inputFrames = Int(inputBuffer.frameLength)
        guard inputFrames > 0, inputBuffer.format.sampleRate > 0, inputBuffer.format.channelCount > 0 else {
            return nil
        }
        let targetRate = Double(sanitizedSampleRateHz(targetSampleRateHz, fallback: LiveVoicePcmConstants.canonicalUplinkSampleRateHz))

        // Fast path when already 16 kHz mono Int16.
        if inputBuffer.format.commonFormat == .pcmFormatInt16,
           inputBuffer.format.channelCount == 1,
           abs(inputBuffer.format.sampleRate - targetRate) < 0.5,
           let int16Ptr = inputBuffer.int16ChannelData {
            return encodeInt16MonoToLittleEndianData(int16Ptr[0], count: inputFrames)
        }

        guard let targetFormat = AVAudioFormat(
            commonFormat: .pcmFormatInt16,
            sampleRate: targetRate,
            channels: 1,
            interleaved: true
        ) else {
            return nil
        }

        if converterCache == nil || !formatsEqual(converterCache?.inputFormat, inputBuffer.format) || !formatsEqual(converterCache?.outputFormat, targetFormat) {
            converterCache = AVAudioConverter(from: inputBuffer.format, to: targetFormat)
        }

        if let converter = converterCache {
            let ratio = targetRate / inputBuffer.format.sampleRate
            let estimatedFrames = max(1, Int(ceil(Double(inputFrames) * ratio)) + 16)
            guard let outputBuffer = AVAudioPCMBuffer(
                pcmFormat: targetFormat,
                frameCapacity: AVAudioFrameCount(estimatedFrames)
            ) else {
                return nil
            }
            var provided = false
            var conversionError: NSError?
            let status = converter.convert(to: outputBuffer, error: &conversionError) { _, outStatus in
                if provided {
                    outStatus.pointee = .noDataNow
                    return nil
                }
                provided = true
                outStatus.pointee = .haveData
                return inputBuffer
            }
            if conversionError == nil,
               status != .error,
               outputBuffer.frameLength > 0,
               let int16Data = outputBuffer.int16ChannelData {
                return encodeInt16MonoToLittleEndianData(int16Data[0], count: Int(outputBuffer.frameLength))
            }
        }

        return linearResampleFloat32Fallback(inputBuffer, targetRate: targetRate)
    }

    /// Deterministic linear resampling fallback supporting BOTH interleaved and non-interleaved
    /// multi-channel Float32 `AVAudioPCMBuffer`s without out-of-bounds channel pointer reads.
    public static func linearResampleFloat32Fallback(
        _ inputBuffer: AVAudioPCMBuffer,
        targetRate: Double
    ) -> Data? {
        let inputFrames = Int(inputBuffer.frameLength)
        guard inputFrames > 0,
              targetRate.isFinite,
              targetRate > 0,
              inputBuffer.format.sampleRate > 0,
              inputBuffer.format.channelCount > 0,
              inputBuffer.format.commonFormat == .pcmFormatFloat32,
              let floatChannels = inputBuffer.floatChannelData else {
            return nil
        }
        let channelCount = Int(inputBuffer.format.channelCount)
        let isInterleaved = inputBuffer.format.isInterleaved
        let ratio = targetRate / inputBuffer.format.sampleRate
        let outFrames = max(1, Int(floor(Double(inputFrames) * ratio)))
        var out = Data(capacity: outFrames * 2)
        for outIndex in 0..<outFrames {
            let srcPos = Double(outIndex) / ratio
            let idx0 = min(inputFrames - 1, Int(srcPos))
            let idx1 = min(inputFrames - 1, idx0 + 1)
            let frac = Float(srcPos - Double(idx0))
            var mixed: Float = 0
            if isInterleaved && channelCount > 1 {
                let base = floatChannels[0]
                for ch in 0..<channelCount {
                    let s0 = base[idx0 * channelCount + ch]
                    let s1 = base[idx1 * channelCount + ch]
                    mixed += s0 + (s1 - s0) * frac
                }
            } else {
                for ch in 0..<channelCount {
                    let s0 = floatChannels[ch][idx0]
                    let s1 = floatChannels[ch][idx1]
                    mixed += s0 + (s1 - s0) * frac
                }
            }
            mixed /= Float(max(1, channelCount))
            let clamped = max(-1.0 as Float, min(1.0 as Float, mixed))
            let scaled = clamped >= 1.0 ? Int16.max : Int16(clamping: Int(round(clamped * 32_768.0)))
            var le = scaled.littleEndian
            withUnsafeBytes(of: &le) { out.append(contentsOf: $0) }
        }
        return out
    }

    private static func encodeInt16MonoToLittleEndianData(_ ptr: UnsafePointer<Int16>, count: Int) -> Data {
        var data = Data(capacity: count * 2)
        for i in 0..<count {
            var le = ptr[i].littleEndian
            withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
        }
        return data
    }

    private static func formatsEqual(_ lhs: AVAudioFormat?, _ rhs: AVAudioFormat) -> Bool {
        guard let lhs else { return false }
        return lhs.commonFormat == rhs.commonFormat
            && lhs.channelCount == rhs.channelCount
            && lhs.isInterleaved == rhs.isInterleaved
            && abs(lhs.sampleRate - rhs.sampleRate) < 0.5
    }
    #endif
}

/// Thread-safe, strict-FIFO bounded uplink queue that evicts the oldest stale PCM chunk when full
/// and reports exact backpressure drop counts without blocking the CoreAudio tap thread.
public final class LiveVoiceUplinkQueue: @unchecked Sendable {
    private let lock = NSLock()
    private let capacity: Int
    private var buffer: [Data] = []
    private var isFinished = false
    private var waiter: CheckedContinuation<Data?, Never>?
    private var _droppedCount = 0

    public init(capacity: Int = LiveVoicePcmConstants.maxUplinkQueueChunks) {
        self.capacity = max(1, capacity)
    }

    public var droppedCount: Int {
        lock.withLock { _droppedCount }
    }

    /// Enqueues `chunk` in strict FIFO order. Returns `true` if an oldest chunk was evicted due to backpressure.
    @discardableResult
    public func enqueue(_ chunk: Data) -> Bool {
        guard !chunk.isEmpty else { return false }
        let (resumeWaiter, evicted) = lock.withLock { () -> (CheckedContinuation<Data?, Never>?, Bool) in
            guard !isFinished else { return (nil, false) }
            if let cont = waiter {
                waiter = nil
                return (cont, false)
            }
            var didEvict = false
            if buffer.count >= capacity {
                buffer.removeFirst()
                _droppedCount += 1
                didEvict = true
            }
            buffer.append(chunk)
            return (nil, didEvict)
        }
        resumeWaiter?.resume(returning: chunk)
        return evicted
    }

    public func next() async -> Data? {
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Data?, Never>) in
                let immediate: (ready: Bool, value: Data?) = lock.withLock {
                    if !buffer.isEmpty {
                        return (true, buffer.removeFirst())
                    }
                    if isFinished {
                        return (true, nil)
                    }
                    waiter = continuation
                    return (false, nil)
                }
                if immediate.ready {
                    continuation.resume(returning: immediate.value)
                }
            }
        } onCancel: {
            self.finish()
        }
    }

    public func finish() {
        let pending = lock.withLock { () -> CheckedContinuation<Data?, Never>? in
            isFinished = true
            buffer.removeAll()
            let cont = waiter
            waiter = nil
            return cont
        }
        pending?.resume(returning: nil)
    }
}

/// Snapshot of real-time Live Voice audio engine diagnostics for tests and observability.
public struct LiveVoiceAudioDiagnostics: Sendable, Equatable {
    public let isActivated: Bool
    public let isAudioSessionActive: Bool
    public let isEngineRunning: Bool
    public let isPlayerPlaying: Bool
    public let isVoiceProcessingEnabled: Bool
    public let configuredDownlinkSampleRateHz: Int
    public let playbackGeneration: UInt64
    public let pendingDownlinkBuffers: Int
    public let pendingDownlinkBytes: Int
    public let scheduledDownlinkBuffers: Int
    public let scheduledDownlinkBytes: Int
    public let completedDownlinkBuffers: Int
    public let droppedBackpressureBuffers: Int
    public let flushCount: Int
    public let capturedUplinkBuffers: Int
    public let capturedUplinkBytes: Int

    public init(
        isActivated: Bool = false,
        isAudioSessionActive: Bool = false,
        isEngineRunning: Bool = false,
        isPlayerPlaying: Bool = false,
        isVoiceProcessingEnabled: Bool = false,
        configuredDownlinkSampleRateHz: Int = LiveVoicePcmConstants.defaultDownlinkSampleRateHz,
        playbackGeneration: UInt64 = 0,
        pendingDownlinkBuffers: Int = 0,
        pendingDownlinkBytes: Int = 0,
        scheduledDownlinkBuffers: Int = 0,
        scheduledDownlinkBytes: Int = 0,
        completedDownlinkBuffers: Int = 0,
        droppedBackpressureBuffers: Int = 0,
        flushCount: Int = 0,
        capturedUplinkBuffers: Int = 0,
        capturedUplinkBytes: Int = 0
    ) {
        self.isActivated = isActivated
        self.isAudioSessionActive = isAudioSessionActive
        self.isEngineRunning = isEngineRunning
        self.isPlayerPlaying = isPlayerPlaying
        self.isVoiceProcessingEnabled = isVoiceProcessingEnabled
        self.configuredDownlinkSampleRateHz = configuredDownlinkSampleRateHz
        self.playbackGeneration = playbackGeneration
        self.pendingDownlinkBuffers = pendingDownlinkBuffers
        self.pendingDownlinkBytes = pendingDownlinkBytes
        self.scheduledDownlinkBuffers = scheduledDownlinkBuffers
        self.scheduledDownlinkBytes = scheduledDownlinkBytes
        self.completedDownlinkBuffers = completedDownlinkBuffers
        self.droppedBackpressureBuffers = droppedBackpressureBuffers
        self.flushCount = flushCount
        self.capturedUplinkBuffers = capturedUplinkBuffers
        self.capturedUplinkBytes = capturedUplinkBytes
    }

    public static let empty = LiveVoiceAudioDiagnostics()
}

/// Pure, generation-guarded backpressure & barge-in flush queue accounting for downlink PCM playback.
public struct LiveVoiceDownlinkBufferGate: Sendable, Equatable {
    public enum EnqueueDecision: Sendable, Equatable {
        case schedule(generation: UInt64)
        case dropBackpressure
    }

    public let maxPendingBuffers: Int
    public let maxPendingBytes: Int
    public private(set) var generation: UInt64 = 0
    public private(set) var pendingBuffers: Int = 0
    public private(set) var pendingBytes: Int = 0
    public private(set) var scheduledBuffers: Int = 0
    public private(set) var scheduledBytes: Int = 0
    public private(set) var completedBuffers: Int = 0
    public private(set) var droppedBackpressureBuffers: Int = 0
    public private(set) var flushCount: Int = 0

    public init(
        maxPendingBuffers: Int = LiveVoicePcmConstants.maxDownlinkPendingBuffers,
        maxPendingBytes: Int = LiveVoicePcmConstants.maxDownlinkPendingBytes
    ) {
        self.maxPendingBuffers = max(1, maxPendingBuffers)
        self.maxPendingBytes = max(2, maxPendingBytes)
    }

    public mutating func tryBeginEnqueue(byteCount: Int) -> EnqueueDecision {
        guard byteCount >= 2 else { return .dropBackpressure }
        if pendingBuffers >= maxPendingBuffers || (pendingBytes + byteCount) > maxPendingBytes {
            droppedBackpressureBuffers += 1
            return .dropBackpressure
        }
        pendingBuffers += 1
        pendingBytes += byteCount
        scheduledBuffers += 1
        scheduledBytes += byteCount
        return .schedule(generation: generation)
    }

    /// Reverts a scheduled entry if the underlying audio node could not accept it.
    public mutating func rollbackEnqueue(generation expectedGeneration: UInt64, byteCount: Int) {
        guard expectedGeneration == generation else { return }
        pendingBuffers = max(0, pendingBuffers - 1)
        pendingBytes = max(0, pendingBytes - byteCount)
        scheduledBuffers = max(0, scheduledBuffers - 1)
        scheduledBytes = max(0, scheduledBytes - byteCount)
    }

    public mutating func markCompleted(generation completedGeneration: UInt64, byteCount: Int) {
        guard completedGeneration == generation else { return }
        pendingBuffers = max(0, pendingBuffers - 1)
        pendingBytes = max(0, pendingBytes - byteCount)
        completedBuffers += 1
    }

    @discardableResult
    public mutating func flush() -> UInt64 {
        generation &+= 1
        pendingBuffers = 0
        pendingBytes = 0
        flushCount += 1
        return generation
    }
}

/// Thread-safe bridge from CoreAudio capture callbacks straight into a bounded FIFO `LiveVoiceUplinkQueue`.
internal final class LiveVoiceUplinkDispatchGate: @unchecked Sendable {
    private let lock = NSLock()
    private var isEnabled = false
    private var isMuted = false
    private var queue: LiveVoiceUplinkQueue?

    func setEnabled(_ enabled: Bool, queue: LiveVoiceUplinkQueue?) {
        lock.withLock {
            isEnabled = enabled
            self.queue = queue
        }
    }

    func setMuted(_ muted: Bool) {
        lock.withLock { isMuted = muted }
    }

    func enqueueCapturedPcm16(_ data: Data) {
        let activeQueue = lock.withLock { () -> LiveVoiceUplinkQueue? in
            guard isEnabled, !isMuted else { return nil }
            return queue
        }
        guard let activeQueue else { return }
        let chunks = LiveVoiceV2PcmAudioCodec.splitUplinkChunks(data)
        for chunk in chunks {
            activeQueue.enqueue(chunk)
        }
    }
}
