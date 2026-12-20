import Foundation
import SwiftUI

/// Language classification for lightweight, linear-time source code syntax highlighting
/// in `FileScreen` and `ArtifactSourceTextView` (RN `SourceFileSurface.tsx` parity).
public enum SourceSyntaxLanguage: String, Sendable, Equatable, CaseIterable {
    case typescript
    case javascript
    case swift
    case rust
    case python
    case go
    case json
    case yaml
    case html
    case css
    case shell
    case sql
    case cFamily
    case markdown
    case plain

    public static func detect(path: String) -> SourceSyntaxLanguage {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        let basename = trimmed.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? trimmed
        let lowerName = basename.lowercased()
        if lowerName == "dockerfile" || lowerName == "makefile" { return .shell }
        guard let dot = lowerName.lastIndex(of: "."), lowerName.index(after: dot) < lowerName.endIndex else {
            return detect(languageTag: lowerName)
        }
        let ext = String(lowerName[lowerName.index(after: dot)...])
        return detect(languageTag: ext)
    }

    public static func detect(languageTag: String) -> SourceSyntaxLanguage {
        switch languageTag.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "ts", "tsx", "mts", "cts", "typescript":
            return .typescript
        case "js", "jsx", "mjs", "cjs", "javascript":
            return .javascript
        case "swift":
            return .swift
        case "rs", "rust":
            return .rust
        case "py", "pyi", "python":
            return .python
        case "go", "golang":
            return .go
        case "json", "jsonc", "json5", "jsonl", "chart_json":
            return .json
        case "yml", "yaml", "toml":
            return .yaml
        case "html", "htm", "xml", "svg", "xhtml":
            return .html
        case "css", "scss", "sass", "less":
            return .css
        case "sh", "bash", "zsh", "fish", "shell":
            return .shell
        case "sql":
            return .sql
        case "c", "h", "cc", "cpp", "cxx", "hpp", "m", "mm", "java", "kt", "kts", "cs", "dart", "zig":
            return .cFamily
        case "md", "mdx", "markdown":
            return .markdown
        default:
            return .plain
        }
    }
}

public enum SourceSyntaxTokenKind: Sendable, Equatable {
    case plain
    case keyword
    case type
    case constant
    case function
    case string
    case number
    case comment
    case `operator`
    case property
    case tag
    case punctuation
}

public struct SourceSyntaxToken: Sendable, Equatable {
    public let text: String
    public let kind: SourceSyntaxTokenKind

    public init(text: String, kind: SourceSyntaxTokenKind) {
        self.text = text
        self.kind = kind
    }
}

/// Zero-dependency O(n) single-pass syntax highlighter tuned to GOAT's Light/Dark Pierre token palette
/// (Screenshot 6: magenta/crimson keywords, warm gold constants, cyan/blue numbers, blue operators, muted comments).
public enum SourceCodeSyntaxHighlighter {
    /// Bounds syntax highlighting on very large files so rendering stays immediate.
    public static let maxHighlightedBytes = 250_000
    public static let maxHighlightedLines = 5_000

    public static func tokenizeLines(
        _ contents: String,
        language: SourceSyntaxLanguage
    ) -> [[SourceSyntaxToken]] {
        let normalized = contents
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        guard language != .plain,
              contents.utf8.count <= maxHighlightedBytes,
              lines.count <= maxHighlightedLines else {
            return lines.map { [SourceSyntaxToken(text: $0, kind: .plain)] }
        }

        var state = ScannerState()
        var result: [[SourceSyntaxToken]] = []
        result.reserveCapacity(lines.count)
        for line in lines {
            result.append(tokenizeLine(line, language: language, state: &state))
        }
        return result
    }

    /// Builds an `AttributedString` for one tokenized line with verified Light/Dark syntax colors.
    public static func attributedLine(
        _ tokens: [SourceSyntaxToken],
        palette: GoatColorPalette,
        isDark: Bool
    ) -> AttributedString {
        guard !tokens.isEmpty else { return AttributedString(" ") }
        var combined = AttributedString()
        var hasContent = false
        for token in tokens {
            guard !token.text.isEmpty else { continue }
            hasContent = true
            var part = AttributedString(token.text)
            part.foregroundColor = color(for: token.kind, palette: palette, isDark: isDark)
            if token.kind == .comment {
                part.inlinePresentationIntent = .emphasized
            }
            combined.append(part)
        }
        return hasContent ? combined : AttributedString(" ")
    }

    /// Builds a single syntax-highlighted `AttributedString` from pre-tokenized lines (memoized callers).
    public static func attributedDocument(
        tokenizedLines: [[SourceSyntaxToken]],
        palette: GoatColorPalette,
        isDark: Bool
    ) -> AttributedString {
        var output = AttributedString()
        for (index, lineTokens) in tokenizedLines.enumerated() {
            if lineTokens.allSatisfy({ $0.text.isEmpty }) {
                if index < tokenizedLines.count - 1 {
                    output.append(AttributedString("\n"))
                }
                continue
            }
            for token in lineTokens where !token.text.isEmpty {
                var part = AttributedString(token.text)
                part.foregroundColor = color(for: token.kind, palette: palette, isDark: isDark)
                if token.kind == .comment {
                    part.inlinePresentationIntent = .emphasized
                }
                output.append(part)
            }
            if index < tokenizedLines.count - 1 {
                output.append(AttributedString("\n"))
            }
        }
        return output
    }

    /// Builds a single syntax-highlighted `AttributedString` for document-wide text selection mode.
    public static func attributedDocument(
        _ contents: String,
        language: SourceSyntaxLanguage,
        palette: GoatColorPalette,
        isDark: Bool
    ) -> AttributedString {
        attributedDocument(
            tokenizedLines: tokenizeLines(contents, language: language),
            palette: palette,
            isDark: isDark
        )
    }

    /// WCAG 2.2 AA verified (>= 4.5:1) Light & Dark hex colors against `palette.sheet` (`#F1F2F4` / `#0B0B0D`).
    public static func hexColor(
        for kind: SourceSyntaxTokenKind,
        palette: GoatColorPalette,
        isDark: Bool
    ) -> GoatHexColor {
        switch kind {
        case .plain, .punctuation:
            return palette.foreground
        case .keyword:
            return isDark ? GoatHexColor(hex: 0xFF6B9E) : GoatHexColor(hex: 0xB8185E)
        case .constant:
            return isDark ? GoatHexColor(hex: 0xFFD452) : GoatHexColor(hex: 0x8A6500)
        case .number:
            return isDark ? GoatHexColor(hex: 0x56D4DD) : GoatHexColor(hex: 0x006B91)
        case .operator:
            return isDark ? GoatHexColor(hex: 0x79C0FF) : GoatHexColor(hex: 0x0550AE)
        case .string:
            return isDark ? GoatHexColor(hex: 0x7EE787) : GoatHexColor(hex: 0x116329)
        case .type:
            return isDark ? GoatHexColor(hex: 0xD2A8FF) : GoatHexColor(hex: 0x6F42C1)
        case .function:
            return isDark ? GoatHexColor(hex: 0xA5D6FF) : GoatHexColor(hex: 0x6639BA)
        case .property:
            return isDark ? GoatHexColor(hex: 0x79C0FF) : GoatHexColor(hex: 0x0550AE)
        case .tag:
            return isDark ? GoatHexColor(hex: 0x7EE787) : GoatHexColor(hex: 0x116329)
        case .comment:
            return isDark ? GoatHexColor(hex: 0x8B949E) : GoatHexColor(hex: 0x57606A)
        }
    }

    public static func color(
        for kind: SourceSyntaxTokenKind,
        palette: GoatColorPalette,
        isDark: Bool
    ) -> Color {
        hexColor(for: kind, palette: palette, isDark: isDark).color
    }

    // MARK: - Single-Pass O(n) Scanner

    private struct ScannerState {
        var inBlockComment = false
        var inHtmlComment = false
    }

    private static func tokenizeLine(
        _ line: String,
        language: SourceSyntaxLanguage,
        state: inout ScannerState
    ) -> [SourceSyntaxToken] {
        guard !line.isEmpty else { return [] }
        let chars = Array(line)
        let count = chars.count
        var i = 0
        var tokens: [SourceSyntaxToken] = []

        func emit(_ start: Int, _ end: Int, _ kind: SourceSyntaxTokenKind) {
            guard end > start else { return }
            let text = String(chars[start..<end])
            if let last = tokens.last, last.kind == kind {
                tokens[tokens.count - 1] = SourceSyntaxToken(text: last.text + text, kind: kind)
            } else {
                tokens.append(SourceSyntaxToken(text: text, kind: kind))
            }
        }

        if language == .markdown {
            return tokenizeMarkdownLine(chars)
        }

        let keywords = keywordSet(for: language)
        let supportsSlashComments: Bool = switch language {
        case .typescript, .javascript, .swift, .rust, .go, .cFamily, .css, .json: true
        default: false
        }
        let supportsHashComments: Bool = switch language {
        case .python, .shell, .yaml: true
        default: false
        }
        let supportsDashComments = language == .sql

        while i < count {
            // Continuing a block comment from an earlier line
            if state.inBlockComment {
                let start = i
                while i < count {
                    if chars[i] == "*", i + 1 < count, chars[i + 1] == "/" {
                        i += 2
                        state.inBlockComment = false
                        break
                    }
                    i += 1
                }
                emit(start, i, .comment)
                continue
            }

            if state.inHtmlComment {
                let start = i
                while i < count {
                    if chars[i] == "-", i + 2 < count, chars[i + 1] == "-", chars[i + 2] == ">" {
                        i += 3
                        state.inHtmlComment = false
                        break
                    }
                    i += 1
                }
                emit(start, i, .comment)
                continue
            }

            let ch = chars[i]

            // Whitespace
            if ch.isWhitespace {
                let start = i
                while i < count, chars[i].isWhitespace { i += 1 }
                emit(start, i, .plain)
                continue
            }

            // HTML comment <!-- ... -->
            if language == .html, ch == "<", i + 3 < count,
               chars[i + 1] == "!", chars[i + 2] == "-", chars[i + 3] == "-" {
                let start = i
                i += 4
                state.inHtmlComment = true
                while i < count {
                    if chars[i] == "-", i + 2 < count, chars[i + 1] == "-", chars[i + 2] == ">" {
                        i += 3
                        state.inHtmlComment = false
                        break
                    }
                    i += 1
                }
                emit(start, i, .comment)
                continue
            }

            // Slash comments (// and /* */)
            if supportsSlashComments, ch == "/", i + 1 < count {
                if chars[i + 1] == "/" {
                    emit(i, count, .comment)
                    break
                }
                if chars[i + 1] == "*" {
                    let start = i
                    i += 2
                    state.inBlockComment = true
                    while i < count {
                        if chars[i] == "*", i + 1 < count, chars[i + 1] == "/" {
                            i += 2
                            state.inBlockComment = false
                            break
                        }
                        i += 1
                    }
                    emit(start, i, .comment)
                    continue
                }
            }

            // Hash comments (# ...)
            if supportsHashComments, ch == "#" {
                emit(i, count, .comment)
                break
            }

            // SQL -- comments
            if supportsDashComments, ch == "-", i + 1 < count, chars[i + 1] == "-" {
                emit(i, count, .comment)
                break
            }

            // Rust lifetimes (`'a`, `'static`) vs character literals (`'x'`, `'\n'`, `'\u{1b}'`)
            if language == .rust, ch == "'" {
                if let charEnd = matchRustCharLiteralEnd(chars: chars, start: i) {
                    emit(i, charEnd, .string)
                    i = charEnd
                    continue
                }
                if i + 1 < count, isIdentifierStart(chars[i + 1]) {
                    let start = i
                    i += 2
                    while i < count, isIdentifierContinue(chars[i]) { i += 1 }
                    emit(start, i, .type)
                    continue
                }
            }

            // Strings ("...", '...', `...`)
            if ch == "\"" || ch == "'" || (ch == "`" && (language == .typescript || language == .javascript || language == .go || language == .shell)) {
                let start = i
                let quote = ch
                i += 1
                while i < count {
                    if chars[i] == "\\", i + 1 < count {
                        i += 2
                        continue
                    }
                    if chars[i] == quote {
                        i += 1
                        break
                    }
                    i += 1
                }
                // JSON / JS / TS object property key `"key":`
                if quote == "\"", language == .json || language == .typescript || language == .javascript {
                    var lookahead = i
                    while lookahead < count, chars[lookahead].isWhitespace { lookahead += 1 }
                    if lookahead < count, chars[lookahead] == ":" {
                        emit(start, i, .property)
                        continue
                    }
                }
                emit(start, i, .string)
                continue
            }

            // HTML / JSX tags (<tag or </tag)
            if language == .html, ch == "<" {
                let start = i
                i += 1
                if i < count, chars[i] == "/" { i += 1 }
                let nameStart = i
                while i < count, isTagChar(chars[i]) { i += 1 }
                if i > nameStart {
                    emit(start, nameStart, .punctuation)
                    emit(nameStart, i, .tag)
                    continue
                } else {
                    emit(start, i, .operator)
                    continue
                }
            }

            // Numbers (including 2_000, 0xFF, 3.14, 1e-5)
            if ch.isNumber || (ch == "." && i + 1 < count && chars[i + 1].isNumber) {
                let start = i
                if ch == "0", i + 1 < count, (chars[i + 1] == "x" || chars[i + 1] == "X" || chars[i + 1] == "b" || chars[i + 1] == "o") {
                    i += 2
                    while i < count, isHexOrUnderscore(chars[i]) { i += 1 }
                } else {
                    while i < count, (chars[i].isNumber || chars[i] == "_") { i += 1 }
                    if i < count, chars[i] == ".", i + 1 < count, chars[i + 1].isNumber {
                        i += 1
                        while i < count, (chars[i].isNumber || chars[i] == "_") { i += 1 }
                    }
                    if i < count, (chars[i] == "e" || chars[i] == "E") {
                        i += 1
                        if i < count, (chars[i] == "+" || chars[i] == "-") { i += 1 }
                        while i < count, (chars[i].isNumber || chars[i] == "_") { i += 1 }
                    }
                }
                emit(start, i, .number)
                continue
            }

            // Identifiers, keywords, types, constants, properties
            if isIdentifierStart(ch) || (ch == "@" && (language == .swift || language == .typescript || language == .python || language == .css)) {
                let start = i
                i += 1
                while i < count, isIdentifierContinue(chars[i]) || (language == .css && chars[i] == "-") {
                    i += 1
                }
                let word = String(chars[start..<i])
                let kind = classifyIdentifier(
                    word: word,
                    language: language,
                    keywords: keywords,
                    chars: chars,
                    nextIndex: i
                )
                emit(start, i, kind)
                continue
            }

            // Operators
            if isOperatorChar(ch) {
                let start = i
                i += 1
                while i < count, isOperatorChar(chars[i]), (i - start) < 3 {
                    // Don't consume comment starters inside operators
                    if chars[i] == "/", i + 1 < count, (chars[i + 1] == "/" || chars[i + 1] == "*") { break }
                    i += 1
                }
                emit(start, i, .operator)
                continue
            }

            // Everything else (punctuation: ; , ( ) { } [ ])
            emit(i, i + 1, .punctuation)
            i += 1
        }

        return tokens
    }

    private static func tokenizeMarkdownLine(_ chars: [Character]) -> [SourceSyntaxToken] {
        let count = chars.count
        var start = 0
        while start < count, chars[start] == " " { start += 1 }
        guard start < count else { return [SourceSyntaxToken(text: String(chars), kind: .plain)] }
        if chars[start] == "#" {
            return [SourceSyntaxToken(text: String(chars), kind: .keyword)]
        }
        if chars[start] == "`", start + 2 < count, chars[start + 1] == "`", chars[start + 2] == "`" {
            return [SourceSyntaxToken(text: String(chars), kind: .comment)]
        }
        if chars[start] == ">" {
            return [SourceSyntaxToken(text: String(chars), kind: .comment)]
        }
        return [SourceSyntaxToken(text: String(chars), kind: .plain)]
    }

    private static func classifyIdentifier(
        word: String,
        language: SourceSyntaxLanguage,
        keywords: Set<String>,
        chars: [Character],
        nextIndex: Int
    ) -> SourceSyntaxTokenKind {
        if word.hasPrefix("@") { return .keyword }
        if language == .sql {
            if keywords.contains(word.lowercased()) { return .keyword }
        } else if keywords.contains(word) {
            return .keyword
        }
        if language == .yaml || language == .css {
            var look = nextIndex
            while look < chars.count, chars[look].isWhitespace { look += 1 }
            if look < chars.count, chars[look] == ":" {
                return .property
            }
        }
        if isConstantName(word) {
            return .constant
        }
        if nextIndex < chars.count, chars[nextIndex] == "(" {
            return .function
        }
        if let first = word.first, first.isUppercase, word.contains(where: { $0.isLowercase }) {
            return .type
        }
        return .plain
    }

    /// Matches SCREAMING_SNAKE_CASE constants like `RETRY_WINDOW_MS` (Screenshot 6).
    private static func isConstantName(_ word: String) -> Bool {
        guard word.count >= 2 else { return false }
        var hasUppercase = false
        for ch in word {
            if ch.isUppercase {
                hasUppercase = true
            } else if ch != "_" && !ch.isNumber {
                return false
            }
        }
        return hasUppercase
    }

    private static func isIdentifierStart(_ ch: Character) -> Bool {
        ch.isLetter || ch == "_" || ch == "$"
    }

    private static func isIdentifierContinue(_ ch: Character) -> Bool {
        ch.isLetter || ch.isNumber || ch == "_" || ch == "$"
    }

    private static func isTagChar(_ ch: Character) -> Bool {
        ch.isLetter || ch.isNumber || ch == "-" || ch == ":" || ch == "_"
    }

    private static func isHexOrUnderscore(_ ch: Character) -> Bool {
        ch.isNumber || ch == "_" || ("a"..."f").contains(ch) || ("A"..."F").contains(ch)
    }

    private static func isOperatorChar(_ ch: Character) -> Bool {
        "=+-*/%!<>|&^~?:".contains(ch)
    }

    /// Matches a closed Rust character literal (`'a'`, `'\n'`, `'\x7f'`, `'\u{1b}'`) and returns the index past its closing `'`.
    private static func matchRustCharLiteralEnd(chars: [Character], start: Int) -> Int? {
        let count = chars.count
        guard start + 2 < count, chars[start] == "'" else { return nil }
        if chars[start + 1] == "\\" {
            var j = start + 2
            guard j < count else { return nil }
            j += 1
            while j < count, j <= start + 12 {
                if chars[j] == "'" { return j + 1 }
                j += 1
            }
            return nil
        }
        return chars[start + 2] == "'" ? start + 3 : nil
    }

    private static func keywordSet(for language: SourceSyntaxLanguage) -> Set<String> {
        switch language {
        case .typescript, .javascript:
            return [
                "as", "async", "await", "break", "case", "catch", "class", "const", "continue",
                "debugger", "declare", "default", "delete", "do", "else", "enum", "export", "extends",
                "false", "finally", "for", "from", "function", "get", "if", "implements", "import",
                "in", "infer", "instanceof", "interface", "is", "keyof", "let", "module", "namespace",
                "new", "null", "of", "override", "package", "private", "protected", "public",
                "readonly", "return", "satisfies", "set", "static", "super", "switch", "this",
                "throw", "true", "try", "type", "typeof", "undefined", "var", "void", "while", "with", "yield",
            ]
        case .swift:
            return [
                "actor", "any", "as", "associatedtype", "async", "await", "break", "case", "catch",
                "class", "consume", "continue", "default", "defer", "deinit", "do", "else", "enum",
                "extension", "fallthrough", "false", "fileprivate", "final", "for", "func", "get",
                "guard", "if", "import", "in", "indirect", "infix", "init", "inout", "internal",
                "is", "isolated", "lazy", "let", "mutating", "nil", "nonisolated", "nonmutating",
                "open", "operator", "override", "package", "postfix", "prefix", "private", "protocol",
                "public", "repeat", "required", "rethrows", "return", "self", "Self", "set", "some",
                "static", "struct", "subscript", "super", "switch", "throw", "throws", "true", "try",
                "typealias", "unowned", "var", "weak", "where", "while",
            ]
        case .rust:
            return [
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
                "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
                "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
                "trait", "true", "type", "unsafe", "use", "where", "while",
            ]
        case .python:
            return [
                "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
                "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import",
                "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return",
                "True", "try", "while", "with", "yield",
            ]
        case .go:
            return [
                "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough",
                "false", "for", "func", "go", "goto", "if", "import", "interface", "iota", "map",
                "nil", "package", "range", "return", "select", "struct", "switch", "true", "type", "var",
            ]
        case .json:
            return ["true", "false", "null"]
        case .yaml:
            return ["true", "false", "null", "yes", "no"]
        case .shell:
            return [
                "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function",
                "if", "in", "local", "readonly", "return", "select", "set", "then", "until", "while",
            ]
        case .sql:
            return [
                "alter", "and", "as", "asc", "between", "by", "case", "create", "delete", "desc",
                "distinct", "drop", "else", "end", "exists", "false", "from", "group", "having", "in",
                "index", "inner", "insert", "into", "is", "join", "left", "limit", "not", "null",
                "offset", "on", "or", "order", "outer", "primary", "right", "select", "set", "table",
                "then", "true", "union", "update", "values", "when", "where",
            ]
        case .cFamily:
            return [
                "auto", "bool", "break", "case", "catch", "char", "class", "const", "continue",
                "default", "delete", "do", "double", "else", "enum", "explicit", "extern", "false",
                "final", "float", "for", "fun", "if", "import", "inline", "int", "interface", "long",
                "namespace", "new", "nil", "null", "override", "package", "private", "protected",
                "public", "return", "short", "signed", "sizeof", "static", "struct", "super", "switch",
                "template", "this", "throw", "true", "try", "typedef", "typename", "union", "unsigned",
                "using", "val", "var", "virtual", "void", "volatile", "while",
            ]
        case .html, .css, .markdown, .plain:
            return []
        }
    }
}
