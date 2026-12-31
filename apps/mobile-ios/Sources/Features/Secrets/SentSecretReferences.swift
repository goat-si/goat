import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The private keys a sent message names. Its text holds only tokens: `[secret:NAME]`, or `vault:NAME` from the web.
/// People see a lock and the name, never the token.
enum SentSecretReferences {
    private struct Token { let range: Range<String.Index>; let name: String; let source: String }

    static func names(in text: String) -> [String] {
        var seen: Set<String> = []
        return tokens(in: text).map(\.name).filter { seen.insert($0).inserted }
    }

    /// Every token as its plain name.
    static func plain(_ text: String) -> String {
        let tokens = tokens(in: text)
        guard !tokens.isEmpty else { return text }
        var result = "", cursor = text.startIndex
        for token in tokens {
            result += text[cursor..<token.range.lowerBound] + token.name
            cursor = token.range.upperBound
        }
        return result + text[cursor...]
    }

    /// The message without the last paragraph that only lists tokens, and that paragraph.
    static func split(_ text: String) -> (body: String, trailing: String) {
        let tokens = tokens(in: text)
        guard let last = tokens.last, text[last.range.upperBound...].allSatisfy(\.isWhitespace) else { return (text, "") }
        let start = text.range(of: "\n\n", options: .backwards)?.upperBound ?? text.startIndex
        let paragraph = String(text[start...])
        var cursor = start
        for token in tokens where token.range.lowerBound >= start {
            guard text[cursor..<token.range.lowerBound].allSatisfy(\.isWhitespace) else { return (text, "") }
            cursor = token.range.upperBound
        }
        return (String(text[..<start]).trimmingCharacters(in: .whitespacesAndNewlines), paragraph.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    /// The tokens of a queued message that its edited text no longer holds. The edit shows them as names.
    static func references(in text: String, missingFrom edited: String) -> String {
        let kept = Set(tokens(in: edited).map(\.source))
        var seen: Set<String> = []
        return tokens(in: text).map(\.source).filter { !kept.contains($0) && seen.insert($0).inserted }.joined(separator: " ")
    }

    static func joined(_ body: String, trailing: String) -> String {
        [body, trailing].filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    private static func tokens(in text: String) -> [Token] {
        guard text.contains("[secret:") || text.contains("vault:") else { return [] }
        #if canImport(GoatClientCore)
        return readSecretReferences(text: text).filter { $0.kind == .token || $0.kind == .vault }.map { found in
            let range = text.utf8Range(found.utf8Start, found.utf8End)
            return Token(range: range, name: found.name, source: String(text[range]))
        }
        #else
        return []
        #endif
    }
}

/// Lock chips under the text of a sent message.
struct SentSecretChipsView: View {
    @Environment(\.goatPalette) private var palette
    let message: ThreadMessageItem

    var body: some View {
        let names = SentSecretReferences.names(in: message.body)
        if !names.isEmpty {
            ThreadFlowWrapLayout(horizontalSpacing: 6, verticalSpacing: 6) {
                ForEach(names, id: \.self) { SecretLockLabel(name: $0) }
            }
            .padding(.top, 4)
        }
    }
}

/// The lock and name used by every chip.
struct SecretLockLabel: View {
    @Environment(\.goatPalette) private var palette
    let name: String

    var body: some View {
        HStack(spacing: 5) {
            Image(systemName: "lock")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(name)
                .goatScaledFont(size: 12, weight: .medium, design: .monospaced)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(maxWidth: 200, alignment: .leading)
                .fixedSize(horizontal: true, vertical: false)
        }
        .padding(.horizontal, 9)
        .frame(minHeight: 26)
        .background(palette.recessedTray.color, in: Capsule())
        .overlay(Capsule().strokeBorder(palette.hairlineColor, lineWidth: GoatTokens.Layout.hairlineWidth))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(SecretVaultL10n.pick("비공개 키 \(name)", "Private key \(name)"))
    }
}
