import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Canonical PCM16 / transport statistics snapshot mirroring `FfiLiveVoiceTransportStats`.
public struct RustLiveVoiceV2TransportStats: Sendable, Equatable {
    public let sampleRateHz: Int, downlinkFramesReceived: Int, downlinkBytesReceived: Int, downlinkFramesDroppedCut: Int
    public let uplinkFramesSent: Int, uplinkBytesSent: Int, bargeInCount: Int
}

/// Canonical R-19D Live Voice v2 transport codec & session bridge delegating to Rust
/// `LiveVoiceV2TransportHandle`, `pen_validate_live_voice_pcm16`, and `pen_is_live_voice_v2_route`
/// when `GoatClientCore` is linked, with a strict parity fallback for macOS SwiftPM tests.
public final class RustLiveVoiceV2TransportBridge: @unchecked Sendable {
    public static let maxUplinkBatchBytes = 64 * 1024, maxDownlinkFrameBytes = 256 * 1024
    public let environmentID: String
    private let sessionBridge: RustLiveVoiceSessionBridge, lock = NSLock()
    private var sampleRateHzValue: Int, downlinkFramesReceived = 0, downlinkBytesReceived = 0, downlinkFramesDroppedCut = 0
    private var uplinkFramesSent = 0, uplinkBytesSent = 0, bargeInCount = 0
    #if canImport(GoatClientCore)
    private let standaloneTransportHandle: GoatClientCore.LiveVoiceV2TransportHandle?
    #endif

    public init(environmentID: String, sampleRateHz: Int = LiveVoicePcmConstants.defaultDownlinkSampleRateHz) {
        self.environmentID = environmentID
        let rate = min(48_000, max(8_000, sampleRateHz))
        self.sampleRateHzValue = rate
        self.sessionBridge = RustLiveVoiceSessionBridge(environmentID: environmentID)
        #if canImport(GoatClientCore)
        self.standaloneTransportHandle = try? GoatClientCore.LiveVoiceV2TransportHandle.newStandalone(environmentId: environmentID, sampleRateHz: Int32(rate))
        #endif
    }

    public static func isLiveVoiceV2Route(_ wsPath: String) -> Bool {
        #if canImport(GoatClientCore)
        return penIsLiveVoiceV2Route(wsPath: wsPath)
        #else
        guard !wsPath.contains("?"), !wsPath.contains("#"), !wsPath.contains("%"), wsPath.hasPrefix("/ws/speech/live/v2/") else { return false }
        let sid = String(wsPath.dropFirst("/ws/speech/live/v2/".count))
        return !sid.isEmpty && sid.utf8.count <= 128 && sid != "." && sid != ".."
            && sid.utf8.allSatisfy { ($0 >= 48 && $0 <= 57) || ($0 >= 65 && $0 <= 90) || ($0 >= 97 && $0 <= 122) || $0 == 95 || $0 == 46 || $0 == 45 }
        #endif
    }

    @discardableResult
    public static func validatePcm16Uplink(_ data: Data) throws -> Int32 {
        #if canImport(GoatClientCore)
        do { return try penValidateLiveVoicePcm16(data: data) } catch { throw LiveVoiceV2Error.invalidPayload(error.localizedDescription) }
        #else
        guard !data.isEmpty, data.count <= maxUplinkBatchBytes, data.count % 2 == 0 else {
            throw LiveVoiceV2Error.invalidPayload("PCM16 audio must be non-empty, even-byte, and <= 65536 bytes.")
        }
        return Int32(data.count / 2)
        #endif
    }

    public func updateDownlinkSampleRateHz(_ rate: Int) { lock.withLock { sampleRateHzValue = min(48_000, max(8_000, rate)) } }
    public func recordUplinkSent(byteCount: Int) { lock.withLock { uplinkFramesSent &+= 1; uplinkBytesSent &+= byteCount } }

    public func ingestDownlinkPcm16(_ pcm16: Data, isOutputCut: Bool) -> Data? {
        if isOutputCut { lock.withLock { downlinkFramesDroppedCut &+= 1 }; return nil }
        let sanitized = LiveVoiceV2PcmAudioCodec.sanitizePcm16Data(pcm16)
        guard !sanitized.isEmpty, sanitized.count <= Self.maxDownlinkFrameBytes else { return nil }
        lock.withLock { downlinkFramesReceived &+= 1; downlinkBytesReceived &+= sanitized.count }
        return sanitized
    }

    public func beginConnect(targetRef: String, voice: String? = nil, model: String? = nil) { try? sessionBridge.beginConnect(targetRef: targetRef, provider: nil, voice: voice, model: model) }
    public func applySessionStarted(_ started: LiveVoiceV2Started) { try? sessionBridge.applySessionStarted(started); try? sessionBridge.markMediaConnected() }
    public func ingestServerFrame(rawJSON: String, nowMs: Int64) { _ = sessionBridge.ingestServerFrame(rawJSON: rawJSON, nowMs: nowMs) }

    public func triggerBargeIn(reason: String?) {
        lock.withLock { bargeInCount &+= 1 }
        _ = sessionBridge.triggerBargeIn(reason: reason)
        #if canImport(GoatClientCore)
        _ = try? standaloneTransportHandle?.triggerBargeIn(reason: reason)
        #endif
    }

    public func setMuted(_ muted: Bool) {
        _ = sessionBridge.setMuted(muted)
        #if canImport(GoatClientCore)
        _ = try? standaloneTransportHandle?.setMuted(muted: muted)
        #endif
    }

    public func endSession(reason: String?) {
        _ = (reason == "background") ? sessionBridge.onAppBackgrounded() : sessionBridge.endSession(reason: reason)
        #if canImport(GoatClientCore)
        if reason == "background" { _ = try? standaloneTransportHandle?.onAppBackgrounded() } else { _ = try? standaloneTransportHandle?.endSession(reason: reason) }
        #endif
    }

    public func stats() -> RustLiveVoiceV2TransportStats {
        lock.withLock {
            RustLiveVoiceV2TransportStats(
                sampleRateHz: sampleRateHzValue, downlinkFramesReceived: downlinkFramesReceived, downlinkBytesReceived: downlinkBytesReceived,
                downlinkFramesDroppedCut: downlinkFramesDroppedCut, uplinkFramesSent: uplinkFramesSent, uplinkBytesSent: uplinkBytesSent, bargeInCount: bargeInCount
            )
        }
    }
}

#if canImport(GoatClientCore)
/// Shared atomic open/close lifecycle gate for Pen Live Voice WebSocket channels.
private final class PenLiveVoiceChannelGate<Resource>: @unchecked Sendable {
    private let lock = NSLock()
    private var transport: PenTransportManager?, resource: Resource?
    private var isOpen = false, closed = false, openFailure: (any Error)?, openContinuation: CheckedContinuation<Void, any Error>?
    let stream: AsyncStream<LiveVoiceSocketEvent>, continuation: AsyncStream<LiveVoiceSocketEvent>.Continuation

    init(transport: PenTransportManager, resource: Resource) {
        self.transport = transport; self.resource = resource
        var cont: AsyncStream<LiveVoiceSocketEvent>.Continuation!
        self.stream = AsyncStream { cont = $0 }; self.continuation = cont
    }

    var activeTransport: PenTransportManager? { lock.withLock { closed ? nil : transport } }
    var activeResource: Resource? { lock.withLock { closed ? nil : resource } }

    func waitUntilOpen(onCancel: @escaping @Sendable () -> Void) async throws {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (cont: CheckedContinuation<Void, any Error>) in
                let imm: Result<Void, any Error>? = lock.withLock {
                    if isOpen { return .success(()) }
                    if closed { return .failure(openFailure ?? LiveVoiceV2Error.transportUnavailable("Live Voice stream closed before opening.")) }
                    openContinuation = cont; return nil
                }
                if let imm { cont.resume(with: imm) }
            }
        } onCancel: { onCancel() }
    }

    func markOpened() {
        lock.withLock { () -> CheckedContinuation<Void, any Error>? in guard !closed else { return nil }; isOpen = true; defer { openContinuation = nil }; return openContinuation }?.resume(returning: ())
        continuation.yield(.opened)
    }

    func detach(error: any Error) -> (Bool, PenTransportManager?, Resource?) {
        let (ok, cont, mgr, res) = lock.withLock { () -> (Bool, CheckedContinuation<Void, any Error>?, PenTransportManager?, Resource?) in
            guard !closed else { return (false, nil, nil, nil) }
            closed = true; openFailure = error
            defer { openContinuation = nil; transport = nil; resource = nil }
            return (true, openContinuation, transport, resource)
        }
        cont?.resume(throwing: error)
        return (ok, mgr, res)
    }
}

/// Dedicated Pen 2 WebSocket channel for `/ws/speech/live/v2/{session_id}` backed by
/// `PenTransportManager.sendLiveVoiceControl` / `sendLiveVoicePcm16` (`R-19D`).
internal final class PenLiveVoiceSocketChannel: LiveVoiceSocketChannel, PenSocketListener, @unchecked Sendable {
    private let socketID: String, gate: PenLiveVoiceChannelGate<Void>
    var events: AsyncStream<LiveVoiceSocketEvent> { gate.stream }

    init(transport: PenTransportManager, socketID: String) { self.socketID = socketID; self.gate = PenLiveVoiceChannelGate(transport: transport, resource: ()) }
    func waitUntilOpen() async throws { try await gate.waitUntilOpen { Task { await self.close(reason: "open_cancelled") } } }
    func onOpen(socketId: String, generation: UInt64, path: PenPathKind) throws { gate.markOpened() }
    func onTextFrame(socketId: String, generation: UInt64, text: String) throws { gate.continuation.yield(.text(text)) }
    func onBinaryFrame(socketId: String, generation: UInt64, data: Data) throws { gate.continuation.yield(.binary(data)) }

    func onClose(event: PenCloseEvent) throws {
        let err = LiveVoiceV2Error.transportUnavailable(event.reason.isEmpty ? "Live Voice stream closed (\(event.code))." : event.reason)
        let (ok, mgr, _) = gate.detach(error: err)
        if ok { gate.continuation.yield(.closed(code: event.code, reason: event.reason)); gate.continuation.finish() }
        if let mgr { DispatchQueue.global(qos: .utility).async { mgr.shutdown() } }
    }

    func sendText(_ text: String) async throws {
        guard let mgr = gate.activeTransport else { throw LiveVoiceV2Error.transportUnavailable("Live Voice stream is closed.") }
        try mgr.sendLiveVoiceControl(socketId: socketID, controlJson: text)
    }
    func sendBinary(_ data: Data) async throws {
        guard let mgr = gate.activeTransport else { throw LiveVoiceV2Error.transportUnavailable("Live Voice stream is closed.") }
        _ = try mgr.sendLiveVoicePcm16(socketId: socketID, pcm16: data)
    }
    func close(reason: String) async {
        let (ok, mgr, _) = gate.detach(error: LiveVoiceV2Error.transportUnavailable("Live Voice stream closed (\(reason))."))
        guard ok else { return }
        if let mgr { _ = try? mgr.closeSocket(socketId: socketID, code: 1000, reason: reason); DispatchQueue.global(qos: .utility).async { mgr.shutdown() } }
        gate.continuation.finish()
    }
}

/// Full Rust-owned `/ws/speech/live/v2/{session_id}` channel backed by `LiveVoiceV2TransportHandle` + `LiveVoiceV2TransportListener` (`R-19D`).
internal final class PenLiveVoiceV2TransportChannel: LiveVoiceSocketChannel, LiveVoiceV2TransportListener, @unchecked Sendable {
    private let gate: PenLiveVoiceChannelGate<LiveVoiceV2TransportHandle>
    var events: AsyncStream<LiveVoiceSocketEvent> { gate.stream }

    init(transport: PenTransportManager, environmentID: String, sampleRateHz: Int32) throws {
        let handle = try LiveVoiceV2TransportHandle(transport: transport, environmentId: environmentID, sampleRateHz: sampleRateHz)
        self.gate = PenLiveVoiceChannelGate(transport: transport, resource: handle)
    }

    func open(options: PenOpenOptions, targetRef: String, startedJSON: String) async throws {
        guard let h = gate.activeResource else { throw LiveVoiceV2Error.transportUnavailable("Live Voice stream is closed.") }
        _ = try h.openSession(options: options, targetRef: targetRef, startedJson: startedJSON, listener: self)
        try await gate.waitUntilOpen { Task { await self.close(reason: "open_cancelled") } }
    }

    func onOpen(path: PenPathKind) throws { gate.markOpened() }
    func onAudioDownlink(chunk: FfiLiveVoiceAudioChunk) throws { gate.continuation.yield(.binary(chunk.pcm16)) }
    func onEvent(envelope: FfiLiveVoiceEnvelope) throws { gate.continuation.yield(.text(envelope.payloadJson)) }
    func onBargeInCut(outputGeneration: String?) throws { _ = outputGeneration }
    func onClose(event: FfiLiveVoiceTransportClose) throws {
        let err = LiveVoiceV2Error.transportUnavailable(event.reason.isEmpty ? "Live Voice stream closed (\(event.code))." : event.reason)
        let (ok, mgr, _) = gate.detach(error: err)
        if ok { gate.continuation.yield(.closed(code: UInt16(clamping: max(0, event.code)), reason: event.reason)); gate.continuation.finish() }
        if let mgr { DispatchQueue.global(qos: .utility).async { mgr.shutdown() } }
    }
    func sendText(_ text: String) async throws {
        guard let h = gate.activeResource else { throw LiveVoiceV2Error.transportUnavailable("Live Voice stream is closed.") }
        try h.sendControlJson(controlJson: text)
    }
    func sendBinary(_ data: Data) async throws {
        guard let h = gate.activeResource else { throw LiveVoiceV2Error.transportUnavailable("Live Voice stream is closed.") }
        _ = try h.sendPcm16Uplink(pcm16: data)
    }
    func close(reason: String) async {
        let (ok, mgr, h) = gate.detach(error: LiveVoiceV2Error.transportUnavailable("Live Voice stream closed (\(reason))."))
        guard ok else { return }
        _ = try? h?.endSession(reason: reason)
        if let mgr { DispatchQueue.global(qos: .utility).async { mgr.shutdown() } }
        gate.continuation.finish()
    }
}
#endif
