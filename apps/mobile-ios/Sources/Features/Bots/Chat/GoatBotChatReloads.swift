import Foundation

/// Reads a chat's page again when something changed, one read at a time. Changes during a read ask for one more after it, so
/// a busy turn can delay a page by one read and never keep it from arriving.
final class GoatBotChatReloads: @unchecked Sendable {
    /// Changes come in groups; this long after the first one, one read covers them.
    static let gathering: Duration = .milliseconds(80)

    private let lock = NSLock()
    private let retryAfter: @Sendable (_ failures: Int) -> Duration
    private let read: @Sendable () async -> Bool
    private var task: Task<Void, Never>?
    private var pause: Task<Void, Never>?
    private var isWanted = false
    private var isEnded = false

    /// "read" returns false when the page could not be read.
    init(
        retryAfter: @escaping @Sendable (_ failures: Int) -> Duration = { GoatBotChatRecovery.delay(afterFailures: $0) },
        read: @escaping @Sendable () async -> Bool
    ) {
        self.retryAfter = retryAfter
        self.read = read
    }

    func request(after delay: Duration = GoatBotChatReloads.gathering) {
        lock.withLock {
            guard !isEnded else { return }
            isWanted = true
            // Something arrived from the computer, so it may answer now.
            pause?.cancel()
            if task == nil { task = Task { await self.run(after: delay) } }
        }
    }

    func end() {
        let running = lock.withLock { () -> [Task<Void, Never>?] in
            isEnded = true
            defer { task = nil; pause = nil }
            return [task, pause]
        }
        running.forEach { $0?.cancel() }
    }

    private func run(after first: Duration) async {
        var delay = first, failures = 0
        while !Task.isCancelled {
            if delay > .zero { try? await Task.sleep(for: delay) }
            guard !Task.isCancelled else { return }
            lock.withLock { isWanted = false }
            let changes = GoatBotWorkspaceChanges()
            delay = Self.gathering
            if await read() {
                failures = 0
                if lock.withLock({ () -> Bool in
                    if !isWanted { task = nil }
                    return !isWanted
                }) { return }
            } else {
                // While the computer or the Hub before it is away nothing else would ask again, because the read is also
                // what subscribes to the chat.
                failures += 1
                await rest(retryAfter(failures), changes)
            }
        }
    }

    private func rest(_ delay: Duration, _ changes: GoatBotWorkspaceChanges) async {
        let resting = Task { await GoatBotChatRecovery.pause(delay, changes) }
        lock.withLock {
            if isEnded { resting.cancel() } else { pause = resting }
        }
        await resting.value
        lock.withLock { pause = nil }
    }
}
