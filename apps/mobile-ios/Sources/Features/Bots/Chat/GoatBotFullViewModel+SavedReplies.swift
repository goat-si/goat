import Foundation

/// A reply that was written here can come back from the computer under another ID.
extension GoatBotFullViewModel {
    /// The new IDs of the replies that `next` has under another one.
    static func savedReplies(from previous: [GoatBotChatRow], to next: [GoatBotChatRow]) -> [String: String] {
        let ids = Set(next.map(\.id)), old = Set(previous.map(\.id))
        let gone = previous.suffix(8).filter { $0.kind == .bot && !$0.text.isEmpty && !ids.contains($0.id) }
        guard !gone.isEmpty else { return [:] }
        var arrived = next.filter { $0.kind == .bot && !$0.isStreaming && !old.contains($0.id) }
        var saved: [String: String] = [:]
        for row in gone {
            let words = row.text.trimmingCharacters(in: .whitespacesAndNewlines)
            // The last pieces of a reply that is still written can come only with its saved form.
            guard let index = arrived.firstIndex(where: {
                let text = $0.text.trimmingCharacters(in: .whitespacesAndNewlines)
                return row.isStreaming ? text.hasPrefix(words) : text == words
            }) else { continue }
            saved[row.id] = arrived.remove(at: index).id
        }
        return saved
    }

    /// What the reader opened stays open under the new ID.
    func noteSavedReplies(from previous: [GoatBotChatRow], to next: [GoatBotChatRow]) {
        savedReplyIDs = Self.savedReplies(from: previous, to: next)
        for (old, new) in savedReplyIDs where openedDetailIDs.contains(old) {
            openedDetailIDs.insert(new)
            openedDetailIDs.remove(old)
        }
    }
}
