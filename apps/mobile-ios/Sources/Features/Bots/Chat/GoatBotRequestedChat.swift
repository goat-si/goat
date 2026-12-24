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
        return store.request(forBot: bot.id, on: bot.machineID, screen: self)
    }

    /// Shows the chat a link, a card or a list asked for, again when the start of the screen went back to the first chat. What the person
    /// typed in the chat before comes back with that chat.
    func openRequestedChat(from store: BotChatTabSelectionStore = .shared, notices: ThreadLinkedPromptNotices = .shared) async {
        guard let bot, let request = requestedChat(in: store) else { return }
        if request.isShown, isShowing(request) { return }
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
        if let chat = listed() {
            store.markShown(request.id, on: self)
            if chat.id != chatID {
                holdDraft(in: store)
                selectChat(chat.id)
            }
        } else {
            store.finish(request.id)
        }
        bringBackText(from: store)
        if let prompt = current.prompt { show(prompt, in: notices) }
        noteText(in: store)
    }

    /// A chat the person picks. A link's request does not take them back from it.
    func pickChat(_ id: String, store: BotChatTabSelectionStore = .shared) {
        releaseRequestedChat(in: store)
        selectChat(id)
    }

    func releaseRequestedChat(in store: BotChatTabSelectionStore = .shared) {
        // Also while photos are prepared or a queued message is edited, when the screen does not answer requests.
        if let bot, let request = store.request(forBot: bot.id, on: bot.machineID, screen: self) { store.finish(request.id) }
    }

    /// After the open chat changed: its text from before, whether a link left it or the start of the screen emptied the box.
    func bringBackText(from store: BotChatTabSelectionStore = .shared) {
        restoreHeldDraft(from: store)
        // The draft store has the words already, with the bot they are for.
        guard draftStore == nil, composerText.isEmpty, let request = requestedChat(in: store), request.isShown, isShowing(request) else { return }
        composerText = request.typed
    }

    /// The message a link wrote went with a change of chat, so nothing is left to say about it.
    func dropLinkNoticeWithoutText(in notices: ThreadLinkedPromptNotices = .shared) {
        if composerText.isEmpty, let key = chatDraftKey, case .added? = notices.byDraftKey[key] { notices.clear(key) }
    }

    func noteText(in store: BotChatTabSelectionStore = .shared) {
        if let request = requestedChat(in: store), request.isShown, isShowing(request) { store.note(typed: composerText, for: request.id) }
    }

    private func isShowing(_ request: BotChatTabSelectionStore.Request) -> Bool {
        chatID.map(HostScopedThreadID.rawThreadID(from:)) == request.conversation.threadID
    }

    /// Puts back what was typed in this chat before a link left it. The draft store brings the words back by itself.
    func restoreHeldDraft(from store: BotChatTabSelectionStore = .shared) {
        guard let key = chatDraftKey, draftStore != nil || composerText.isEmpty, attachments.isEmpty, let draft = store.takeDraft(for: key) else { return }
        if draftStore == nil { composerText = draft.text }
        attachments = draft.attachments
    }

    private func holdDraft(in store: BotChatTabSelectionStore) {
        // A second copy of words the draft store keeps would come back after they were sent.
        let text = draftStore == nil ? composerText : ""
        guard let key = chatDraftKey, !text.isEmpty || !attachments.isEmpty else { return }
        store.hold(.init(text: text, attachments: attachments), for: key)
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
        // Replace would overwrite a queued message that is being edited.
        if viewModel.queuedEdit == nil, let key = viewModel.chatDraftKey, notices.byDraftKey[key] != nil {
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
        let chat: String?
        let chats: [String]
        let isSettled: Bool
    }

    private struct Shown: Equatable {
        let isOnScreen: Bool
        let chat: String?
        let text: String
    }

    let viewModel: GoatBotFullViewModel
    let isOnScreen: Bool

    func body(content: Content) -> some View {
        content
            .task(id: step) {
                guard step.request != nil else { return }
                await viewModel.openRequestedChat()
            }
            .onChange(of: Shown(isOnScreen: isOnScreen, chat: viewModel.chatID, text: viewModel.composerText), initial: true) { old, new in
                guard new.isOnScreen else { return }
                if old == new || old.chat != new.chat || !old.isOnScreen {
                    viewModel.bringBackText()
                    viewModel.dropLinkNoticeWithoutText()
                } else {
                    viewModel.noteText()
                }
            }
    }

    private var step: Step {
        Step(
            request: isOnScreen ? viewModel.requestedChat(in: .shared)?.id : nil,
            chat: viewModel.chatID,
            chats: viewModel.chats.map(\.id), isSettled: viewModel.isChatSettled
        )
    }
}
