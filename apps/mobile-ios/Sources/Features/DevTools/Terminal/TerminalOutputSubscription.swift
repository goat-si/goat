import Foundation

/// Owns the task that consumes one terminal's output and lifecycle events. Cancellation terminates
/// the AsyncStream iterator and sends `unsubscribe` to release the server-side subscription (`P0-13`, `P1-13`).
@MainActor
final class TerminalOutputSubscription {
    private var task: Task<Void, Never>?

    func start(
        makeStream: @escaping @Sendable () async throws -> AsyncThrowingStream<Data, any Error>,
        receive: @escaping @MainActor (Data) -> Void,
        fail: @escaping @MainActor (String) -> Void
    ) {
        cancel()
        task = Task {
            do {
                let stream = try await makeStream()
                for try await data in stream {
                    guard !Task.isCancelled else { break }
                    receive(data)
                }
            } catch {
                if !Task.isCancelled { fail(error.localizedDescription) }
            }
        }
    }

    /// Resilient live subscription that preserves `reset: true` clears/replays, forwards `terminal_resized` /
    /// `terminal_status` / `terminal_exited` / `terminal_resume`, and automatically resubscribes with
    /// the saved `TerminalCursor` (`after`) after a transient WebSocket drop (`P0-13`, `P1-13`).
    func startResilient(
        sessionID: String,
        client: any GoatCoreClientProtocol,
        receive: @escaping @MainActor (_ data: Data, _ reset: Bool) -> Void,
        onLifecycleEvent: @escaping @MainActor (LiveTerminalLifecycleEvent) -> Void,
        fail: @escaping @MainActor (String) -> Void
    ) {
        cancel()
        task = Task { [sessionID, client] in
            if let liveClient = await LiveGoatCoreClient.resolveLiveClient(from: client) {
                await Self.runResilientLiveLoop(
                    sessionID: sessionID,
                    liveClient: liveClient,
                    receive: receive,
                    onLifecycleEvent: onLifecycleEvent,
                    fail: fail
                )
                return
            }
            // Fallback for Preview / mock clients that only implement `subscribeTerminalOutput`.
            do {
                let stream = try await client.subscribeTerminalOutput(sessionID: sessionID)
                for try await data in stream {
                    guard !Task.isCancelled else { break }
                    receive(data, data.isEmpty)
                }
            } catch {
                if !Task.isCancelled { fail(error.localizedDescription) }
            }
        }
    }

    private static func runResilientLiveLoop(
        sessionID: String,
        liveClient: LiveGoatCoreClient,
        receive: @escaping @MainActor (_ data: Data, _ reset: Bool) -> Void,
        onLifecycleEvent: @escaping @MainActor (LiveTerminalLifecycleEvent) -> Void,
        fail: @escaping @MainActor (String) -> Void
    ) async {
        await runResilientLoop(
            subscribe: { resume in
                try await liveClient.subscribeTerminalEvents(sessionID: sessionID, resume: resume)
            },
            isEnvironmentOnline: {
                liveClient.isTerminalEnvironmentOnline(sessionID: sessionID)
            },
            receive: receive,
            onLifecycleEvent: onLifecycleEvent,
            fail: fail
        )
    }

    /// Testable resilient terminal subscription loop. Ignores unrelated `.goatLiveWorkspaceDidChange`
    /// notifications from other hosts while this terminal's host/environment is offline, waking only
    /// when THIS terminal's host transitions online (or after bounded backoff if already online).
    internal static func runResilientLoop(
        subscribe: @escaping @Sendable (_ resume: Bool) async throws -> AsyncThrowingStream<LiveTerminalStreamEvent, any Error>,
        isEnvironmentOnline: @escaping @Sendable () -> Bool,
        notificationCenter: NotificationCenter = .default,
        maxBackoffMs: UInt64 = 30_000,
        receive: @escaping @MainActor (_ data: Data, _ reset: Bool) -> Void,
        onLifecycleEvent: @escaping @MainActor (LiveTerminalLifecycleEvent) -> Void,
        fail: @escaping @MainActor (String) -> Void
    ) async {
        var attempt = 0
        var didDisconnect = false
        while !Task.isCancelled {
            do {
                let stream = try await subscribe(didDisconnect)
                var receivedFirstEvent = false
                for try await event in stream {
                    guard !Task.isCancelled else { return }
                    if !receivedFirstEvent {
                        receivedFirstEvent = true
                        attempt = 0
                        if didDisconnect {
                            didDisconnect = false
                            onLifecycleEvent(.transportReconnected)
                        }
                    }
                    switch event {
                    case .output(let data, let reset):
                        receive(data, reset)
                    case .lifecycle(let lifecycle):
                        onLifecycleEvent(lifecycle)
                    }
                }
                // Stream finished cleanly (permanent exit or closed session).
                return
            } catch is CancellationError {
                return
            } catch let disconnect as LiveTerminalStreamDisconnectError where disconnect == .transportDisconnected {
                let wasDisconnected = didDisconnect
                didDisconnect = true
                if !wasDisconnected {
                    onLifecycleEvent(.transportDisconnected)
                }
                attempt += 1
                await waitForTargetEnvironmentReconnect(
                    attempt: attempt,
                    isEnvironmentOnline: isEnvironmentOnline,
                    notificationCenter: notificationCenter,
                    maxBackoffMs: maxBackoffMs
                )
            } catch let coreError as GoatCoreError {
                if case .environmentOffline = coreError {
                    let wasDisconnected = didDisconnect
                    didDisconnect = true
                    if !wasDisconnected {
                        onLifecycleEvent(.transportDisconnected)
                    }
                    attempt += 1
                    await waitForTargetEnvironmentReconnect(
                        attempt: attempt,
                        isEnvironmentOnline: isEnvironmentOnline,
                        notificationCenter: notificationCenter,
                        maxBackoffMs: maxBackoffMs
                    )
                } else {
                    if !Task.isCancelled { fail(coreError.localizedDescription) }
                    return
                }
            } catch {
                if !Task.isCancelled { fail(error.localizedDescription) }
                return
            }
        }
    }

    /// Waits before the next attach. While the machine reads as online this is a growing backoff, cut short when the machine
    /// goes away and comes back in the meantime. While it reads as offline only its return ends the wait.
    private static func waitForTargetEnvironmentReconnect(
        attempt: Int,
        isEnvironmentOnline: @escaping @Sendable () -> Bool,
        notificationCenter: NotificationCenter,
        maxBackoffMs: UInt64
    ) async {
        let backoffMs = min(maxBackoffMs, UInt64(100) << min(max(0, attempt - 1), 8))
        let wait = ReconnectWait(center: notificationCenter)
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                // The observer is in place before the first look, so a change between the two is not lost.
                let token = notificationCenter.addObserver(forName: .goatLiveWorkspaceDidChange, object: nil, queue: nil) { _ in
                    wait.look(online: isEnvironmentOnline())
                }
                wait.begin(observer: token, continuation: continuation)
                wait.look(online: isEnvironmentOnline())
                DispatchQueue.global(qos: .userInitiated).asyncAfter(deadline: .now() + .milliseconds(Int(backoffMs))) {
                    wait.backoffEnded(online: isEnvironmentOnline())
                }
                if Task.isCancelled { wait.finish() }
            }
        } onCancel: {
            wait.finish()
        }
    }

    private final class ReconnectWait: @unchecked Sendable {
        private let center: NotificationCenter
        private let lock = NSLock()
        private var observer: (any NSObjectProtocol)?
        private var continuation: CheckedContinuation<Void, Never>?
        private var sawOffline = false
        private var completed = false

        init(center: NotificationCenter) { self.center = center }

        func begin(observer: any NSObjectProtocol, continuation: CheckedContinuation<Void, Never>) {
            let alreadyDone = lock.withLock { () -> Bool in
                if completed { return true }
                self.observer = observer
                self.continuation = continuation
                return false
            }
            guard alreadyDone else { return }
            center.removeObserver(observer)
            continuation.resume()
        }

        func look(online: Bool) {
            let returned = lock.withLock { () -> Bool in
                if !online { sawOffline = true }
                return online && sawOffline
            }
            if returned { finish() }
        }

        /// An offline machine is not tried on a timer. Its return is announced.
        func backoffEnded(online: Bool) {
            if online { finish() } else { look(online: false) }
        }

        func finish() {
            let (observer, continuation) = lock.withLock { () -> ((any NSObjectProtocol)?, CheckedContinuation<Void, Never>?) in
                guard !completed else { return (nil, nil) }
                completed = true
                defer { self.observer = nil; self.continuation = nil }
                return (self.observer, self.continuation)
            }
            if let observer { center.removeObserver(observer) }
            continuation?.resume()
        }
    }

    func cancel() {
        task?.cancel()
        task = nil
    }
}
