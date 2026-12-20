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
        var attempt = 0
        var didDisconnect = false
        while !Task.isCancelled {
            do {
                let stream = try await liveClient.subscribeTerminalEvents(
                    sessionID: sessionID,
                    resume: didDisconnect
                )
                attempt = 0
                if didDisconnect {
                    didDisconnect = false
                    onLifecycleEvent(.transportReconnected)
                }
                for try await event in stream {
                    guard !Task.isCancelled else { return }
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
                didDisconnect = true
                onLifecycleEvent(.transportDisconnected)
                attempt += 1
                await waitForReconnectSignalOrBackoff(attempt: attempt)
            } catch let coreError as GoatCoreError {
                if case .environmentOffline = coreError {
                    didDisconnect = true
                    onLifecycleEvent(.transportDisconnected)
                    attempt += 1
                    await waitForReconnectSignalOrBackoff(attempt: attempt)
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

    private static func waitForReconnectSignalOrBackoff(attempt: Int) async {
        let backoffMs = min(3_000, 100 * (1 << min(attempt - 1, 5)))
        await withTaskGroup(of: Void.self) { group in
            group.addTask {
                for await _ in NotificationCenter.default.notifications(named: .goatLiveWorkspaceDidChange) {
                    return
                }
            }
            group.addTask {
                try? await Task.sleep(nanoseconds: UInt64(backoffMs) * 1_000_000)
            }
            _ = await group.next()
            group.cancelAll()
        }
    }

    func cancel() {
        task?.cancel()
        task = nil
    }
}
