import Foundation

/// Words dictated for a bot chat that was no longer on screen when they were ready. The chat takes them the next time it
/// opens. Kept in memory: a recording does not outlive the app either.
@MainActor
final class GoatBotDictatedDrafts {
    static let shared = GoatBotDictatedDrafts()
    private var draftsByOwner: [String: String] = [:]

    func draft(for owner: String) -> String? { draftsByOwner[owner] }
    func keep(_ text: String, for owner: String) { draftsByOwner[owner] = text }
    func take(for owner: String) -> String? { draftsByOwner.removeValue(forKey: owner) }
}

extension GoatBotFullViewModel {
    /// The chat a recording belongs to, app-wide.
    var dictationOwnerKey: String { Self.dictationOwnerKey(botID: bot?.id, chatID: chatID) }

    static func dictationOwnerKey(botID: String?, chatID: String?) -> String { "bot:\(botID ?? "")#\(chatID ?? "")" }

    /// Reads and writes this chat's draft for as long as the recording lasts, also after the person moved on.
    func dictationEndpoint(isOnScreen: @escaping @MainActor (String) -> Bool) -> VoiceDraftEndpoint {
        let owner = dictationOwnerKey
        return VoiceDraftEndpoint(
            read: {
                let text = self.dictationOwnerKey == owner ? self.composerText : GoatBotDictatedDrafts.shared.draft(for: owner) ?? ""
                return VoiceDraftSnapshot(ownerKey: owner, text: text, selectionStart: text.count, selectionEnd: text.count, revision: 0)
            },
            commit: { text, _ in
                if self.dictationOwnerKey == owner, isOnScreen(owner) {
                    self.composerText = text
                } else {
                    GoatBotDictatedDrafts.shared.keep(text, for: owner)
                }
            }
        )
    }

    /// Puts words dictated while this chat was away into its box. They already contain what the box held.
    func takeDictatedDraft() {
        if let text = GoatBotDictatedDrafts.shared.take(for: dictationOwnerKey) { composerText = text }
    }
}
