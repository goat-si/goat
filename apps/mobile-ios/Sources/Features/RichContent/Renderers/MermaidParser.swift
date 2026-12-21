import Foundation


/// Pure-Swift Mermaid detector and structured offline parser (flowchart, sequence, state, class, ER, xychart).
/// Preserves chained edges (`A --> B --> C`), mixed XY series (`bar` + `line`), and flow direction,
/// and falls back cleanly to raw source when unsupported block constructs would otherwise be misrepresented.
public enum MermaidParser {
    // Keep the long sequence-message case supported. Check bytes before making
    // trimmed copies, line arrays or Character buffers, even for comment lines.
    private static let maxSourceBytes = 640 * 1024
    private static let maxStatements = 1_024
    private static let maxFlowNodes = 128
    private static let maxFlowEdges = 256

    public static func parse(_ rawSource: String) -> ParsedMermaidDiagram {
        guard rawSource.utf8.count <= maxSourceBytes else {
            return ParsedMermaidDiagram(diagramType: .unknown, rawSource: rawSource, isFallback: true)
        }
        let trimmed = rawSource.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return ParsedMermaidDiagram(diagramType: .unknown, rawSource: rawSource, isFallback: true)
        }

        let cleanLines = strippedLines(from: trimmed)
        guard let rawFirstLine = cleanLines.first else {
            return ParsedMermaidDiagram(diagramType: .unknown, rawSource: rawSource, isFallback: true)
        }

        // Preserve any semicolon-separated statements on the directive header line (e.g. `flowchart LR; A --> B;`).
        guard let headerParts = splitTopLevelStatements(rawFirstLine, separator: ";", limit: maxStatements + 1),
              let firstLine = headerParts.first else {
            return ParsedMermaidDiagram(diagramType: .unknown, rawSource: rawSource, isFallback: true)
        }
        let headerLower = firstLine.lowercased()
        let bodyLines = Array(headerParts.dropFirst()) + Array(cleanLines.dropFirst())

        if headerLower.hasPrefix("flowchart") || headerLower.hasPrefix("graph") {
            let direction = parseDirection(from: firstLine)
            let (nodes, edges, unsupported) = parseFlowchart(lines: bodyLines)
            return ParsedMermaidDiagram(
                diagramType: .flowchart,
                direction: direction,
                nodes: nodes,
                edges: edges,
                rawSource: rawSource,
                isFallback: unsupported || (nodes.isEmpty && edges.isEmpty)
            )
        }

        if headerLower.hasPrefix("sequencediagram") {
            let (participants, messages, unsupported) = parseSequence(lines: bodyLines)
            return ParsedMermaidDiagram(
                diagramType: .sequence,
                participants: participants,
                sequenceMessages: messages,
                rawSource: rawSource,
                isFallback: unsupported || (participants.isEmpty && messages.isEmpty)
            )
        }

        if headerLower.hasPrefix("statediagram") {
            let (nodes, edges, unsupported) = parseStateDiagram(lines: bodyLines)
            return ParsedMermaidDiagram(
                diagramType: .state,
                nodes: nodes,
                edges: edges,
                rawSource: rawSource,
                isFallback: unsupported || (nodes.isEmpty && edges.isEmpty)
            )
        }

        if headerLower.hasPrefix("classdiagram") {
            let (nodes, edges) = parseClassDiagram(lines: bodyLines)
            return ParsedMermaidDiagram(
                diagramType: .classDiagram,
                nodes: nodes,
                edges: edges,
                rawSource: rawSource,
                isFallback: nodes.isEmpty && edges.isEmpty
            )
        }

        if headerLower.hasPrefix("erdiagram") {
            let (nodes, edges) = parseERDiagram(lines: bodyLines)
            return ParsedMermaidDiagram(
                diagramType: .erDiagram,
                nodes: nodes,
                edges: edges,
                rawSource: rawSource,
                isFallback: nodes.isEmpty && edges.isEmpty
            )
        }

        if headerLower.hasPrefix("xychart") {
            let (title, labels, series) = parseXYChart(lines: bodyLines)
            return ParsedMermaidDiagram(
                diagramType: .xyChart,
                title: title,
                xyLabels: labels,
                xySeries: series,
                rawSource: rawSource,
                isFallback: series.isEmpty
            )
        }

        return ParsedMermaidDiagram(
            diagramType: .unknown,
            rawSource: rawSource,
            isFallback: true
        )
    }

    private static func strippedLines(from source: String) -> [String] {
        let rawLines = source
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
            .components(separatedBy: "\n")

        var result: [String] = []
        var inFrontmatter = false
        var sawNonEmpty = false

        for rawLine in rawLines {
            let trimmed = rawLine.trimmingCharacters(in: .whitespaces)
            if trimmed.isEmpty { continue }
            if !sawNonEmpty && trimmed == "---" {
                inFrontmatter = true
                sawNonEmpty = true
                continue
            }
            if inFrontmatter {
                if trimmed == "---" {
                    inFrontmatter = false
                }
                continue
            }
            sawNonEmpty = true
            if trimmed.hasPrefix("%%") { continue }
            result.append(trimmed)
        }
        return result
    }

    private static func parseDirection(from header: String) -> MermaidFlowDirection {
        let tokens = header.split(whereSeparator: \.isWhitespace).map { $0.uppercased() }
        if tokens.count >= 2 {
            switch tokens[1] {
            case "LR": return .leftRight
            case "RL": return .rightLeft
            case "BT": return .bottomTop
            case "TD", "TB": return .topDown
            default: break
            }
        }
        return .topDown
    }

    /// Parses flowchart statements using quote- and bracket-aware scanning:
    /// - Splits semicolon-separated statements (`A --> B; B --> C`).
    /// - Ignores arrow sequences inside quoted labels or node brackets (`A["foo --> bar"] --> B`).
    /// - Expands chained arrows (`A --> B --> C`) sequentially without dropping links.
    private static func parseFlowchart(lines: [String]) -> ([MermaidNode], [MermaidEdge], Bool) {
        var nodesByID: [String: MermaidNode] = [:]
        var nodeOrder: [String] = []
        var edges: [MermaidEdge] = []
        var hasUnsupportedBlock = false

        func register(_ node: MermaidNode) -> Bool {
            if let existing = nodesByID[node.id] {
                if existing.label == existing.id && node.label != node.id {
                    nodesByID[node.id] = node
                }
            } else {
                guard nodesByID.count < maxFlowNodes else { return false }
                nodesByID[node.id] = node
                nodeOrder.append(node.id)
            }
            return true
        }

        // Repeated declarations of one ID consume work but no new nodes.
        var statements: [String] = []
        for line in lines {
            guard let parts = splitTopLevelStatements(line, separator: ";", limit: maxStatements - statements.count) else {
                return ([], [], true)
            }
            statements.append(contentsOf: parts)
        }

        for line in statements {
            let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            let lower = trimmed.lowercased()
            if lower.hasPrefix("subgraph") {
                hasUnsupportedBlock = true
                continue
            }
            if lower == "end" || lower.hasPrefix("classdef ") || lower.hasPrefix("style ") || lower.hasPrefix("linkstyle ") || lower.hasPrefix("direction ") {
                continue
            }

            guard let tokenized = scanTopLevelArrows(in: trimmed, remaining: maxFlowEdges - edges.count) else {
                return ([], [], true)
            }
            if !tokenized.ops.isEmpty {
                guard tokenized.segments.count == tokenized.ops.count + 1 else { continue }
                for step in 0..<tokenized.ops.count {
                    // Each occurrence counts, even when IDs repeat. Check the entire
                    // Cartesian product without multiplying or constructing any edges.
                    let remaining = maxFlowEdges - edges.count
                    guard let lhsGroup = splitTopLevelStatements(tokenized.segments[step], separator: "&", limit: remaining),
                          !lhsGroup.isEmpty,
                          let rhsGroup = splitTopLevelStatements(tokenized.segments[step + 1], separator: "&", limit: remaining / lhsGroup.count),
                          !rhsGroup.isEmpty else {
                        return ([], [], true)
                    }
                    // Preserve encounter order: first left, all rights, then the remaining lefts.
                    let leftNodes = lhsGroup.map(parseNodeToken)
                    let rightNodes = rhsGroup.map(parseNodeToken)
                    guard register(leftNodes[0]), rightNodes.allSatisfy(register),
                          leftNodes.dropFirst().allSatisfy(register) else { return ([], [], true) }
                    for leftNode in leftNodes {
                        for rightNode in rightNodes {
                            edges.append(
                                MermaidEdge(
                                    id: "edge-\(edges.count)",
                                    fromID: leftNode.id,
                                    toID: rightNode.id,
                                    label: tokenized.ops[step].label,
                                    isDashed: tokenized.ops[step].isDashed
                                )
                            )
                        }
                    }
                }
            } else if !trimmed.contains(" ") || trimmed.contains("[") || trimmed.contains("(") || trimmed.contains("{") {
                let node = parseNodeToken(trimmed)
                if !node.id.isEmpty, !register(node) { return ([], [], true) }
            }
        }

        let orderedNodes = nodeOrder.compactMap { nodesByID[$0] }
        return (orderedNodes, edges, hasUnsupportedBlock)
    }

    private struct ScannedArrowOp {
        let isDashed: Bool
        let label: String?
    }

    /// Scans arrow operators (`-.->`, `-->`, `==>`, `---`) ONLY when outside quotes and node label brackets.
    private static func scanTopLevelArrows(in line: String, remaining: Int) -> (segments: [String], ops: [ScannedArrowOp])? {
        let chars = Array(line)
        let count = chars.count
        var segments: [String] = []
        var ops: [ScannedArrowOp] = []

        var current = ""
        var quote: Character?
        var bracketDepth = 0
        var idx = 0

        func matchOperator(at pos: Int) -> (length: Int, isDashed: Bool)? {
            if pos + 4 <= count, chars[pos] == "-", chars[pos + 1] == ".", chars[pos + 2] == "-", chars[pos + 3] == ">" {
                return (4, true)
            }
            if pos + 3 <= count, chars[pos] == "-", chars[pos + 1] == "-", chars[pos + 2] == ">" {
                return (3, false)
            }
            if pos + 3 <= count, chars[pos] == "=", chars[pos + 1] == "=", chars[pos + 2] == ">" {
                return (3, false)
            }
            if pos + 3 <= count, chars[pos] == "-", chars[pos + 1] == "-", chars[pos + 2] == "-" {
                return (3, false)
            }
            return nil
        }

        while idx < count {
            let ch = chars[idx]
            if let q = quote {
                current.append(ch)
                if ch == "\\" && idx + 1 < count {
                    idx += 1
                    current.append(chars[idx])
                } else if ch == q {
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

            if bracketDepth == 0, let matched = matchOperator(at: idx) {
                guard ops.count < remaining else { return nil }
                segments.append(current.trimmingCharacters(in: .whitespaces))
                current = ""
                idx += matched.length
                while idx < count && chars[idx].isWhitespace {
                    idx += 1
                }
                var edgeLabel: String?
                if idx < count && chars[idx] == "|" {
                    idx += 1
                    var lbl = ""
                    while idx < count && chars[idx] != "|" {
                        lbl.append(chars[idx])
                        idx += 1
                    }
                    if idx < count && chars[idx] == "|" {
                        idx += 1
                    }
                    let cleaned = lbl.trimmingCharacters(in: .whitespaces)
                    if !cleaned.isEmpty {
                        edgeLabel = cleaned
                    }
                }
                ops.append(ScannedArrowOp(isDashed: matched.isDashed, label: edgeLabel))
                continue
            }

            current.append(ch)
            idx += 1
        }

        segments.append(current.trimmingCharacters(in: .whitespaces))
        return (segments, ops)
    }

    /// Stop at the first excess nonempty part, before materializing the rest of a wide group.
    private static func splitTopLevelStatements(_ raw: String, separator: Character, limit: Int) -> [String]? {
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
            if let q = quote {
                current.append(ch)
                if ch == "\\" && idx + 1 < chars.count {
                    idx += 1
                    current.append(chars[idx])
                } else if ch == q {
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
            if ch == "[" || ch == "(" || ch == "{" { depth += 1 }
            else if ch == "]" || ch == ")" || ch == "}" { depth = max(0, depth - 1) }

            if ch == separator && depth == 0 {
                guard finishPart() else { return nil }
            } else {
                current.append(ch)
            }
            idx += 1
        }
        return finishPart() ? parts : nil
    }

    private static let nodeShapeRegexes: [(regex: NSRegularExpression, shape: MermaidNodeShape)] = [
        (#"^([A-Za-z0-9_.-]+)\(\[([^\]]+)\]\)$"#, .stadium),
        (#"^([A-Za-z0-9_.-]+)\(\(([^)]+)\)\)$"#, .circle),
        (#"^([A-Za-z0-9_.-]+)\[([^\]]+)\]$"#, .rectangle),
        (#"^([A-Za-z0-9_.-]+)\(([^)]+)\)$"#, .rounded),
        (#"^([A-Za-z0-9_.-]+)\{([^}]+)\}$"#, .diamond),
    ].compactMap { pattern, shape in
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return nil }
        return (regex, shape)
    }

    private static let stateTransitionRegex = try? NSRegularExpression(
        pattern: #"^(\[\*\]|[A-Za-z0-9_.-]+)\s*-->\s*(\[\*\]|[A-Za-z0-9_.-]+)(?:\s*:\s*(.+))?$"#
    )

    private static let classRelationRegex = try? NSRegularExpression(
        pattern: #"^([A-Za-z0-9_]+)\s*(<\|\-\-|\*\-\-|o\-\-|\-\->|\.\.>|\-\-)\s*([A-Za-z0-9_]+)(?:\s*:\s*(.+))?$"#
    )

    private static let erRelationRegex = try? NSRegularExpression(
        pattern: #"^([A-Za-z0-9_-]+)\s+([|o}\]{]+[\-\.]+[|o}\]{]+)\s+([A-Za-z0-9_-]+)(?:\s*:\s*(.+))?$"#
    )

    private static func parseNodeToken(_ raw: String) -> MermaidNode {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: ";"))

        for (regex, shape) in nodeShapeRegexes {
            if let match = regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)),
               let idRange = Range(match.range(at: 1), in: trimmed),
               let labelRange = Range(match.range(at: 2), in: trimmed) {
                let id = String(trimmed[idRange])
                let label = String(trimmed[labelRange])
                    .trimmingCharacters(in: CharacterSet(charactersIn: "\"' "))
                return MermaidNode(id: id, label: label.isEmpty ? id : label, shape: shape)
            }
        }

        let cleanID = trimmed.trimmingCharacters(in: CharacterSet(charactersIn: "\"' "))
        return MermaidNode(id: cleanID, label: cleanID, shape: .rectangle)
    }

    private static func parseSequence(lines: [String]) -> ([String], [MermaidSequenceMessage], Bool) {
        var participants: [String] = []
        var messages: [MermaidSequenceMessage] = []
        var hasUnsupportedBlock = false

        func addParticipant(_ name: String) {
            let trimmed = name.trimmingCharacters(in: .whitespaces)
            guard !trimmed.isEmpty, !participants.contains(trimmed) else { return }
            participants.append(trimmed)
        }

        for line in lines {
            let lower = line.lowercased()
            if lower.hasPrefix("alt ") || lower.hasPrefix("opt ") || lower.hasPrefix("loop ") || lower.hasPrefix("par ") || lower.hasPrefix("rect ") || lower.hasPrefix("critical ") {
                hasUnsupportedBlock = true
                continue
            }
            if lower.hasPrefix("participant ") || lower.hasPrefix("actor ") {
                let rest = line.split(maxSplits: 1, whereSeparator: \.isWhitespace).dropFirst().first.map(String.init) ?? ""
                let aliasParts = rest.components(separatedBy: " as ")
                addParticipant(aliasParts.first ?? rest)
                continue
            }
            // ^([^:\-\s]+)\s*(-->>|->>|-->|->)\s*([^:\-\s]+)\s*:\s*(.+)$ as a scan: the regex ran out of ICU's
            // backtracking stack on a long line and dropped the message.
            var counter = MarkdownScanCounter()
            if let match = RichLineScanners.sequenceMessage(in: line, counter: &counter) {
                let sender = match.sender.trimmingCharacters(in: .whitespaces)
                let op = match.arrow
                let receiver = match.receiver.trimmingCharacters(in: .whitespaces)
                let label = match.label.trimmingCharacters(in: .whitespaces)
                addParticipant(sender)
                addParticipant(receiver)
                messages.append(
                    MermaidSequenceMessage(
                        id: "seq-\(messages.count)",
                        sender: sender,
                        receiver: receiver,
                        label: label,
                        isDashed: op.hasPrefix("--")
                    )
                )
            }
        }

        return (participants, messages, hasUnsupportedBlock)
    }

    private static func parseStateDiagram(lines: [String]) -> ([MermaidNode], [MermaidEdge], Bool) {
        var nodesByID: [String: MermaidNode] = [:]
        var order: [String] = []
        var edges: [MermaidEdge] = []
        var hasUnsupportedBlock = false

        func registerState(_ raw: String) -> String {
            let id = raw == "[*]" ? "Start/End" : raw
            if nodesByID[id] == nil {
                nodesByID[id] = MermaidNode(id: id, label: id, shape: raw == "[*]" ? .circle : .rounded)
                order.append(id)
            }
            return id
        }

        let regex = stateTransitionRegex

        for line in lines {
            if line.contains("{") {
                hasUnsupportedBlock = true
                continue
            }
            if let regex,
               let match = regex.firstMatch(in: line, range: NSRange(line.startIndex..., in: line)),
               let fromRange = Range(match.range(at: 1), in: line),
               let toRange = Range(match.range(at: 2), in: line) {
                let fromID = registerState(String(line[fromRange]))
                let toID = registerState(String(line[toRange]))
                var label: String?
                if match.range(at: 3).location != NSNotFound, let lblRange = Range(match.range(at: 3), in: line) {
                    label = String(line[lblRange]).trimmingCharacters(in: .whitespaces)
                }
                edges.append(MermaidEdge(id: "state-\(edges.count)", fromID: fromID, toID: toID, label: label))
            }
        }

        return (order.compactMap { nodesByID[$0] }, edges, hasUnsupportedBlock)
    }

    private static func parseClassDiagram(lines: [String]) -> ([MermaidNode], [MermaidEdge]) {
        var nodesByID: [String: MermaidNode] = [:]
        var order: [String] = []
        var edges: [MermaidEdge] = []

        func registerClass(_ name: String) {
            let trimmed = name.trimmingCharacters(in: .whitespaces)
            guard !trimmed.isEmpty, nodesByID[trimmed] == nil else { return }
            nodesByID[trimmed] = MermaidNode(id: trimmed, label: trimmed, shape: .rectangle)
            order.append(trimmed)
        }

        let relRegex = classRelationRegex

        for line in lines {
            if let relRegex,
               let match = relRegex.firstMatch(in: line, range: NSRange(line.startIndex..., in: line)),
               let leftRange = Range(match.range(at: 1), in: line),
               let opRange = Range(match.range(at: 2), in: line),
               let rightRange = Range(match.range(at: 3), in: line) {
                let left = String(line[leftRange])
                let op = String(line[opRange])
                let right = String(line[rightRange])
                var label: String?
                if match.range(at: 4).location != NSNotFound, let lblRange = Range(match.range(at: 4), in: line) {
                    label = String(line[lblRange]).trimmingCharacters(in: .whitespaces)
                }
                registerClass(left)
                registerClass(right)
                edges.append(
                    MermaidEdge(
                        id: "cls-\(edges.count)",
                        fromID: left,
                        toID: right,
                        label: label ?? op,
                        isDashed: op.contains(".")
                    )
                )
            } else if line.hasPrefix("class ") {
                let name = line.dropFirst(6).split(whereSeparator: { $0.isWhitespace || $0 == "{" }).first.map(String.init) ?? ""
                registerClass(name)
            } else if line.contains(":") {
                let name = line.split(separator: ":", maxSplits: 1).first.map(String.init) ?? ""
                registerClass(name)
            }
        }

        return (order.compactMap { nodesByID[$0] }, edges)
    }

    private static func parseERDiagram(lines: [String]) -> ([MermaidNode], [MermaidEdge]) {
        var nodesByID: [String: MermaidNode] = [:]
        var order: [String] = []
        var edges: [MermaidEdge] = []

        func registerEntity(_ name: String) {
            let trimmed = name.trimmingCharacters(in: .whitespaces)
            guard !trimmed.isEmpty, nodesByID[trimmed] == nil else { return }
            nodesByID[trimmed] = MermaidNode(id: trimmed, label: trimmed, shape: .rectangle)
            order.append(trimmed)
        }

        let erRegex = erRelationRegex

        for line in lines {
            if let erRegex,
               let match = erRegex.firstMatch(in: line, range: NSRange(line.startIndex..., in: line)),
               let leftRange = Range(match.range(at: 1), in: line),
               let relRange = Range(match.range(at: 2), in: line),
               let rightRange = Range(match.range(at: 3), in: line) {
                let left = String(line[leftRange])
                let rel = String(line[relRange])
                let right = String(line[rightRange])
                var label: String?
                if match.range(at: 4).location != NSNotFound, let lblRange = Range(match.range(at: 4), in: line) {
                    label = String(line[lblRange]).trimmingCharacters(in: CharacterSet(charactersIn: "\"' "))
                }
                registerEntity(left)
                registerEntity(right)
                edges.append(
                    MermaidEdge(
                        id: "er-\(edges.count)",
                        fromID: left,
                        toID: right,
                        label: label ?? rel,
                        isDashed: rel.contains(".")
                    )
                )
            }
        }

        return (order.compactMap { nodesByID[$0] }, edges)
    }

    /// Parses all `bar [...]` and `line [...]` series without overwriting earlier series.
    private static func parseXYChart(lines: [String]) -> (String?, [String], [MermaidXYSeries]) {
        var title: String?
        var labels: [String] = []
        var series: [MermaidXYSeries] = []

        for line in lines {
            let lower = line.lowercased()
            if lower.hasPrefix("title ") {
                title = String(line.dropFirst(6)).trimmingCharacters(in: CharacterSet(charactersIn: "\"' "))
            } else if lower.hasPrefix("x-axis"), let bracket = extractBracketList(from: line) {
                labels = bracket.map { $0.trimmingCharacters(in: CharacterSet(charactersIn: "\"' ")) }
            } else if lower.hasPrefix("bar"), let bracket = extractBracketList(from: line) {
                let values = bracket.compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }.filter(\.isFinite)
                if !values.isEmpty {
                    series.append(MermaidXYSeries(id: "xy-\(series.count)", kind: .bar, values: values))
                }
            } else if lower.hasPrefix("line"), let bracket = extractBracketList(from: line) {
                let values = bracket.compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }.filter(\.isFinite)
                if !values.isEmpty {
                    series.append(MermaidXYSeries(id: "xy-\(series.count)", kind: .line, values: values))
                }
            }
        }

        let maxCount = series.map(\.values.count).max() ?? 0
        if labels.count < maxCount {
            for idx in labels.count..<maxCount {
                labels.append("#\(idx + 1)")
            }
        }
        return (title, labels, series)
    }

    private static func extractBracketList(from line: String) -> [String]? {
        guard let open = line.firstIndex(of: "["),
              let close = line[open...].firstIndex(of: "]"),
              open < close else {
            return nil
        }
        let inner = line[line.index(after: open)..<close]
        return inner.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
    }
}
