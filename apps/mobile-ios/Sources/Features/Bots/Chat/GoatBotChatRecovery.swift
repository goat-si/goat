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
    /// Nothing failed since the chat last loaded, or since the person tried again.
    var isFirstFailure: Bool { failures == 0 }
    private let wait = GoatBotViewModelTaskBox()

    /// 1, 2, 4 … 30 seconds.
    nonisolated static func delay(afterFailures failures: Int) -> Duration { .seconds(min(30, 1 << min(max(failures, 1) - 1, 5))) }

    func reset() {
        cancelWait()
        failures = 0
        earlierFailures = 0
        banner = nil
    }

    func noteLoaded() {
        cancelWait()
        earlierFailures = failures
        failures = 0
        banner = nil
    }

    func noteStreamEvent() { earlierFailures = 0 }

    func cancelWait() { wait.cancelAll() }

    func schedule(_ retry: @escaping @MainActor () -> Void) {
        cancelWait()
        failures = max(failures, earlierFailures) + 1
        let delay = delay(failures), changes = GoatBotWorkspaceChanges()
        wait.set("wait", Task {
            await Self.pause(delay, changes)
            guard !Task.isCancelled else { return }
            retry()
        })
    }

    /// Returns after `delay`, or earlier at a workspace change. Changes can come many times a second, so a part of the wait
    /// always passes.
    nonisolated static func pause(_ delay: Duration, _ changes: GoatBotWorkspaceChanges) async {
        let minimum = min(delay, max(.seconds(2), delay / 4))
        await withTaskGroup(of: Void.self) { group in
            group.addTask { try? await Task.sleep(for: delay) }
            group.addTask {
                defer { withExtendedLifetime(changes) {} }
                try? await Task.sleep(for: minimum)
                for await _ in changes.stream { return }
            }
            await group.next()
            group.cancelAll()
        }
    }
}

extension GoatBotFullViewModel {
    /// Tries the chat again later. A client without bot calls can never load it.
    func recoverChat(after error: any Error, generation captured: Int) {
        if case GoatCoreError.coreBindingNotAttached = error { return }
        recovery.schedule { [weak self] in
            guard let self, captured == self.generation, self.bot != nil, self.chatID != nil else { return }
            self.streamTask?.cancel()
            self.loadTask?.cancel()
            self.loadTask = Task { [weak self] in await self?.loadChat(generation: captured) }
        }
    }

    /// Says it once per outage: a banner the person closed does not return with every try.
    func showRecoveryBanner(_ error: any Error) {
        guard recovery.isFirstFailure else { return }
        banner = Self.message(for: error)
        recovery.banner = banner
    }

    func noteChatRecovered() {
        if let shown = recovery.banner, banner == shown { banner = nil }
        recovery.noteLoaded()
    }
}
