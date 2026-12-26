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

/// The phone's own error sentences. They stay English in the error, because send failures are sorted by their words, and are
/// translated where they are shown.
enum GoatBotClientSentence {
    private static let known: [GoatL10nSourceText] = [
        "Attached images exceed the 80 MB per-message limit.",
        "Bot name cannot be empty.",
        "Bot session state unavailable. Reconnecting now.",
        "Changing GOAT Bot home requires a Pool-enabled host or GOAT on desktop.",
        "Chat title must be between 1 and 200 characters.",
        "Choose a check-in on the computer.",
        "Could not load current bot profile before updating appearance.",
        "Enter an answer before submitting.",
        "Image generator returned no image.",
        "Message text cannot be empty.",
        "Pair this phone with the bot's computer to edit it.",
        "Primary bot session thread cannot be closed.",
        "Reply message cannot be empty.",
        "Settings write permission is required on this device.",
        "The bot's main session thread cannot be closed.",
        "The check-in belongs to a different thread.",
        "This bot has no conversation yet.",
        "This computer does not support changing GOAT Bot home.",
        "This thread runs on another computer than the board.",
        "Unsupported avatar image format.",
    ]

    /// Nil for an error with other words, such as the computer's own.
    static func text(for error: any Error, locale: Locale = GoatL10n.activeLocale) -> String? {
        guard case GoatCoreError.rpcFailure(let message) = error else { return nil }
        if message == BotL10n.botUnavailable(Locale(identifier: "en")) { return BotL10n.botUnavailable(locale) }
        if message.hasPrefix("Permission required to ") {
            // English names the action.
            return GoatSupportedLocale.resolve(from: locale) == .en ? message : BotL10n.notPermitted(locale)
        }
        return known.first { $0.template == message }.map { GoatL10n.sourceText($0, locale: locale) }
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
