import Foundation

/// The computer has not sent its bots yet. It does so by itself after a connection.
struct GoatBotRosterSyncing: Error, LocalizedError, Equatable {
    var errorDescription: String? { GoatBotChatCopy.localizedRosterSyncing(locale: GoatL10n.activeLocale) }
}

/// Answers that say what the phone may not do, or what the computer does not know yet.
enum GoatBotRefusal {
    /// The words of `phone_denial.rs` and the codes that come with them.
    private static let marks = [
        "not allowed on a phone connection", "not_authorized", "command_not_allowed", "command not allowed", "local_ui_only", "permission_denied",
    ]

    static func isRefusal(_ error: any Error) -> Bool {
        var words = [error.localizedDescription]
        if let refusal = error as? LiveStructuredRPCError { words += [refusal.reason, refusal.message] }
        if case GoatCoreError.rpcFailure(let message) = error { words.append(message) }
        return words.contains { text in
            let text = text.lowercased()
            return marks.contains { text.contains($0) }
        }
    }

    /// Right after a connection the bots of a computer are not known yet, and a chat reads as gone.
    static func isRosterOnItsWay(_ error: any Error) -> Bool {
        if error is GoatBotRosterSyncing { return true }
        guard case GoatCoreError.rpcFailure(let message) = error else { return false }
        return message == BotL10n.botUnavailable(Locale(identifier: "en"))
    }
}

extension GoatBotFullViewModel {
    /// The app went to the background or came back. Its connections were closed meanwhile, so the chat reads its page again. The rows,
    /// the draft, the reader's place and a chat that was asked for stay as they are.
    func noteScene(isBackground: Bool, isActive: Bool) {
        if isBackground {
            wasInBackground = true
            // The return reads the chat again, so nothing has to be tried until then.
            recovery.cancelWait()
        }
        guard isActive, wasInBackground else { return }
        wasInBackground = false
        // The screen is covered by another one. It catches up when it returns.
        guard !needsResumeRefresh else { return }
        recovery.noteWake()
        guard bot != nil, chatID != nil else {
            if case .failed = loadPhase { retry() }
            return
        }
        let captured = generation
        loadTask?.cancel()
        loadTask = Task { [weak self] in await self?.loadChat(generation: captured) }
    }

    /// The list of bots did not come, but the chat is open. Its name, tabs and model follow with the next change of the workspace.
    func followRoster(_ changes: GoatBotWorkspaceChanges, readsNow: Bool = false) {
        isRosterMissing = true
        syncObserverTask?.cancel()
        syncObserverTask = Task { [weak self] in
            defer { withExtendedLifetime(changes) {} }
            if readsNow, await self?.readMissingRoster() != false { return }
            for await _ in changes.stream {
                guard let self, !Task.isCancelled else { return }
                if await self.readMissingRoster() { return }
                // Changes can come many times a second.
                try? await Task.sleep(for: .seconds(1))
            }
        }
    }

    /// Back from another screen. The list can have come meanwhile, so it is read at once.
    func followMissingRoster() {
        guard isRosterMissing, syncObserverTask == nil else { return }
        followRoster(GoatBotWorkspaceChanges(), readsNow: true)
    }

    private func readMissingRoster() async -> Bool {
        guard await refreshBotProfile() else { return false }
        isRosterMissing = false
        return true
    }
}
