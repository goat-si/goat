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

    private static func waitForTargetEnvironmentReconnect(
        attempt: Int,
        isEnvironmentOnline: @escaping @Sendable () -> Bool,
        notificationCenter: NotificationCenter,
        maxBackoffMs: UInt64
    ) async {
        // When this terminal's host is already online (e.g., transient stream drop on an open socket),
        // apply bounded exponential backoff instead of spinning immediately.
        if isEnvironmentOnline() {
            let shift = min(max(0, attempt - 1), 8)
            let backoffMs = min(maxBackoffMs, UInt64(100) << shift)
            try? await Task.sleep(nanoseconds: backoffMs * 1_000_000)
            return
        }
        // Host is offline: register a synchronous NotificationCenter observer BEFORE re-checking
        // `isEnvironmentOnline()` so a concurrent connect event can never be lost between check and subscribe.
        final class WaitState: @unchecked Sendable {
            let lock = NSLock()
            var observer: (any NSObjectProtocol)?
            var continuation: CheckedContinuation<Void, Never>?
            var completed = false

            func finish(center: NotificationCenter) {
                let (obs, cont): ((any NSObjectProtocol)?, CheckedContinuation<Void, Never>?) = lock.withLock {
                    guard !completed else { return (nil, nil) }
                    completed = true
                    let o = observer
                    observer = nil
                    let c = continuation
                    continuation = nil
                    return (o, c)
                }
                if let obs { center.removeObserver(obs) }
                cont?.resume()
            }
        }
        let state = WaitState()
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                let token = notificationCenter.addObserver(
                    forName: .goatLiveWorkspaceDidChange,
                    object: nil,
                    queue: nil
                ) { _ in
                    if isEnvironmentOnline() {
                        state.finish(center: notificationCenter)
                    }
                }
                let shouldFinishImmediately: Bool = state.lock.withLock {
                    if state.completed {
                        return true
                    }
                    state.observer = token
                    state.continuation = continuation
                    return false
                }
                if shouldFinishImmediately {
                    notificationCenter.removeObserver(token)
                    continuation.resume()
                    return
                }
                // Re-check strictly AFTER synchronous observer registration (closes TOCTOU lost-wakeup window).
                if Task.isCancelled || isEnvironmentOnline() {
                    state.finish(center: notificationCenter)
                }
            }
        } onCancel: {
            state.finish(center: notificationCenter)
        }
    }

    func cancel() {
        task?.cancel()
        task = nil
    }
}
