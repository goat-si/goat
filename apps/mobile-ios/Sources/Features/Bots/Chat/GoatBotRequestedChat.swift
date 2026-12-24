import SwiftUI

extension GoatBotFullViewModel {
    /// The open chat came, or could not be loaded. Before that the bot's first list may still be on its way.
    var isChatSettled: Bool {
        switch loadPhase {
        case .idle, .loading: false
        case .loaded, .failed: true
        }
    }

    /// The request this chat screen can answer now. Nil while its photos are being prepared or a queued message is edited, since a change
    /// of chat would drop them.
    func requestedChat(in store: BotChatTabSelectionStore) -> BotChatTabSelectionStore.Request? {
        guard let bot, attachmentsBeingFitted == 0, queuedEdit == nil else { return nil }
        return store.request(forBot: bot.id, on: bot.machineID)
    }

    /// Shows the chat a link, a card or a list asked for. What the person typed in the chat before comes back with that chat.
    func openRequestedChat(from store: BotChatTabSelectionStore = .shared) async {
        guard let request = requestedChat(in: store) else { return }
        func listed() -> GoatBotChat? {
            chats.first { HostScopedThreadID.rawThreadID(from: $0.id) == request.conversation.threadID }
        }
        if listed() == nil {
            // The first list is still on its way, or the chat is newer than the list of an open screen.
            guard isChatSettled else { return }
            await refreshBotProfile()
            // The next step of the screen asks again when this one was stopped halfway.
            if listed() == nil, Task.isCancelled { return }
        }
        guard let current = requestedChat(in: store), current.id == request.id else { return }
        store.finish(request.id)
        guard let chat = listed() else { return }
        if chat.id != chatID {
            holdDraft(in: store)
            selectChat(chat.id)
        }
        if let prompt = current.prompt, composerText.isEmpty { composerText = prompt }
    }

    /// Puts back what was typed in this chat before a link left it.
    func restoreHeldDraft(from store: BotChatTabSelectionStore = .shared) {
        guard let key = heldDraftKey, composerText.isEmpty, attachments.isEmpty, let draft = store.takeDraft(for: key) else { return }
        composerText = draft.text
        attachments = draft.attachments
    }

    private func holdDraft(in store: BotChatTabSelectionStore) {
        guard let key = heldDraftKey, !composerText.isEmpty || !attachments.isEmpty else { return }
        store.hold(.init(text: composerText, attachments: attachments), for: key)
        // The change of chat deletes the files of attachments that are still listed.
        attachments = []
    }

    private var heldDraftKey: String? {
        guard let bot, let chatID else { return nil }
        return [bot.machineID ?? "", HostScopedThreadID.rawThreadID(from: bot.id), HostScopedThreadID.rawThreadID(from: chatID)].joined(separator: "\n")
    }
}

/// Follows the requests for this bot's chats while its screen is the one on top.
struct GoatBotRequestedChatModifier: ViewModifier {
    private struct Step: Equatable {
        let request: Int?
        let chats: [String]
        let isSettled: Bool
    }

    let viewModel: GoatBotFullViewModel
    let isOnScreen: Bool

    func body(content: Content) -> some View {
        content
            .task(id: step) {
                guard step.request != nil else { return }
                await viewModel.openRequestedChat()
            }
            .onChange(of: viewModel.chatID) { _, _ in
                guard isOnScreen else { return }
                viewModel.restoreHeldDraft()
            }
    }

    private var step: Step {
        Step(
            request: isOnScreen ? viewModel.requestedChat(in: .shared)?.id : nil,
            chats: viewModel.chats.map(\.id), isSettled: viewModel.isChatSettled
        )
    }
}
