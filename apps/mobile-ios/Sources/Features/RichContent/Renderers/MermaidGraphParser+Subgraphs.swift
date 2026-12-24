import Foundation

extension MermaidGraphParser {
    static let maxSubgraphs = 64

    static func isSubgraphHeader(_ lower: String) -> Bool {
        lower == "subgraph" || lower.hasPrefix("subgraph ") || lower.hasPrefix("subgraph\t")
    }

    /// Parses all valid Mermaid subgraph headers:
    /// - `subgraph GROK["Grok Bot (v1.12.1) – 대화형"]`
    /// - `subgraph GROK [Grok Bot]`
    /// - `subgraph "Title"` / `subgraph 'Title'`
    /// - `subgraph GROK`
    /// - `subgraph Multi Word Title`
    static func parseSubgraphHeader(
        _ trimmed: String,
        existingIDs: Set<String>,
        nextIndex: Int
    ) -> (id: String, title: String) {
        let rest = String(trimmed.dropFirst("subgraph".count))
            .trimmingCharacters(in: .whitespacesAndNewlines)

        func uniqueID(_ base: String) -> String {
            let clean = base.isEmpty ? "subgraph-\(nextIndex)" : base
            if !existingIDs.contains(clean) { return clean }
            var suffix = nextIndex
            while existingIDs.contains("\(clean)-\(suffix)") {
                suffix += 1
            }
            return "\(clean)-\(suffix)"
        }

        guard !rest.isEmpty else {
            return (uniqueID("subgraph-\(nextIndex)"), "")
        }

        // Form 1: Quoted title without explicit ID (`subgraph "Title"` or `subgraph 'Title'`).
        if rest.count >= 2,
           let first = rest.first,
           (first == "\"" || first == "'"),
           matchesOuterQuote(rest, quote: first) {
            let title = normalizeLabel(rest)
            return (uniqueID("subgraph-\(nextIndex)"), title)
        }

        // Form 2: `ID["Title"]` or `ID [Title]` (bracketed title after identifier).
        if let openBracket = firstTopLevelBracket(in: rest) {
            let rawID = String(rest[..<openBracket]).trimmingCharacters(in: .whitespacesAndNewlines)
            let suffix = String(rest[openBracket...]).trimmingCharacters(in: .whitespacesAndNewlines)
            if !rawID.isEmpty,
               !rawID.contains(where: \.isWhitespace),
               matchesOuterDelimiter(suffix, open: "[", close: "]") {
                let inner = String(suffix.dropFirst().dropLast())
                let title = normalizeLabel(inner)
                return (uniqueID(rawID), title.isEmpty ? rawID : title)
            }
        }

        // Form 3: Single bare identifier (`subgraph GROK`).
        if !rest.contains(where: \.isWhitespace) {
            let cleanID = rest.trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
            return (uniqueID(cleanID), cleanID)
        }

        // Form 4: Legacy multi-word unquoted title (`subgraph Core Pipeline`).
        let title = normalizeLabel(rest)
        return (uniqueID("subgraph-\(nextIndex)"), title)
    }

    static func parseSubgraphDirection(_ trimmed: String) -> MermaidFlowDirection? {
        let tokens = trimmed.split(whereSeparator: \.isWhitespace).map { $0.uppercased() }
        guard tokens.count >= 2, tokens[0] == "DIRECTION" else { return nil }
        switch tokens[1] {
        case "LR": return .leftRight
        case "RL": return .rightLeft
        case "BT": return .bottomTop
        case "TD", "TB": return .topDown
        default: return nil
        }
    }

    /// Normalizes `<br>`, `<br/>`, `<br />` (case-insensitive, arbitrary whitespace before `/>` or `>`)
    /// into real `\n` newlines in a single O(N) pass.
    static func normalizeBrTags(in text: String) -> String {
        guard text.contains("<") else { return text }
        let chars = Array(text)
        let count = chars.count
        var output = ""
        output.reserveCapacity(count)
        var idx = 0

        while idx < count {
            if chars[idx] == "<",
               idx + 3 < count,
               (chars[idx + 1] == "b" || chars[idx + 1] == "B"),
               (chars[idx + 2] == "r" || chars[idx + 2] == "R") {
                var probe = idx + 3
                while probe < count && chars[probe].isWhitespace {
                    probe += 1
                }
                if probe < count && chars[probe] == "/" {
                    probe += 1
                    while probe < count && chars[probe].isWhitespace {
                        probe += 1
                    }
                }
                if probe < count && chars[probe] == ">" {
                    output.append("\n")
                    idx = probe + 1
                    continue
                }
            }
            output.append(chars[idx])
            idx += 1
        }
        return output
    }

    static func normalizeLabel(_ raw: String) -> String {
        var text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.count >= 2 {
            if (text.hasPrefix("\"") && text.hasSuffix("\"") && matchesOuterQuote(text, quote: "\""))
                || (text.hasPrefix("'") && text.hasSuffix("'") && matchesOuterQuote(text, quote: "'")) {
                text = String(text.dropFirst().dropLast())
            }
        }
        text = text
            .replacingOccurrences(of: "\\\"", with: "\"")
            .replacingOccurrences(of: "\\'", with: "'")
        text = normalizeBrTags(in: text)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return text
    }

    private static func matchesOuterQuote(_ text: String, quote: Character) -> Bool {
        let chars = Array(text)
        guard chars.count >= 2, chars.first == quote, chars.last == quote else { return false }
        var idx = 1
        while idx < chars.count - 1 {
            if chars[idx] == "\\" && idx + 1 < chars.count - 1 {
                idx += 2
                continue
            }
            if chars[idx] == quote {
                return false
            }
            idx += 1
        }
        return true
    }

    private static func firstTopLevelBracket(in text: String) -> String.Index? {
        var quote: Character?
        var prevWasEscape = false
        for idx in text.indices {
            let ch = text[idx]
            if let activeQuote = quote {
                if prevWasEscape {
                    prevWasEscape = false
                    continue
                }
                if ch == "\\" {
                    prevWasEscape = true
                    continue
                }
                if ch == activeQuote { quote = nil }
                continue
            }
            if ch == "\"" || ch == "'" {
                quote = ch
                continue
            }
            if ch == "[" {
                return idx
            }
        }
        return nil
    }

    // MARK: - Node Token Parser

    private static let shapeDelimiters: [(open: String, close: String, shape: MermaidNodeShape)] = [
        ("([", "])", .stadium),
        ("(((", ")))", .circle),
        ("((", "))", .circle),
        ("[(", ")]", .cylinder),
        ("{{", "}}", .hexagon),
        ("[[", "]]", .rectangle),
        ("[", "]", .rectangle),
        ("(", ")", .rounded),
        ("{", "}", .diamond),
    ]

    static func parseNodeToken(_ raw: String) -> ParsedNodeToken {
        var trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: ";"))
        trimmed = stripTrailingClassAnnotation(trimmed)

        if let openIndex = trimmed.firstIndex(where: { $0 == "[" || $0 == "(" || $0 == "{" }) {
            let id = String(trimmed[..<openIndex]).trimmingCharacters(in: .whitespacesAndNewlines)
            let suffix = String(trimmed[openIndex...])
            if !id.isEmpty {
                for delimiter in shapeDelimiters {
                    if matchesOuterDelimiter(suffix, open: delimiter.open, close: delimiter.close) {
                        let innerStart = suffix.index(suffix.startIndex, offsetBy: delimiter.open.count)
                        let innerEnd = suffix.index(suffix.endIndex, offsetBy: -delimiter.close.count)
                        let rawLabel = String(suffix[innerStart..<innerEnd])
                        let label = normalizeLabel(rawLabel)
                        let node = MermaidNode(
                            id: id,
                            label: label.isEmpty ? id : label,
                            shape: delimiter.shape
                        )
                        // `[/text/]` and its kin are slanted boxes, which the native canvas does not have.
                        let slants: Set<Character> = ["/", "\\"]
                        let isSlanted = delimiter.open == "[" && rawLabel.count > 1
                            && slants.contains(rawLabel.first ?? " ") && slants.contains(rawLabel.last ?? " ")
                        return ParsedNodeToken(node: node, isExplicitDeclaration: true, hasKnownShape: !isSlanted)
                    }
                }
            }
        }

        let cleanID = trimmed.trimmingCharacters(in: CharacterSet(charactersIn: "\"' "))
        return ParsedNodeToken(
            node: MermaidNode(id: cleanID, label: cleanID, shape: .rectangle),
            isExplicitDeclaration: false
        )
    }

    /// Verifies `suffix` starts with `open`, ends with `close`, and the opening bracket wrapper
    /// stays open until the final `close` (preventing false matches like `A(a) + (b)`).
    static func matchesOuterDelimiter(_ suffix: String, open: String, close: String) -> Bool {
        guard suffix.hasPrefix(open),
              suffix.hasSuffix(close),
              suffix.count >= open.count + close.count
        else { return false }

        let chars = Array(suffix)
        let closeStart = chars.count - close.count
        var depth = 0
        var quote: Character?
        var idx = 0

        while idx < chars.count {
            let ch = chars[idx]
            if let activeQuote = quote {
                if ch == "\\" && idx + 1 < chars.count {
                    idx += 2
                    continue
                }
                if ch == activeQuote { quote = nil }
                idx += 1
                continue
            }
            if ch == "\"" || ch == "'" {
                quote = ch
                idx += 1
                continue
            }
            if ch == "[" || ch == "(" || ch == "{" {
                depth += 1
            } else if ch == "]" || ch == ")" || ch == "}" {
                depth -= 1
                if depth == 0 && idx < chars.count - 1 {
                    return false
                }
                if depth < open.count && idx < closeStart {
                    return false
                }
            }
            idx += 1
        }
        return quote == nil && depth == 0
    }

    private static func stripTrailingClassAnnotation(_ token: String) -> String {
        guard let markerRange = token.range(of: ":::", options: .backwards) else {
            return token
        }
        // Only strip when `:::` is outside quotes and brackets.
        let prefix = token[..<markerRange.lowerBound]
        var quote: Character?
        var depth = 0
        var prevWasEscape = false
        for ch in prefix {
            if let activeQuote = quote {
                if prevWasEscape {
                    prevWasEscape = false
                    continue
                }
                if ch == "\\" {
                    prevWasEscape = true
                    continue
                }
                if ch == activeQuote { quote = nil }
                continue
            }
            if ch == "\"" || ch == "'" {
                quote = ch
            } else if ch == "[" || ch == "(" || ch == "{" {
                depth += 1
            } else if ch == "]" || ch == ")" || ch == "}" {
                depth = max(0, depth - 1)
            }
        }
        guard quote == nil, depth == 0 else { return token }
        return String(prefix).trimmingCharacters(in: .whitespacesAndNewlines)
    }
}
