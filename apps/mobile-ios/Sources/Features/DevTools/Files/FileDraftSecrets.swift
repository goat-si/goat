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
        // The known keys go first. Hiding values can take away the marks a longer key is known by.
        let text = lines.joined(separator: "\n")
        let shown = split(ComposerSecretScanner.replacingSecrets(in: text) { match in
            split(text[match.range]).map { $0.isEmpty ? "" : hidden }.joined(separator: "\n")
        })
        guard shown.count == lines.count else { return lines.map { _ in hidden } }
        guard isSecretFile(path) else { return shown }
        let name = fileName(path)
        let assigns = name.hasPrefix(".env") || name == ".npmrc" || name == "credentials"
        return shown.map { hidingValue(in: $0, assigns: assigns) }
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

    /// The last line of a longer value can end in "=" too, with the quote that closes it. It is no name.
    private static func isName(_ text: Substring, before value: Substring) -> Bool {
        var name = text.trimmingCharacters(in: .whitespaces)
        if name.hasPrefix("export ") { name = name.dropFirst(7).trimmingCharacters(in: .whitespaces) }
        guard !name.isEmpty, name.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || "_-.:/@".contains($0)) }) else { return false }
        let isPadding = value.allSatisfy { $0.isWhitespace || "=\"',;".contains($0) }
        return !isPadding || !name.contains(where: \.isLowercase)
    }

    static func fileName(_ path: String) -> String {
        (path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? path).lowercased()
    }
}
