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
    }

    /// What was typed in a chat before a link moved the screen to another chat of the same bot.
    struct HeldDraft {
        let text: String
        let attachments: [ComposerAttachmentItem]
    }

    static let shared = BotChatTabSelectionStore()
    /// A screen that never opened does not change its chat minutes later.
    static let lifetime: TimeInterval = 30

    private(set) var pending: Request?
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

    func request(forBot botID: String, on machineID: String?, now: Date = Date()) -> Request? {
        guard let pending, now.timeIntervalSince(pending.at) < Self.lifetime,
              HostScopedThreadID.rawThreadID(from: pending.conversation.botID) == HostScopedThreadID.rawThreadID(from: botID),
              pending.conversation.machineID == machineID ?? "" else { return nil }
        return pending
    }

    func finish(_ id: Int) { if pending?.id == id { pending = nil } }

    func hold(_ draft: HeldDraft, for chat: String) { held[chat] = draft }
    func takeDraft(for chat: String) -> HeldDraft? { held.removeValue(forKey: chat) }
}
