import Foundation

/// Brings a bot chat back after an outage: a failed load or a failed live stream is tried again, with growing waits, for
/// as long as the chat is open. A change in the workspace, such as a computer coming back, cuts the wait short.
@MainActor
final class GoatBotChatRecovery {
    /// The failures since the chat last loaded.
    private(set) var failures = 0
    /// The failures before the last load. The waits keep growing from them when its live stream fails before it said anything.
    private var earlierFailures = 0
    /// The banner this recovery put up, so that it takes only its own away.
    var banner: String?
    var delay: @Sendable (_ failures: Int) -> Duration = { GoatBotChatRecovery.delay(afterFailures: $0) }
    /// This outage was put into words. A banner the person closed does not return with every try.
    private var hasSaidIt = false
    /// The app was in the background, so its connections are gone and come back by themselves.
    private var isWaking = false
    static let quietFailures = 2
    /// A computer that is back is asked this soon. Its bots and settings arrive in the first moments of a connection.
    nonisolated static let settlingDelay: Duration = .milliseconds(150)
    private let wait = GoatBotViewModelTaskBox()

    /// 0.5, 1, 2, 4 and then 8 seconds.
    nonisolated static func delay(afterFailures failures: Int) -> Duration { .milliseconds(500 << min(max(failures, 1) - 1, 4)) }

    func reset() {
        cancelWait()
        failures = 0
        earlierFailures = 0
        banner = nil
        hasSaidIt = false
        isWaking = false
    }

    func noteLoaded() {
        cancelWait()
        earlierFailures = failures
        failures = 0
        banner = nil
        hasSaidIt = false
        isWaking = false
    }

    func noteWake() {
        cancelWait()
        // The failures from before say nothing about the connection the app comes back to.
        failures = 0
        earlierFailures = 0
        isWaking = true
    }

    /// Whether to say this failure. What usually passes by itself waits for a few tries first.
    func shouldSay(_ error: any Error) -> Bool {
        guard !hasSaidIt else { return false }
        let mayPass = isWaking || GoatBotRefusal.isRefusal(error) || GoatBotRefusal.isRosterOnItsWay(error)
        guard !mayPass || failures >= Self.quietFailures else { return false }
        hasSaidIt = true
        return true
    }

    func noteStreamEvent() { earlierFailures = 0 }

    func cancelWait() { wait.cancelAll() }

    /// `isBack` says whether the computer got another connection than the one that failed. Then the wait ends at once.
    func schedule(isBack: (@Sendable () -> Bool)? = nil, _ retry: @escaping @MainActor () -> Void) {
        cancelWait()
        failures = max(failures, earlierFailures) + 1
        let delay = delay(failures), changes = GoatBotWorkspaceChanges()
        wait.set("wait", Task { [weak self] in
            let isBackNow = await Self.pause(delay, changes, isBack: isBack)
            guard !Task.isCancelled else { return }
            if isBackNow {
                self?.failures = 0
                self?.earlierFailures = 0
            }
            retry()
        })
    }

    /// Returns after `delay`, or earlier at a workspace change. Changes can come many times a second, so a part of the wait
    /// always passes. Only a new connection ends it without that part, and then this returns true.
    @discardableResult
    nonisolated static func pause(
        _ delay: Duration, _ changes: GoatBotWorkspaceChanges, isBack: (@Sendable () -> Bool)? = nil
    ) async -> Bool {
        let minimum = min(delay, max(.seconds(2), delay / 4))
        return await withTaskGroup(of: Bool.self) { group in
            group.addTask {
                try? await Task.sleep(for: delay)
                return false
            }
            group.addTask {
                defer { withExtendedLifetime(changes) {} }
                try? await Task.sleep(for: minimum)
                for await _ in changes.stream { break }
                return false
            }
            if let isBack {
                group.addTask {
                    // Its own changes, because a stream has one reader. Listens first, so no change is missed.
                    let connections = GoatBotWorkspaceChanges()
                    defer { withExtendedLifetime(connections) {} }
                    if !isBack() { for await _ in connections.stream where isBack() { break } }
                    try? await Task.sleep(for: min(delay, settlingDelay))
                    return !Task.isCancelled
                }
            }
            let isBackNow = await group.next() ?? false
            group.cancelAll()
            return isBackNow
        }
    }
}

extension GoatBotFullViewModel {
    /// Tries the chat again later, and at once when its computer is back. `connection` is the one the failed load or stream
    /// started on. A client without bot calls can never load the chat.
    func recoverChat(after error: any Error, generation captured: Int, startedOn connection: String?) {
        if case GoatCoreError.coreBindingNotAttached = error { return }
        // The return to the app reads the chat again. Until then nothing is tried.
        guard !wasInBackground else { return }
        recovery.schedule(isBack: isBackCheck(startedOn: connection)) { [weak self] in
            guard let self, captured == self.generation, self.bot != nil, self.chatID != nil else { return }
            self.streamTask?.cancel()
            self.loadTask?.cancel()
            self.loadTask = Task { [weak self] in await self?.loadChat(generation: captured) }
        }
    }

    func showRecoveryBanner(_ error: any Error) {
        if GoatBotRefusal.isRefusal(error) { GoatCoreLog.warning("A computer refused to sync a bot chat: \(error.localizedDescription)") }
        guard recovery.shouldSay(error) else { return }
        banner = Self.message(for: error)
        recovery.banner = banner
    }

    func noteChatRecovered() {
        if let shown = recovery.banner, banner == shown { banner = nil }
        recovery.noteLoaded()
    }
}
