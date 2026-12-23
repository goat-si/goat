import Foundation

/// Files that hold keys by their name, as on Android (isSecretFile, FileEditDrafts.kt), and their text without the keys.
enum FileSecrets {
    private static let names: Set<String> = [".env", ".netrc", ".npmrc", ".pgpass", "credentials"]
    private static let endings: Set<String> = ["pem", "key", "p12", "pfx", "jks", "keystore"]

    static func isSecretFile(_ path: String) -> Bool {
        let name = fileName(path)
        if names.contains(name) || name.hasPrefix(".env.") { return true }
        if name.hasPrefix("id_"), name.count > 3, name.dropFirst(3).allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber) }) { return true }
        guard let dot = name.lastIndex(of: ".") else { return false }
        return endings.contains(String(name[name.index(after: dot)...]))
    }

    static let hidden = "••••"

    /// The lines as a comment may quote them: known keys are hidden in every file, and every value in a file of keys. Give it the
    /// whole file, because a key can be longer than the chosen lines. Each line stays at its number.
    static func hidingKeys(in lines: [String], of path: String) -> [String] {
        let name = fileName(path)
        let assigns = name.hasPrefix(".env") || name == ".npmrc" || name == "credentials"
        let shown = isSecretFile(path) ? lines.map { hidingValue(in: $0, assigns: assigns) } : lines
        let text = shown.joined(separator: "\n")
        let result = split(ComposerSecretScanner.replacingSecrets(in: text) { match in
            split(text[match.range]).map { $0.isEmpty ? "" : hidden }.joined(separator: "\n")
        })
        return result.count == lines.count ? result : lines.map { _ in hidden }
    }

    /// By scalars, because "\r\n" is one character.
    private static func split(_ text: some StringProtocol) -> [String] {
        text.unicodeScalars.split(separator: "\n", omittingEmptySubsequences: false).map { String(String.UnicodeScalarView($0)) }
    }

    /// The name of a value stays. A line without one shows nothing, except a remark.
    private static func hidingValue(in line: String, assigns: Bool) -> String {
        let text = line.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { return line }
        let sign = line.firstIndex(of: "=")
        if text.hasPrefix("#") { return sign.map { line[...$0] + hidden } ?? line }
        guard assigns, let sign, isName(line[..<sign], before: line[line.index(after: sign)...]) else { return hidden }
        return line[...sign] + hidden
    }

    /// The last line of a longer value can end in "=" too.
    private static func isName(_ name: Substring, before value: Substring) -> Bool {
        let value = value.trimmingCharacters(in: .whitespacesAndNewlines)
        if !value.isEmpty { return !value.allSatisfy { $0 == "=" } }
        return !name.contains(where: \.isLowercase)
    }

    static func fileName(_ path: String) -> String {
        (path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? path).lowercased()
    }
}
