import Foundation

/// RN `deriveUnsentThreadTitle` (`apps/mobile/src/lib/projectThreadStartTurn.ts:91-108`): what a thread is called
/// before the host has titled it. The prompt's text (whitespace collapsed, at most 72 characters), "1 attachment" or
/// "N attachments" for an attachment-only message, otherwise "New thread".
public enum ThreadUnsentTitle {
    /// The first message of a thread, as the title is derived from it.
    public struct Prompt: Sendable, Equatable {
        public let text: String
        public let attachmentCount: Int

        public init(text: String, attachmentCount: Int = 0) {
            self.text = text
            self.attachmentCount = attachmentCount
        }
    }

    public static func derive(_ prompt: Prompt) -> String {
        let trimmed = prompt.text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty && prompt.attachmentCount > 0 {
            return prompt.attachmentCount == 1 ? "1 attachment" : "\(prompt.attachmentCount) attachments"
        }
        let collapsed = trimmed.split(whereSeparator: \.isWhitespace).joined(separator: " ").precomposedStringWithCanonicalMapping
        let title = collapsed.isEmpty ? "New thread" : collapsed
        guard title.count > 72 else { return title }
        return String(title.prefix(69)).trimmingCharacters(in: .whitespaces) + "..."
    }
}

