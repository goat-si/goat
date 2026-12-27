import Foundation

/// Reads a chat's page again when something changed, one read at a time. Changes during a read ask for one more after it, so
/// a busy turn can delay a page by one read and never keep it from arriving.
final class GoatBotChatReloads: @unchecked Sendable {
    /// Changes come in groups; this long after the first one, one read covers them.
    static let gathering: Duration = .milliseconds(80)

    private let lock = NSLock()
    private let retryAfter: @Sendable (_ failures: Int) -> Duration
    private let connection: @Sendable () -> String?
    private let isPaused: @Sendable () -> Bool
    private let read: @Sendable () async -> Bool
    private var task: Task<Void, Never>?
    private var pause: Task<Bool, Never>?
    private var isWanted = false
    private var isEnded = false

    /// "read" returns false when the page could not be read. "connection" names the one it is read on, nil without one. While
    /// "isPaused" says that the app is in the background, a failed read is not tried again.
    init(
        retryAfter: @escaping @Sendable (_ failures: Int) -> Duration = { GoatBotChatRecovery.delay(afterFailures: $0) },
        connection: @escaping @Sendable () -> String? = { nil },
        isPaused: @escaping @Sendable () -> Bool = { false },
        read: @escaping @Sendable () async -> Bool
    ) {
        self.retryAfter = retryAfter
        self.connection = connection
        self.isPaused = isPaused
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
        let (running, waiting) = lock.withLock { () -> (Task<Void, Never>?, Task<Bool, Never>?) in
            isEnded = true
            defer { task = nil; pause = nil }
            return (task, pause)
        }
        running?.cancel()
        waiting?.cancel()
    }

    private func run(after first: Duration) async {
        var delay = first, failures = 0
        while !Task.isCancelled {
            if delay > .zero { try? await Task.sleep(for: delay) }
            guard !Task.isCancelled else { return }
            lock.withLock { isWanted = false }
            let changes = GoatBotWorkspaceChanges(), startedOn = connection()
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
                if await rest(retryAfter(failures), changes, startedOn: startedOn) { failures = 0 }
                // The return to the app connects again, and that is a change of the workspace.
                let returns = GoatBotWorkspaceChanges()
                if isPaused() { for await _ in returns.stream where !isPaused() { break } }
                withExtendedLifetime(returns) {}
            }
        }
    }

    /// True when the computer is back on another connection.
    private func rest(_ delay: Duration, _ changes: GoatBotWorkspaceChanges, startedOn: String?) async -> Bool {
        let connection = connection
        let resting = Task {
            await GoatBotChatRecovery.pause(delay, changes, isBack: { connection().map { $0 != startedOn } ?? false })
        }
        lock.withLock {
            if isEnded { resting.cancel() } else { pause = resting }
        }
        let isBack = await resting.value
        lock.withLock { pause = nil }
        return isBack
    }
}
