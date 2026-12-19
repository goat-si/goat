import Foundation

/// Fact metadata the host writes as `<!-- fact:… observed:… src:… -->` (RN `hostMemoryReader.ts:6-10`).
public struct HostMemoryFactMeta: Sendable, Equatable {
    public let observed: String?
    public let source: String?
    public let superseded: String?

    public init(observed: String?, source: String?, superseded: String?) {
        self.observed = observed
        self.source = source
        self.superseded = superseded
    }
}

public struct HostMemoryReadLine: Sendable, Equatable, Identifiable {
    public enum Kind: Sendable, Equatable {
        case heading
        case bullet
        case text
        case code
    }

    public let id: String
    public let text: String
    public let kind: Kind
    public let meta: HostMemoryFactMeta?
}

public struct HostMemoryReadView: Sendable, Equatable {
    public let title: String?
    public let lines: [HostMemoryReadLine]
}

/// Read view of a host memory page, line based like the RN phone reader (`hostMemoryReader.ts`): the
/// leading YAML front matter and HTML comments are hidden, and host fact comments become badges on the
/// bullet they sit above.
public enum HostMemoryReader {
    private static func regex(_ pattern: String) -> NSRegularExpression {
        // Patterns are literals below; a failure is a programming error caught by the reader tests.
        try! NSRegularExpression(pattern: pattern, options: [])
    }

    private static let comment = regex("<!--([\\s\\S]*?)-->")
    private static let fence = regex("^\\s{0,3}(`{3,}|~{3,})")
    private static let codeSpanOrComment = regex("(`+)[^`]*?\\1|<!--[\\s\\S]*?-->")
    private static let codeSpan = regex("(`+)[^`]*?\\1")
    private static let runOfBlanks = regex("[ \\t]{2,}")
    private static let frontMatterTitle = regex("^(title|name):\\s*(.+)$")
    private static let quoted = regex("^([\"'])(.*)\\1$")
    private static let indentedCode = regex("^(?: {4}|\\t)")
    private static let heading = regex("^\\s*#{1,6}\\s+(.+?)\\s*#*\\s*$")
    private static let bullet = regex("^\\s*(?:[-*+]|\\d+\\.)\\s+(.+)$")

    private static func matches(_ expression: NSRegularExpression, in text: String) -> [NSTextCheckingResult] {
        expression.matches(in: text, range: NSRange(text.startIndex..., in: text))
    }

    private static func group(_ match: NSTextCheckingResult, _ index: Int, in text: String) -> String? {
        guard let range = Range(match.range(at: index), in: text) else { return nil }
        return String(text[range])
    }

    private static func firstGroup(_ expression: NSRegularExpression, _ index: Int, in text: String) -> String? {
        guard let match = expression.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) else {
            return nil
        }
        return group(match, index, in: text)
    }

    private static func trimEnd(_ text: String) -> String {
        var result = text
        while let last = result.last, last.isWhitespace { result.removeLast() }
        return result
    }

    /// Splits one line into its visible text and the HTML comments it held, leaving code spans as they
    /// are. `opensComment` is true when an unclosed `<!--` outside code runs onto the next lines.
    static func splitLineComments(_ line: String) -> (text: String, comments: String, opensComment: Bool) {
        var comments = ""
        var text = ""
        var cursor = line.startIndex
        for match in matches(codeSpanOrComment, in: line) {
            guard let range = Range(match.range, in: line) else { continue }
            text += line[cursor..<range.lowerBound]
            let piece = String(line[range])
            if piece.hasPrefix("<!--") {
                comments += piece
                text += " "
            } else {
                text += piece
            }
            cursor = range.upperBound
        }
        text += line[cursor...]

        var withoutCode = text
        for match in matches(codeSpan, in: text).reversed() {
            guard let range = Range(match.range, in: withoutCode) else { continue }
            withoutCode.replaceSubrange(range, with: String(repeating: " ", count: withoutCode[range].count))
        }
        var opensComment = false
        if let open = withoutCode.range(of: "<!--") {
            let offset = withoutCode.distance(from: withoutCode.startIndex, to: open.lowerBound)
            text = String(text.prefix(offset))
            opensComment = true
        }
        let collapsed = runOfBlanks.stringByReplacingMatches(
            in: text, range: NSRange(text.startIndex..., in: text), withTemplate: " "
        )
        return (trimEnd(collapsed), comments, opensComment)
    }

    /// RN `parseHostMemoryFactMeta` (`hostMemoryReader.ts:53-70`).
    public static func parseFactMeta(_ text: String) -> HostMemoryFactMeta? {
        var observed: String?
        var source: String?
        var superseded: String?
        for match in matches(comment, in: text) {
            let body = group(match, 1, in: text) ?? ""
            for token in body.split(whereSeparator: { $0.isWhitespace }) {
                guard let colon = token.firstIndex(of: ":"),
                      colon > token.startIndex,
                      token.index(after: colon) < token.endIndex else { continue }
                let key = token[..<colon].lowercased()
                let value = String(token[token.index(after: colon)...])
                switch key {
                case "observed": observed = observed ?? value
                case "src", "source": source = source ?? value
                case "superseded": superseded = superseded ?? value
                default: break
                }
            }
        }
        if observed == nil, source == nil, superseded == nil { return nil }
        return HostMemoryFactMeta(observed: observed, source: source, superseded: superseded)
    }

    /// RN `prepareHostMemoryReadView` (`hostMemoryReader.ts:72-158`).
    public static func readView(of content: String) -> HostMemoryReadView {
        var normalized = content
        if normalized.hasPrefix("\u{FEFF}") { normalized.removeFirst() }
        normalized = normalized.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.components(separatedBy: "\n")

        var index = 0
        var title: String?
        if trimEnd(lines.first ?? "") == "---",
           let close = lines.indices.first(where: { $0 > 0 && (trimEnd(lines[$0]) == "---" || trimEnd(lines[$0]) == "...") }) {
            for line in lines[1..<close] {
                var value = (firstGroup(frontMatterTitle, 2, in: line) ?? "").trimmingCharacters(in: .whitespaces)
                if let unquoted = firstGroup(quoted, 2, in: value) { value = unquoted }
                value = value.trimmingCharacters(in: .whitespaces)
                if title == nil, !value.isEmpty { title = value }
            }
            index = close + 1
        }

        var out: [HostMemoryReadLine] = []
        var openFence: String?
        var pending: HostMemoryFactMeta?
        var inComment = false
        while index < lines.count {
            defer { index += 1 }
            var raw = lines[index]
            let key = "line-\(index + 1)"
            if let fenceMarker = openFence {
                let trimmed = raw.trimmingCharacters(in: .whitespaces)
                if trimmed.hasPrefix(fenceMarker), trimmed.allSatisfy({ $0 == "`" || $0 == "~" }) {
                    openFence = nil
                } else {
                    out.append(HostMemoryReadLine(id: key, text: raw, kind: .code, meta: nil))
                }
                continue
            }
            if inComment {
                guard let close = raw.range(of: "-->") else { continue }
                inComment = false
                // Text after a multi-line comment closes is content.
                raw = String(raw[close.upperBound...])
                if raw.trimmingCharacters(in: .whitespaces).isEmpty { continue }
            }
            if let marker = firstGroup(fence, 1, in: raw) {
                openFence = marker
                pending = nil
                continue
            }
            // Indented code (4 spaces or a tab after a blank line or more code) is shown as is.
            let previous = out.last
            if firstGroup(indentedCode, 0, in: raw) != nil,
               previous == nil || previous?.text == "" || previous?.kind == .code {
                out.append(HostMemoryReadLine(id: key, text: raw, kind: .code, meta: nil))
                continue
            }
            let split = splitLineComments(raw)
            if split.opensComment { inComment = true }
            let inlineMeta = split.comments.isEmpty ? nil : parseFactMeta(split.comments)
            let text = split.text
            let isBlank = text.trimmingCharacters(in: .whitespaces).isEmpty
            if isBlank, !split.comments.isEmpty || split.opensComment {
                // A comment-only line describes the bullet below it; it never shows as a blank line.
                pending = inlineMeta ?? pending
                continue
            }
            if isBlank {
                if let last = out.last, last.text != "" {
                    out.append(HostMemoryReadLine(id: key, text: "", kind: .text, meta: nil))
                }
                continue
            }
            if let headingText = firstGroup(heading, 1, in: text) {
                // The reader header already shows the title; skip the first heading when it repeats it.
                if !(out.isEmpty && title != nil && headingText == title) {
                    out.append(HostMemoryReadLine(id: key, text: headingText, kind: .heading, meta: nil))
                }
                pending = nil
            } else if let item = firstGroup(bullet, 1, in: text) {
                let bulletText = "• " + item.trimmingCharacters(in: .whitespaces)
                out.append(HostMemoryReadLine(id: key, text: bulletText, kind: .bullet, meta: inlineMeta ?? pending))
                pending = nil
            } else {
                let plain = text.trimmingCharacters(in: .whitespaces)
                out.append(HostMemoryReadLine(id: key, text: plain, kind: .text, meta: inlineMeta))
                pending = nil
            }
        }
        while out.last?.text == "" { out.removeLast() }
        return HostMemoryReadView(title: title, lines: out)
    }
}
