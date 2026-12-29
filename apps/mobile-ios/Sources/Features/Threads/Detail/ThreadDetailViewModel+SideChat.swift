import Foundation

/// A whole-message /side or /btw command (RN sideChatCommand.ts:5-7): case-insensitive, optional prompt.
public struct ComposerSideChatCommand: Sendable, Equatable {
    public let prompt: String

    public init(prompt: String) {
        self.prompt = prompt
    }

    public static func parse(_ text: String) -> ComposerSideChatCommand? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let match = trimmed.wholeMatch(of: /(?i)\/(?:side|btw)(?:\s+([\s\S]*))?/) else { return nil }
        let prompt = match.output.1.map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) } ?? ""
        return ComposerSideChatCommand(prompt: prompt)
    }
}

/// A titled alert the composer shows (RN Dialog.alert title + message).
public struct ComposerAlert: Sendable, Equatable, Identifiable {
    public var id: String { title + "\n" + message }
    public let title: String
    public let message: String

    public init(title: String, message: String) {
        self.title = title
        self.message = message
    }
}

/// Side chats from the composer (RN useSideChatCommand.ts:178-326): guards with the RN copy, then the host forks or
/// reuses the side child, starts the turn there and the composer opens it.
extension ThreadDetailViewModel {
    /// Host eligibility (RN use-composer-command-menu.ts:228-245).
    public var sideChatEligible: Bool {
        if case .loaded(let detail) = loadState { return detail.sideChatAllowed }
        return false
    }

    /// Offered in the menu only when the started side chat can also be opened.
    public var sideChatAllowed: Bool { sideChatEligible && canOpenSideChat }

    func startSideChat(_ command: ComposerSideChatCommand) async {
        let unavailable = GoatL10n.sourceText("Side chat unavailable")
        // RN handles /side and /btw locally and never sends them into the parent thread; without a way to open
        // the side chat here, it is refused (RN title).
        guard canOpenSideChat else {
            // Native only: RN always has a side chat route; this screen does not pass an opener yet.
            sideChatAlert = ComposerAlert(title: unavailable, message: GoatL10n.sourceText("This screen cannot open side chats yet."))
            return
        }
        if connection.phase != .connected || isMachineOffline {
            sideChatAlert = ComposerAlert(title: unavailable, message: GoatL10n.sourceText("Connect to this environment with permission to operate threads."))
            return
        }
        guard sideChatEligible else {
            sideChatAlert = ComposerAlert(title: unavailable, message: GoatL10n.sourceText("Side chats cannot start from side chats or subagents."))
            return
        }
        guard stagedAttachments.isEmpty else {
            sideChatAlert = ComposerAlert(title: GoatL10n.sourceText("Side chats take text only"), message: GoatL10n.sourceText("Remove the attachments and context, then send it again."))
            return
        }
        guard !isStartingSideChat else {
            sideChatAlert = ComposerAlert(title: unavailable, message: GoatL10n.sourceText("Wait for the current side chat to finish starting."))
            return
        }
        isStartingSideChat = true
        defer { isStartingSideChat = false }
        let submitted = draftText
        let submittedAttachments = stagedAttachments
        do {
            let child = command.prompt.isEmpty
                ? try await client.openSideChat(threadID: actionThreadID)
                : try await client.startSideChat(threadID: actionThreadID, prompt: command.prompt)
            // RN clears only an unchanged draft (useSideChatCommand.ts:319-325).
            if draftText == submitted && stagedAttachments == submittedAttachments { draftText = "" }
            openedSideChat = child
        } catch {
            sideChatAlert = ComposerAlert(title: GoatL10n.sourceText("Side chat not started"), message: error.localizedDescription)
        }
    }

    public func dismissSideChatAlert() {
        sideChatAlert = nil
    }

    public func consumeOpenedSideChat() {
        openedSideChat = nil
    }
}
