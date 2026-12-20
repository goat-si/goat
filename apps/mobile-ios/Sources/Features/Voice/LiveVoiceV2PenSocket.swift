import Foundation
#if canImport(GoatClientCore)
import GoatClientCore

/// Dedicated Pen 2 WebSocket channel for `/ws/speech/live/v2/{session_id}` backed by
/// `GoatClientCore.PenTransportManager`.
///
/// Lifecycle guarantees:
/// - `waitUntilOpen()` suspends until `onOpen` fires (or throws if the socket closes early or is
///   cancelled), preventing `SocketNotOpen` races against `SlotPhase::Pending`.
/// - On `onClose` or `close(reason:)`, detaches `transport` atomically and dispatches
///   `manager.shutdown()` off-thread to break any listener/slot retain cycle and avoid leaking the
///   internal Tokio runtime.
internal final class PenLiveVoiceSocketChannel: LiveVoiceSocketChannel, PenSocketListener, @unchecked Sendable {
    private let socketID: String
    private let lock = NSLock()
    private var transport: PenTransportManager?
    private var isOpen = false
    private var closed = false
    private var openFailure: (any Error)?
    private var openContinuation: CheckedContinuation<Void, any Error>?
    private let streamPair: (stream: AsyncStream<LiveVoiceSocketEvent>, continuation: AsyncStream<LiveVoiceSocketEvent>.Continuation)

    var events: AsyncStream<LiveVoiceSocketEvent> { streamPair.stream }

    init(transport: PenTransportManager, socketID: String) {
        self.transport = transport
        self.socketID = socketID
        var cont: AsyncStream<LiveVoiceSocketEvent>.Continuation!
        let stream = AsyncStream<LiveVoiceSocketEvent> { continuation in
            cont = continuation
        }
        self.streamPair = (stream, cont)
    }

    func waitUntilOpen() async throws {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                let immediate: Result<Void, any Error>? = lock.withLock {
                    if isOpen {
                        return .success(())
                    }
                    if closed {
                        return .failure(openFailure ?? LiveVoiceV2Error.transportUnavailable("Live Voice stream closed before opening."))
                    }
                    openContinuation = continuation
                    return nil
                }
                if let immediate {
                    continuation.resume(with: immediate)
                }
            }
        } onCancel: {
            Task { await self.close(reason: "open_cancelled") }
        }
    }

    func onOpen(socketId: String, generation: UInt64, path: PenPathKind) throws {
        let pending = lock.withLock { () -> CheckedContinuation<Void, any Error>? in
            guard !closed else { return nil }
            isOpen = true
            let cont = openContinuation
            openContinuation = nil
            return cont
        }
        pending?.resume(returning: ())
        streamPair.continuation.yield(.opened)
    }

    func onTextFrame(socketId: String, generation: UInt64, text: String) throws {
        streamPair.continuation.yield(.text(text))
    }

    func onBinaryFrame(socketId: String, generation: UInt64, data: Data) throws {
        streamPair.continuation.yield(.binary(data))
    }

    func onClose(event: PenCloseEvent) throws {
        let error = LiveVoiceV2Error.transportUnavailable(
            event.reason.isEmpty ? "Live Voice stream closed (\(event.code))." : event.reason
        )
        let (shouldFinish, pending, manager) = lock.withLock { () -> (Bool, CheckedContinuation<Void, any Error>?, PenTransportManager?) in
            guard !closed else { return (false, nil, nil) }
            closed = true
            openFailure = error
            let cont = openContinuation
            openContinuation = nil
            let detached = transport
            transport = nil
            return (true, cont, detached)
        }
        pending?.resume(throwing: error)
        if shouldFinish {
            streamPair.continuation.yield(.closed(code: event.code, reason: event.reason))
            streamPair.continuation.finish()
        }
        if let manager {
            DispatchQueue.global(qos: .utility).async {
                manager.shutdown()
            }
        }
    }

    func sendText(_ text: String) async throws {
        guard let manager = lock.withLock({ closed ? nil : transport }) else {
            throw LiveVoiceV2Error.transportUnavailable("Live Voice stream is closed.")
        }
        try manager.sendText(socketId: socketID, text: text)
    }

    func sendBinary(_ data: Data) async throws {
        guard let manager = lock.withLock({ closed ? nil : transport }) else {
            throw LiveVoiceV2Error.transportUnavailable("Live Voice stream is closed.")
        }
        try manager.sendBinary(socketId: socketID, data: data)
    }

    func close(reason: String) async {
        let error = LiveVoiceV2Error.transportUnavailable("Live Voice stream closed (\(reason)).")
        let (shouldClose, pending, manager) = lock.withLock { () -> (Bool, CheckedContinuation<Void, any Error>?, PenTransportManager?) in
            guard !closed else { return (false, nil, nil) }
            closed = true
            openFailure = error
            let cont = openContinuation
            openContinuation = nil
            let detached = transport
            transport = nil
            return (true, cont, detached)
        }
        pending?.resume(throwing: error)
        guard shouldClose else { return }
        if let manager {
            _ = try? manager.closeSocket(socketId: socketID, code: 1000, reason: reason)
            DispatchQueue.global(qos: .utility).async {
                manager.shutdown()
            }
        }
        streamPair.continuation.finish()
    }
}
#endif
