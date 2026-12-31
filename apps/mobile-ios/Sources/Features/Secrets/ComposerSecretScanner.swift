import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Finds keys in composer text. The rules are in the shared core (`composer_subagent/secret_scan.rs`). A build without the core,
/// which only tests use, knows no key and accepts no name.
enum ComposerSecretScanner {
    struct Match: Sendable, Equatable {
        let ruleID: String
        /// The secret value only, without the name or the quotes around it.
        let range: Range<String.Index>
        let suggestedName: String
    }

    static func matches(in text: String) -> [Match] { scan(text, unfinished: false) }

    static func containsSecret(_ text: String) -> Bool { !matches(in: text).isEmpty }

    static func replacingSecrets(in text: String, with name: (Match) -> String) -> String {
        replacing(matches(in: text), in: text, with: name)
    }

    /// The text a draft may store. It also hides a key that is still being typed.
    static func redactedForStorage(_ text: String) -> String {
        replacing(scan(text, unfinished: true), in: text) { $0.suggestedName }
    }

    static func isValidName(_ name: String) -> Bool {
        #if canImport(GoatClientCore)
        return isValidComposerSecretName(name: name, value: nil)
        #else
        return false
        #endif
    }

    private static func scan(_ text: String, unfinished: Bool) -> [Match] {
        #if canImport(GoatClientCore)
        guard !text.isEmpty else { return [] }
        return scanComposerSecrets(text: text, unfinished: unfinished).map { found in
            Match(ruleID: found.ruleId, range: text.utf8Range(found.utf8Start, found.utf8End), suggestedName: found.suggestedName)
        }
        #else
        return []
        #endif
    }

    private static func replacing(_ matches: [Match], in text: String, with name: (Match) -> String) -> String {
        guard !matches.isEmpty else { return text }
        var result = "", cursor = text.startIndex
        for match in matches {
            result += text[cursor..<match.range.lowerBound] + name(match)
            cursor = match.range.upperBound
        }
        return result + text[cursor...]
    }
}

extension String {
    /// The range between two UTF-8 offsets that the shared core gave for this text.
    func utf8Range(_ start: UInt32, _ end: UInt32) -> Range<String.Index> {
        let from = utf8.index(utf8.startIndex, offsetBy: Int(start))
        return from..<utf8.index(from, offsetBy: Int(end - start))
    }
}
