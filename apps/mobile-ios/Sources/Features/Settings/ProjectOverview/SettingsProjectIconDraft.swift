import Foundation

/// The icon form (web ProjectIconEditorRow).
public struct SettingsProjectIconDraft: Equatable, Sendable {
    public enum Kind: String, CaseIterable, Sendable { case monogram, emoji, symbol }
    public enum Problem: Equatable, Sendable { case monogramEmpty, monogramTooLong, monogramStart, emojiEmpty, emojiTooLong }

    /// `ProjectIconColor`, crates/goat2-contracts/src/project.rs.
    public static let colors = [
        "gray", "red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal",
        "cyan", "sky", "blue", "indigo", "violet", "purple", "fuchsia", "pink", "rose",
    ]

    public var kind: Kind
    public var monogram: String
    public var emoji = ""
    public var symbolName = "folder"
    public var color = "blue"

    public init(icon: SettingsProjectIcon?, title: String) {
        kind = .monogram
        monogram = Self.monogram(for: title)
        switch icon {
        case .monogram(let text, let color):
            monogram = text
            self.color = color
        case .emoji(let emoji):
            kind = .emoji
            self.emoji = emoji
        case .symbol(let name, let color):
            kind = .symbol
            symbolName = name
            self.color = color
        case .other, nil: break
        }
    }

    /// The first letters of the first two words, or the first two letters of one word (web deriveProjectMonogram).
    static func monogram(for title: String) -> String {
        let words = title.split { $0.isWhitespace || "-_/".contains($0) }
        let letters = words.count > 1 ? words.prefix(2).compactMap(\.first).map(String.init).joined() : String((words.first ?? "").prefix(2))
        return letters.isEmpty ? "P" : letters.uppercased()
    }

    /// What the host would refuse (web validateProjectIcon).
    public var problem: Problem? {
        switch kind {
        case .symbol: return nil
        case .emoji:
            guard let emoji = emoji.trimmedNonEmpty else { return .emojiEmpty }
            return emoji.utf16.count > 32 ? .emojiTooLong : nil
        case .monogram:
            guard let text = monogram.trimmedNonEmpty else { return .monogramEmpty }
            if text.count > 2 || text.utf16.count > 32 { return .monogramTooLong }
            let accepted = text.range(of: #"^[\p{L}\p{N}][\p{L}\p{N}\p{M}\x{200c}\x{200d}]*$"#, options: .regularExpression) != nil
            return accepted ? nil : .monogramStart
        }
    }

    public var icon: SettingsProjectIcon? {
        guard problem == nil else { return nil }
        return switch kind {
        case .monogram: .monogram(text: monogram.trimmingCharacters(in: .whitespacesAndNewlines), color: color)
        case .emoji: .emoji(emoji.trimmingCharacters(in: .whitespacesAndNewlines))
        case .symbol: .symbol(name: symbolName, color: color)
        }
    }
}
