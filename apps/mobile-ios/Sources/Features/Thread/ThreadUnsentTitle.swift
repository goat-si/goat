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
        // RN counts UTF-16 units and never splits a surrogate pair (projectThreadStartTurn.ts:91-96).
        let units = Array(title.utf16)
        guard units.count > 72 else { return title }
        let end = UTF16.isLeadSurrogate(units[68]) && UTF16.isTrailSurrogate(units[69]) ? 68 : 69
        return String(decoding: units[..<end], as: UTF16.self).trimmingCharacters(in: .whitespaces) + "..."
    }
}

