import Foundation

/// The reads of a thread's newest page that wait for an answer, each with the socket it was sent on. An answer to a socket that
/// was replaced never comes, so its read is sent again on the new one.
@MainActor
final class ThreadOpenReads {
    /// The read was given up because its socket was replaced.
    struct Superseded: Error {}

    private final class Read {
        let socketID: String?
        let task: Task<ThreadOpenPage, any Error>
        var isSuperseded = false
        init(socketID: String?, task: Task<ThreadOpenPage, any Error>) {
            self.socketID = socketID
            self.task = task
        }
    }

    private var reads: [UUID: Read] = [:]

    func run(on socketID: String?, _ work: @escaping @Sendable () async throws -> ThreadOpenPage) async throws -> ThreadOpenPage {
        let id = UUID(), task = Task { try await work() }, read = Read(socketID: socketID, task: task)
        reads[id] = read
        defer { reads[id] = nil }
        do {
            return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
        } catch {
            if read.isSuperseded, !Task.isCancelled { throw Superseded() }
            throw error
        }
    }

    func isWaiting(besides socketID: String) -> Bool { reads.values.contains { Self.isStale($0, on: socketID) } }

    /// Gives up the reads of other sockets. False when there was none.
    func supersede(on socketID: String) -> Bool {
        let stale = reads.values.filter { Self.isStale($0, on: socketID) }
        for read in stale {
            read.isSuperseded = true
            read.task.cancel()
        }
        return !stale.isEmpty
    }

    /// A read without a socket only takes what this device saved and ends by itself.
    private static func isStale(_ read: Read, on socketID: String) -> Bool { read.socketID.map { $0 != socketID } ?? false }
}

/// Tries a page again that did not come in time, for as long as the thread is on screen. Nothing else would: a machine that
/// ended the thread's feed sends nothing that says the connection works again.
@MainActor
final class ThreadSlowRetry {
    /// 1, 2, 4, 8 seconds.
    var delay: (_ attempt: Int) -> Duration = { .seconds(min(8, 1 << min(max($0, 1) - 1, 3))) }
    private(set) var attempts = 0
    /// The read that runs now is one of these tries.
    private(set) var isTrying = false
    private var isVisible = false
    private var retry: (@MainActor () async -> Void)?
    private var wait: Task<Void, Never>?

    func failed(_ retry: @escaping @MainActor () async -> Void) {
        attempts += 1
        self.retry = retry
        arm()
    }

    /// Off screen and in the background nothing waits. The try that is due then waits for the return.
    func setVisible(_ visible: Bool) {
        guard visible != isVisible else { return }
        isVisible = visible
        if visible { arm() } else { stopWaiting() }
    }

    /// The machine answered, or another connection takes over.
    func reset() {
        stopWaiting()
        retry = nil
        attempts = 0
    }

    private func stopWaiting() {
        wait?.cancel()
        wait = nil
    }

    private func arm() {
        stopWaiting()
        guard isVisible, retry != nil else { return }
        let delay = delay(attempts)
        wait = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            await self?.run()
        }
    }

    private func run() async {
        guard let retry else { return }
        // From here on it is a read like any other: leaving the screen does not cancel it.
        self.retry = nil
        wait = nil
        isTrying = true
        defer { isTrying = false }
        await retry()
    }
}

extension ThreadOpenStatus {
    /// The screen does not show, or may not show, what the machine has now.
    var isBehind: Bool {
        switch link {
        case .slow, .stale, .offline, .reconnecting: true
        case .quiet, .syncing, .signInRequired: !isFromHost || failure != nil || hasFailed
        }
    }
}

extension ThreadDetailViewModel {
    /// Another socket than the one the thread was last read on is up. Reads the newest page on it at once.
    func readAgain(on socketID: String) {
        if case .idle = loadState { return }
        // The first load has not asked yet and will use this socket.
        if opening.isHolding, opening.askedSocketID == nil { return }
        opening.askedSocketID = socketID
        opening.slowRetry.reset()
        if !opening.reads.supersede(on: socketID) { requestLiveRefresh(debounceMs: 50) }
    }

    func retryAfterSlowAnswer() {
        opening.slowRetry.failed { [weak self] in
            guard let self, self.opening.failure?.kind == .slow else { return }
            // Another read is on its way. If it fails too, or was dropped, the next try follows it.
            guard !self.opening.isRequesting else { return self.retryAfterSlowAnswer() }
            await self.refreshSilently(afterSave: false)
        }
    }
}
