import SwiftUI

/// RN GoatBotMarkdown.tsx:82-159 splits the full message, including the streaming tail, with one card budget.
/// Keying by the opening offset keeps each card's state as its JSON grows.
struct GoatBotReplyPart: Identifiable, Equatable {
    enum Content: Equatable {
        case prose([MarkdownBlock])
        case card(code: String, isFinal: Bool, title: String?)
    }

    let id: Int
    let content: Content
    /// The words of a prose part, and whether more of them are still coming.
    var text = ""
    var isStreaming = false

    static func split(_ row: GoatBotChatRow) -> [Self]? {
        guard row.kind == .bot else { return nil }
        let segments = GenUiFence.split(row.text, streaming: row.isStreaming)
        guard segments.contains(where: { if case .genui = $0 { return true }; return false }) else { return nil }
        return segments.compactMap { segment in
            switch segment {
            case .markdown(let text, let offset):
                guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
                return Self(id: offset, content: .prose(MarkdownBlockParser.parse(text)), text: text, isStreaming: row.isStreaming)
            case .genui(let code, _, let title, _, let isFinal, let offset):
                return Self(id: offset, content: .card(code: code, isFinal: isFinal, title: title))
            }
        }
    }
}

struct GoatBotCardReply: View {
    let parts: [GoatBotReplyPart]
    let host: GenUiHostActions
    /// The colour of the words of a reply that failed.
    var ink: GoatHexColor? = nil
    var onOpenThreadReference: ((String) -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(parts) { part in
                switch part.content {
                case .prose:
                    ThreadMarkdownRendererView(
                        parsedDocument: GoatBotReplyDocument.document(part.text, isStreaming: part.isStreaming),
                        onOpenThreadReference: onOpenThreadReference
                    )
                    .environment(\.threadProseInk, ink)
                case .card(let code, let isFinal, let title):
                    GenUiCardView(code: code, isFinal: isFinal, title: title) {
                        GoatBotCodeBlockView(code: code)
                    }
                    .environment(\.genUiHost, host)
                }
            }
        }
    }
}

extension GoatBotFullViewModel {
    /// RN GoatBotTimelineRow.tsx:136-161 and GoatBotMarkdown.tsx:138-152.
    /// A callback retained across a chat switch must never act on the newly opened conversation.
    var genUiActions: GenUiHostActions {
        guard chatCanSend, let chatID else { return GenUiHostActions(canOperateHost: false) }
        let opened = generation
        var actions = GenUiHostActions(
            followUp: { [weak self] prompt in
                guard let self, self.generation == opened, self.chatCanSend else { return }
                let text = GenUiValidator.jsTrimmed(prompt)
                guard !text.isEmpty else { return }
                // A card has its own fields and no way to ask first.
                guard !ComposerSecretScanner.containsSecret(text) else {
                    self.banner = SecretVaultL10n.cardHoldsKey()
                    return
                }
                guard self.allowsAIData(resume: { $0.enqueueMessage(text, attachments: []) }) else { return }
                self.enqueueMessage(text, attachments: [])
            },
            composerPrefill: { [weak self] command in
                guard let self, self.generation == opened, self.chatCanSend else { return }
                self.draftCommand(command)
            },
            canOperateHost: chatCanSend
        )
        if let machine = bot?.machineID, !machine.isEmpty, !chatID.isEmpty,
           let open = navigation.fileOpener(GoatThreadRef(environmentId: machine, threadId: chatID)) {
            actions.openFile = { [weak self] path, line in
                guard let self, self.generation == opened, self.chatCanSend else { return }
                open(path, line)
            }
        }
        return actions
    }

    /// Puts a card's command in an empty message box. What the person is writing or attached stays, and they hear why
    /// (RN GoatBotComposerPane.tsx draft, Android tryApplyDraft).
    private func draftCommand(_ command: String) {
        guard composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, attachmentSlotsInUse == 0 else {
            let locale = GoatL10n.activeLocale
            alert = GoatBotAlertMessage(title: BotL10n.messageStillInBox(locale), message: BotL10n.sendOrClearFirst(locale))
            return
        }
        composerText = command
    }
}
