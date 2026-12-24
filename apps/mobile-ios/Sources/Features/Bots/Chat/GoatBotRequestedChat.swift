import SwiftUI

extension GoatBotFullViewModel {
    /// The open chat came, or could not be loaded.
    var isChatSettled: Bool {
        switch loadPhase {
        case .idle, .loading: false
        case .loaded, .failed: true
        }
    }

    /// The request this chat screen can answer now. Nil before the screen started, and while its photos are being prepared or a queued
    /// message is edited, since a change of chat would drop them.
    func requestedChat(in store: BotChatTabSelectionStore) -> BotChatTabSelectionStore.Request? {
        guard let bot, loadPhase != .idle, attachmentsBeingFitted == 0, queuedEdit == nil else { return nil }
        return store.request(forBot: bot.id, on: bot.machineID)
    }

    /// Shows the chat a link, a card or a list asked for. What the person typed in the chat before comes back with that chat.
    func openRequestedChat(from store: BotChatTabSelectionStore = .shared, notices: ThreadLinkedPromptNotices = .shared) async {
        guard let bot, let request = requestedChat(in: store) else { return }
        func listed() -> GoatBotChat? {
            chats.first { HostScopedThreadID.rawThreadID(from: $0.id) == request.conversation.threadID }
        }
        if listed() == nil {
            if request.conversation.isOpenChat {
                // The roster of the phone has it. The bot's own list can be older, or wait for a computer that is not connected yet.
                chats.append(GoatBotChat(id: request.conversation.threadID, title: bot.name))
                // A screen that is still starting gets the list anyway.
                if isChatSettled { Task { [weak self] in await self?.refreshBotProfile() } }
            } else {
                guard isChatSettled else { return }
                await refreshBotProfile()
                // The next step of the screen asks again when this one was stopped halfway.
                if listed() == nil, Task.isCancelled { return }
            }
        }
        guard let current = requestedChat(in: store), current.id == request.id else { return }
        store.finish(request.id)
        if let chat = listed(), chat.id != chatID {
            holdDraft(in: store)
            selectChat(chat.id)
        }
        restoreHeldDraft(from: store)
        if let prompt = current.prompt { show(prompt, in: notices) }
    }

    /// Puts back what was typed in this chat before a link left it.
    func restoreHeldDraft(from store: BotChatTabSelectionStore = .shared) {
        guard let key = chatDraftKey, composerText.isEmpty, attachments.isEmpty, let draft = store.takeDraft(for: key) else { return }
        composerText = draft.text
        attachments = draft.attachments
    }

    private func holdDraft(in store: BotChatTabSelectionStore) {
        guard let key = chatDraftKey, !composerText.isEmpty || !attachments.isEmpty else { return }
        store.hold(.init(text: composerText, attachments: attachments), for: key)
        // The change of chat deletes the files of attachments that are still listed.
        attachments = []
    }

    /// A link's prompt, by the rules of the thread page (`ComposerDraftStore.applyLinkedPrompt`).
    private func show(_ prompt: Result<LinkedPrompt, PromptLinkError>, in notices: ThreadLinkedPromptNotices) {
        guard let key = chatDraftKey else { return }
        switch prompt {
        case .failure(let error): notices.show(.refused(error.message), for: key)
        case .success(let linked):
            if composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                composerText = linked.text
            } else if composerText != linked.text {
                notices.show(.replaces(linked), for: key)
                return
            }
            notices.show(.added(hiddenCharacters: linked.hiddenCharacters), for: key)
        }
    }

    /// Names the open chat for its held draft and its link notice.
    var chatDraftKey: String? {
        guard let bot, let chatID else { return nil }
        return ["bot-chat", bot.machineID ?? "", HostScopedThreadID.rawThreadID(from: bot.id), HostScopedThreadID.rawThreadID(from: chatID)]
            .joined(separator: "\n")
    }
}

/// Says above the composer that a link wrote the message, as the thread page does.
struct GoatBotLinkedPromptNotice: View {
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    var notices = ThreadLinkedPromptNotices.shared

    var body: some View {
        if let key = viewModel.chatDraftKey, notices.byDraftKey[key] != nil {
            ThreadLinkedPromptNoticeView(
                key: key, isKorean: GoatL10n.isKoreanLocale(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), notices: notices
            ) { prompt in
                viewModel.composerText = prompt.text
                notices.show(.added(hiddenCharacters: prompt.hiddenCharacters), for: key)
            }
            .padding(.horizontal, 14)
            .onChange(of: viewModel.composerText.isEmpty) { _, isEmpty in
                // The message was sent or removed.
                if isEmpty, case .added? = notices.byDraftKey[key] { notices.clear(key) }
            }
        }
    }
}

/// Follows the requests for this bot's chats while its screen is the one on top.
struct GoatBotRequestedChatModifier: ViewModifier {
    private struct Step: Equatable {
        let request: Int?
        let chats: [String]
        let isSettled: Bool
    }

    private struct Shown: Equatable {
        let isOnScreen: Bool
        let chat: String?
    }

    let viewModel: GoatBotFullViewModel
    let isOnScreen: Bool

    func body(content: Content) -> some View {
        content
            .task(id: step) {
                guard step.request != nil else { return }
                await viewModel.openRequestedChat()
            }
            .onChange(of: Shown(isOnScreen: isOnScreen, chat: viewModel.chatID), initial: true) { _, shown in
                if shown.isOnScreen { viewModel.restoreHeldDraft() }
            }
    }

    private var step: Step {
        Step(
            request: isOnScreen ? viewModel.requestedChat(in: .shared)?.id : nil,
            chats: viewModel.chats.map(\.id), isSettled: viewModel.isChatSettled
        )
    }
}
