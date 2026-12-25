import Foundation
import Observation

/// The chat of a bot that a link, a card or a list asked for (`rememberBotChat` of the web app). The bot's screen takes it once it lists
/// that chat.
@MainActor
@Observable
final class BotChatTabSelectionStore {
    struct Request: Equatable {
        let id: Int
        let conversation: BotConversation
        let at: Date
        /// The prompt of a link, or why it was refused.
        var prompt: Result<LinkedPrompt, PromptLinkError>?
        /// A screen shows it. That screen keeps the request until the person picks another chat, because its start can still move it: the
        /// bot's list can come later, or without a computer that is not connected yet.
        var isShown = false
        /// What is in the message box of the shown chat, for when the start of the screen empties it.
        var typed = ""
    }

    /// What was typed or attached in a chat before the screen showed another one.
    struct HeldDraft {
        let text: String
        let attachments: [ComposerAttachmentItem]
    }

    static let shared = BotChatTabSelectionStore()
    /// A screen that never opened does not change its chat minutes later.
    static let lifetime: TimeInterval = 30

    private(set) var pending: Request?
    @ObservationIgnored private weak var screen: AnyObject?
    @ObservationIgnored private var sequence = 0
    @ObservationIgnored private var held: [String: HeldDraft] = [:]

    func request(_ conversation: BotConversation, now: Date = Date()) {
        sequence += 1
        pending = Request(id: sequence, conversation: conversation, at: now)
    }

    /// Adds a link's prompt to the chat just asked for. False when no bot's chat was.
    @discardableResult
    func attach(prompt: Result<LinkedPrompt, PromptLinkError>, for ref: GoatThreadRef) -> Bool {
        guard pending?.conversation.threadID == ComposerRemoteThreadIDParser.parse(ref.threadId).rawThreadID else { return false }
        pending?.prompt = prompt
        return true
    }

    func request(forBot botID: String, on machineID: String?, screen: AnyObject? = nil, now: Date = Date()) -> Request? {
        guard let pending, pending.isShown ? self.screen === screen && screen != nil : now.timeIntervalSince(pending.at) < Self.lifetime,
              HostScopedThreadID.rawThreadID(from: pending.conversation.botID) == HostScopedThreadID.rawThreadID(from: botID),
              pending.conversation.machineID == machineID ?? "" else { return nil }
        return pending
    }

    func finish(_ id: Int) { if pending?.id == id { pending = nil } }

    func markShown(_ id: Int, on screen: AnyObject) {
        guard pending?.id == id else { return }
        self.screen = screen
        pending?.isShown = true
        pending?.prompt = nil
    }

    func note(typed text: String, for id: Int) { if pending?.id == id, pending?.typed != text { pending?.typed = text } }

    func hold(_ draft: HeldDraft, for chat: String) { held[chat] = draft }
    func takeDraft(for chat: String) -> HeldDraft? { held.removeValue(forKey: chat) }

    /// Files of a chat that is not open, beside what is already held for it.
    func keep(_ files: [ComposerAttachmentItem], for chat: String) {
        guard !files.isEmpty else { return }
        held[chat] = HeldDraft(text: held[chat]?.text ?? "", attachments: (held[chat]?.attachments ?? []) + files)
    }

    func takeAttachments(for chat: String) -> [ComposerAttachmentItem] {
        guard let draft = held[chat] else { return [] }
        held[chat] = draft.text.isEmpty ? nil : HeldDraft(text: draft.text, attachments: [])
        return draft.attachments
    }
}
