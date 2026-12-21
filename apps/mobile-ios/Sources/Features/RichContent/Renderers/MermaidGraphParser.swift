import Foundation

/// Pure-Swift flowchart and graph statement parser supporting full Mermaid edge & node syntax:
/// - Quoted & unquoted Unicode/Korean node labels across rectangle, rounded, diamond, stadium,
///   circle, cylinder (`[(db)]`), and hexagon (`{{hex}}`) shapes.
/// - Direct arrows (`-->`, `--->`, `-.->`, `==>`, `---`, `<-->`, `--o`, `--x`) with optional `|label|`.
/// - Inline-labeled arrows (`-- "예" -->`, `-- 예 -->`, `-- "label" ---`, `-. "label" .->`,
///   `== "label" ==>`) plus chained edges (`A --> B --> C`) and `&` Cartesian node groups.
/// - Preserves explicit node shape/label declarations across later bare ID references.
/// - Cleanly ignores `style`, `classDef`, `linkStyle`, `class`, `click`, `direction`, comments,
///   and `subgraph ... end` directives without fabricating bogus nodes.
enum MermaidGraphParser {
    static let maxStatements = 1_024
    static let maxFlowNodes = 128
    static let maxFlowEdges = 256

    struct FlowchartParseResult: Sendable, Equatable {
        let nodes: [MermaidNode]
        let edges: [MermaidEdge]
        let hasUnsupportedBlock: Bool
    }

    private struct ScannedArrowOp: Sendable {
        let isDashed: Bool
        let isThick: Bool
        let hasArrowhead: Bool
        let label: String?
    }

    private struct ParsedNodeToken: Sendable {
        let node: MermaidNode
        let isExplicitDeclaration: Bool
    }

    static func parseFlowchart(lines: [String]) -> FlowchartParseResult {
        var nodesByID: [String: MermaidNode] = [:]
        var declaredIDs: Set<String> = []
        var nodeOrder: [String] = []
        var edges: [MermaidEdge] = []
        var hasUnsupportedBlock = false

        func register(_ parsed: ParsedNodeToken) -> Bool {
            let node = parsed.node
            guard !node.id.isEmpty else { return true }
            if let existing = nodesByID[node.id] {
                if parsed.isExplicitDeclaration && !declaredIDs.contains(node.id) {
                    nodesByID[node.id] = node
                    declaredIDs.insert(node.id)
                } else if existing.label == existing.id && node.label != node.id && !declaredIDs.contains(node.id) {
                    nodesByID[node.id] = node
                    declaredIDs.insert(node.id)
                }
                return true
            }
            guard nodesByID.count < maxFlowNodes else { return false }
            nodesByID[node.id] = node
            if parsed.isExplicitDeclaration {
                declaredIDs.insert(node.id)
            }
            nodeOrder.append(node.id)
            return true
        }

        var statements: [String] = []
        for line in lines {
            let withoutComment = stripInlineComment(line)
            guard !withoutComment.isEmpty else { continue }
            guard let parts = splitTopLevelStatements(
                withoutComment,
                separator: ";",
                limit: maxStatements - statements.count
            ) else {
                return FlowchartParseResult(nodes: [], edges: [], hasUnsupportedBlock: true)
            }
            statements.append(contentsOf: parts)
        }

        for rawStatement in statements {
            let trimmed = rawStatement.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            let lower = trimmed.lowercased()

            if lower == "subgraph" || lower.hasPrefix("subgraph ") || lower.hasPrefix("subgraph\t") {
                hasUnsupportedBlock = true
                continue
            }
            if isIgnoredDirective(lower) {
                continue
            }

            guard let tokenized = scanTopLevelArrows(in: trimmed, remaining: maxFlowEdges - edges.count) else {
                return FlowchartParseResult(nodes: [], edges: [], hasUnsupportedBlock: true)
            }

            if !tokenized.ops.isEmpty {
                guard tokenized.segments.count == tokenized.ops.count + 1 else { continue }
                for step in 0..<tokenized.ops.count {
                    let remaining = maxFlowEdges - edges.count
                    guard remaining > 0,
                          let lhsGroup = splitTopLevelStatements(tokenized.segments[step], separator: "&", limit: remaining),
                          !lhsGroup.isEmpty,
                          let rhsGroup = splitTopLevelStatements(
                              tokenized.segments[step + 1],
                              separator: "&",
                              limit: remaining / lhsGroup.count
                          ),
                          !rhsGroup.isEmpty
                    else {
                        return FlowchartParseResult(nodes: [], edges: [], hasUnsupportedBlock: true)
                    }

                    let leftNodes = lhsGroup.map(parseNodeToken)
                    let rightNodes = rhsGroup.map(parseNodeToken)
                    // Preserve encounter order: first left, all rights, then remaining lefts.
                    guard register(leftNodes[0]),
                          rightNodes.allSatisfy(register),
                          leftNodes.dropFirst().allSatisfy(register)
                    else {
                        return FlowchartParseResult(nodes: [], edges: [], hasUnsupportedBlock: true)
                    }

                    let op = tokenized.ops[step]
                    for left in leftNodes {
                        for right in rightNodes {
                            guard !left.node.id.isEmpty, !right.node.id.isEmpty else { continue }
                            edges.append(
                                MermaidEdge(
                                    id: "edge-\(edges.count)",
                                    fromID: left.node.id,
                                    toID: right.node.id,
                                    label: op.label,
                                    isDashed: op.isDashed,
                                    hasArrowhead: op.hasArrowhead,
                                    isThick: op.isThick
                                )
                            )
                        }
                    }
                }
            } else if isStandaloneNodeStatement(trimmed) {
                let parsed = parseNodeToken(trimmed)
                if !parsed.node.id.isEmpty, !register(parsed) {
                    return FlowchartParseResult(nodes: [], edges: [], hasUnsupportedBlock: true)
                }
            }
        }

        let orderedNodes = nodeOrder.compactMap { nodesByID[$0] }
        return FlowchartParseResult(nodes: orderedNodes, edges: edges, hasUnsupportedBlock: hasUnsupportedBlock)
    }

    /// Splits a line on `separator` only when outside quotes and bracket pairs (`[]`, `()`, `{}`).
    /// Returns `nil` as soon as more than `limit` non-empty parts would be produced.
    static func splitTopLevelStatements(_ raw: String, separator: Character, limit: Int) -> [String]? {
        var parts: [String] = []
        var current = ""
        func finishPart() -> Bool {
            let part = current.trimmingCharacters(in: .whitespaces)
            current = ""
            if part.isEmpty { return true }
            guard parts.count < limit else { return false }
            parts.append(part)
            return true
        }

        var quote: Character?
        var depth = 0
        let chars = Array(raw)
        var idx = 0

        while idx < chars.count {
            let ch = chars[idx]
            if let activeQuote = quote {
                current.append(ch)
                if ch == "\\" && idx + 1 < chars.count {
                    idx += 1
                    current.append(chars[idx])
                } else if ch == activeQuote {
                    quote = nil
                }
                idx += 1
                continue
            }
            if ch == "\"" || ch == "'" {
                quote = ch
                current.append(ch)
                idx += 1
                continue
            }
            if ch == "[" || ch == "(" || ch == "{" {
                depth += 1
            } else if ch == "]" || ch == ")" || ch == "}" {
                depth = max(0, depth - 1)
            }

            if ch == separator && depth == 0 {
                guard finishPart() else { return nil }
            } else {
                current.append(ch)
            }
            idx += 1
        }
        return finishPart() ? parts : nil
    }

    // MARK: - Directives & Inline Comments

    private static func isIgnoredDirective(_ lower: String) -> Bool {
        if lower == "end" { return true }
        let prefixes = [
            "classdef ", "classdef\t",
            "style ", "style\t",
            "linkstyle ", "linkstyle\t",
            "direction ", "direction\t",
            "class ", "class\t",
            "click ", "click\t",
            "acctitle", "accdescr",
        ]
        return prefixes.contains { lower.hasPrefix($0) }
    }

    private static func isStandaloneNodeStatement(_ trimmed: String) -> Bool {
        if !trimmed.contains(" ") && !trimmed.contains("\t") {
            return true
        }
        return trimmed.contains("[") || trimmed.contains("(") || trimmed.contains("{")
    }

    private static func stripInlineComment(_ line: String) -> String {
        let chars = Array(line)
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
            if ch == "%" && idx + 1 < chars.count && chars[idx + 1] == "%" {
                return String(chars[0..<idx]).trimmingCharacters(in: .whitespacesAndNewlines)
            }
            idx += 1
        }
        return line.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    // MARK: - Top-Level Arrow & Inline-Label Scanner

    private struct MatchedDirectArrow {
        let length: Int
        let isDashed: Bool
        let isThick: Bool
        let hasArrowhead: Bool
    }

    private struct MatchedInlineArrow {
        let endIndex: Int
        let isDashed: Bool
        let isThick: Bool
        let hasArrowhead: Bool
        let label: String
    }

    /// Scans all top-level Mermaid arrows (direct, pipe-labeled, and inline-labeled) outside quotes
    /// and node label brackets. Returns `nil` when the operator count exceeds `remaining`.
    private static func scanTopLevelArrows(
        in line: String,
        remaining: Int
    ) -> (segments: [String], ops: [ScannedArrowOp])? {
        let chars = Array(line)
        let count = chars.count
        var segments: [String] = []
        var ops: [ScannedArrowOp] = []

        var current = ""
        var quote: Character?
        var bracketDepth = 0
        var idx = 0
        var exhaustedSolidInline = false
        var exhaustedDottedInline = false
        var exhaustedThickInline = false

        while idx < count {
            let ch = chars[idx]
            if let activeQuote = quote {
                current.append(ch)
                if ch == "\\" && idx + 1 < count {
                    idx += 1
                    current.append(chars[idx])
                } else if ch == activeQuote {
                    quote = nil
                }
                idx += 1
                continue
            }

            if ch == "\"" || ch == "'" {
                quote = ch
                current.append(ch)
                idx += 1
                continue
            }

            if ch == "[" || ch == "(" || ch == "{" {
                bracketDepth += 1
                current.append(ch)
                idx += 1
                continue
            }
            if ch == "]" || ch == ")" || ch == "}" {
                bracketDepth = max(0, bracketDepth - 1)
                current.append(ch)
                idx += 1
                continue
            }

            if bracketDepth == 0 {
                if let inlineArrow = matchInlineLabeledArrow(
                    in: chars,
                    at: idx,
                    exhaustedSolid: &exhaustedSolidInline,
                    exhaustedDotted: &exhaustedDottedInline,
                    exhaustedThick: &exhaustedThickInline
                ) {
                    guard ops.count < remaining else { return nil }
                    segments.append(current.trimmingCharacters(in: .whitespaces))
                    current = ""
                    idx = inlineArrow.endIndex
                    ops.append(
                        ScannedArrowOp(
                            isDashed: inlineArrow.isDashed,
                            isThick: inlineArrow.isThick,
                            hasArrowhead: inlineArrow.hasArrowhead,
                            label: inlineArrow.label.isEmpty ? nil : inlineArrow.label
                        )
                    )
                    continue
                }

                if let directArrow = matchDirectArrow(in: chars, at: idx) {
                    guard ops.count < remaining else { return nil }
                    segments.append(current.trimmingCharacters(in: .whitespaces))
                    current = ""
                    idx += directArrow.length
                    while idx < count && chars[idx].isWhitespace {
                        idx += 1
                    }
                    var edgeLabel: String?
                    if idx < count && chars[idx] == "|" {
                        idx += 1
                        var rawLabel = ""
                        while idx < count && chars[idx] != "|" {
                            rawLabel.append(chars[idx])
                            idx += 1
                        }
                        if idx < count && chars[idx] == "|" {
                            idx += 1
                        }
                        let cleaned = normalizeLabel(rawLabel)
                        if !cleaned.isEmpty {
                            edgeLabel = cleaned
                        }
                    }
                    ops.append(
                        ScannedArrowOp(
                            isDashed: directArrow.isDashed,
                            isThick: directArrow.isThick,
                            hasArrowhead: directArrow.hasArrowhead,
                            label: edgeLabel
                        )
                    )
                    continue
                }
            }

            current.append(ch)
            idx += 1
        }

        segments.append(current.trimmingCharacters(in: .whitespaces))
        return (segments, ops)
    }

    private static func hasArrowPrefixBoundary(in chars: [Character], at pos: Int) -> Bool {
        guard pos > 0 else { return false }
        let prev = chars[pos - 1]
        return prev.isWhitespace || prev == "]" || prev == ")" || prev == "}" || prev == "\"" || prev == "'"
    }

    /// Matches inline-labeled arrows in guaranteed O(N) total work per statement:
    /// - Solid: `-- "예" -->`, `-- 예 -->`, `-- "label" ---`, `-- label --o`, `-- label --x`
    /// - Dotted: `-. "label" .->`, `-. label .->`, `-. "label" .-`
    /// - Thick: `== "label" ==>`, `== label ==>`, `== "label" ===`
    private static func matchInlineLabeledArrow(
        in chars: [Character],
        at pos: Int,
        exhaustedSolid: inout Bool,
        exhaustedDotted: inout Bool,
        exhaustedThick: inout Bool
    ) -> MatchedInlineArrow? {
        let count = chars.count
        guard pos + 5 <= count, hasArrowPrefixBoundary(in: chars, at: pos) else { return nil }

        enum Kind {
            case solid
            case dotted
            case thick
        }

        let kind: Kind
        if chars[pos] == "-" && chars[pos + 1] == "-" && chars[pos + 2].isWhitespace {
            guard !exhaustedSolid else { return nil }
            kind = .solid
        } else if chars[pos] == "-" && chars[pos + 1] == "." && chars[pos + 2].isWhitespace {
            guard !exhaustedDotted else { return nil }
            kind = .dotted
        } else if chars[pos] == "=" && chars[pos + 1] == "=" && chars[pos + 2].isWhitespace {
            guard !exhaustedThick else { return nil }
            kind = .thick
        } else {
            return nil
        }

        var cursor = pos + 2
        while cursor < count && chars[cursor].isWhitespace {
            cursor += 1
        }
        let labelStart = cursor
        var quote: Character?

        while cursor < count {
            let ch = chars[cursor]
            if let activeQuote = quote {
                if ch == "\\" && cursor + 1 < count {
                    cursor += 2
                    continue
                }
                if ch == activeQuote { quote = nil }
                cursor += 1
                continue
            }
            if ch == "\"" || ch == "'" {
                quote = ch
                cursor += 1
                continue
            }

            // Require whitespace before closing arrow token so hyphens inside unquoted labels aren't split.
            if cursor > labelStart && chars[cursor - 1].isWhitespace {
                switch kind {
                case .solid:
                    if let closeLen = matchSolidClosingArrow(in: chars, at: cursor) {
                        let rawLabel = String(chars[labelStart..<cursor])
                        return MatchedInlineArrow(
                            endIndex: cursor + closeLen.length,
                            isDashed: false,
                            isThick: false,
                            hasArrowhead: closeLen.hasArrowhead,
                            label: normalizeLabel(rawLabel)
                        )
                    }
                case .dotted:
                    if let closeLen = matchDottedClosingArrow(in: chars, at: cursor) {
                        let rawLabel = String(chars[labelStart..<cursor])
                        return MatchedInlineArrow(
                            endIndex: cursor + closeLen.length,
                            isDashed: true,
                            isThick: false,
                            hasArrowhead: closeLen.hasArrowhead,
                            label: normalizeLabel(rawLabel)
                        )
                    }
                case .thick:
                    if let closeLen = matchThickClosingArrow(in: chars, at: cursor) {
                        let rawLabel = String(chars[labelStart..<cursor])
                        return MatchedInlineArrow(
                            endIndex: cursor + closeLen.length,
                            isDashed: false,
                            isThick: true,
                            hasArrowhead: closeLen.hasArrowhead,
                            label: normalizeLabel(rawLabel)
                        )
                    }
                }
            }
            cursor += 1
        }

        // No closing arrow of this kind exists anywhere in the remainder of the statement.
        switch kind {
        case .solid: exhaustedSolid = true
        case .dotted: exhaustedDotted = true
        case .thick: exhaustedThick = true
        }
        return nil
    }

    private static func isArrowEndpointBoundary(in chars: [Character], after index: Int) -> Bool {
        let next = index + 1
        return next >= chars.count || chars[next].isWhitespace || chars[next] == "|"
    }

    private static func matchSolidClosingArrow(in chars: [Character], at pos: Int) -> (length: Int, hasArrowhead: Bool)? {
        let count = chars.count
        guard pos + 3 <= count, chars[pos] == "-", chars[pos + 1] == "-" else { return nil }
        var end = pos + 2
        while end < count && chars[end] == "-" {
            end += 1
        }
        if end < count {
            if chars[end] == ">" {
                return (end - pos + 1, true)
            }
            if (chars[end] == "o" || chars[end] == "x") && isArrowEndpointBoundary(in: chars, after: end) {
                return (end - pos + 1, true)
            }
        }
        if end - pos >= 3 {
            return (end - pos, false)
        }
        return nil
    }

    private static func matchDottedClosingArrow(in chars: [Character], at pos: Int) -> (length: Int, hasArrowhead: Bool)? {
        let count = chars.count
        guard pos + 2 <= count, chars[pos] == ".", chars[pos + 1] == "-" else { return nil }
        if pos + 3 <= count {
            if chars[pos + 2] == ">" {
                return (3, true)
            }
            if (chars[pos + 2] == "o" || chars[pos + 2] == "x") && isArrowEndpointBoundary(in: chars, after: pos + 2) {
                return (3, true)
            }
        }
        if pos + 2 == count || chars[pos + 2].isWhitespace {
            return (2, false)
        }
        return nil
    }

    private static func matchThickClosingArrow(in chars: [Character], at pos: Int) -> (length: Int, hasArrowhead: Bool)? {
        let count = chars.count
        guard pos + 3 <= count, chars[pos] == "=", chars[pos + 1] == "=" else { return nil }
        var end = pos + 2
        while end < count && chars[end] == "=" {
            end += 1
        }
        if end < count && chars[end] == ">" {
            return (end - pos + 1, true)
        }
        if end - pos >= 3 {
            return (end - pos, false)
        }
        return nil
    }

    /// Matches direct Mermaid arrows (`-.->`, `-..->`, `-.-`, `==>`, `===`, `<-->`, `-->`, `--->`, `---`, `--o`, `--x`).
    private static func matchDirectArrow(in chars: [Character], at pos: Int) -> MatchedDirectArrow? {
        let count = chars.count

        // Bidirectional dotted `<-.->`
        if pos + 5 <= count,
           chars[pos] == "<", chars[pos + 1] == "-", chars[pos + 2] == ".", chars[pos + 3] == "-", chars[pos + 4] == ">" {
            return MatchedDirectArrow(length: 5, isDashed: true, isThick: false, hasArrowhead: true)
        }
        // Dotted `-.->`, `-..->`, `-.-o`, `-.-x`, `-.-`, `-..-`
        if pos + 3 <= count, chars[pos] == "-", chars[pos + 1] == "." {
            var end = pos + 2
            while end < count && chars[end] == "." {
                end += 1
            }
            if end < count && chars[end] == "-" {
                end += 1
                if end < count {
                    if chars[end] == ">" {
                        return MatchedDirectArrow(length: end - pos + 1, isDashed: true, isThick: false, hasArrowhead: true)
                    }
                    if (chars[end] == "o" || chars[end] == "x") && isArrowEndpointBoundary(in: chars, after: end) {
                        return MatchedDirectArrow(length: end - pos + 1, isDashed: true, isThick: false, hasArrowhead: true)
                    }
                }
                return MatchedDirectArrow(length: end - pos, isDashed: true, isThick: false, hasArrowhead: false)
            }
        }
        // Bidirectional thick `<==>`
        if pos + 4 <= count,
           chars[pos] == "<", chars[pos + 1] == "=", chars[pos + 2] == "=", chars[pos + 3] == ">" {
            return MatchedDirectArrow(length: 4, isDashed: false, isThick: true, hasArrowhead: true)
        }
        // Thick `==>`, `===>`, `===`
        if pos + 3 <= count, chars[pos] == "=", chars[pos + 1] == "=" {
            var end = pos + 2
            while end < count && chars[end] == "=" {
                end += 1
            }
            if end < count && chars[end] == ">" {
                return MatchedDirectArrow(length: end - pos + 1, isDashed: false, isThick: true, hasArrowhead: true)
            }
            if end - pos >= 3 {
                return MatchedDirectArrow(length: end - pos, isDashed: false, isThick: true, hasArrowhead: false)
            }
        }
        // Bidirectional solid `<-->`
        if pos + 4 <= count,
           chars[pos] == "<", chars[pos + 1] == "-", chars[pos + 2] == "-", chars[pos + 3] == ">" {
            return MatchedDirectArrow(length: 4, isDashed: false, isThick: false, hasArrowhead: true)
        }
        // Solid `-->`, `--->`, `--o`, `--x`, `---`
        if pos + 3 <= count, chars[pos] == "-", chars[pos + 1] == "-" {
            var end = pos + 2
            while end < count && chars[end] == "-" {
                end += 1
            }
            if end < count {
                if chars[end] == ">" {
                    return MatchedDirectArrow(length: end - pos + 1, isDashed: false, isThick: false, hasArrowhead: true)
                }
                if (chars[end] == "o" || chars[end] == "x") && isArrowEndpointBoundary(in: chars, after: end) {
                    return MatchedDirectArrow(length: end - pos + 1, isDashed: false, isThick: false, hasArrowhead: true)
                }
            }
            if end - pos >= 3 {
                return MatchedDirectArrow(length: end - pos, isDashed: false, isThick: false, hasArrowhead: false)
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

    private static func parseNodeToken(_ raw: String) -> ParsedNodeToken {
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
                        return ParsedNodeToken(node: node, isExplicitDeclaration: true)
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
    private static func matchesOuterDelimiter(_ suffix: String, open: String, close: String) -> Bool {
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

    private static func normalizeLabel(_ raw: String) -> String {
        var text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.count >= 2 {
            if (text.hasPrefix("\"") && text.hasSuffix("\"")) || (text.hasPrefix("'") && text.hasSuffix("'")) {
                text = String(text.dropFirst().dropLast())
            }
        }
        text = text
            .replacingOccurrences(of: "\\\"", with: "\"")
            .replacingOccurrences(of: "\\'", with: "'")
            .replacingOccurrences(of: "<br/>", with: "\n", options: .caseInsensitive)
            .replacingOccurrences(of: "<br />", with: "\n", options: .caseInsensitive)
            .replacingOccurrences(of: "<br>", with: "\n", options: .caseInsensitive)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return text
    }
}
