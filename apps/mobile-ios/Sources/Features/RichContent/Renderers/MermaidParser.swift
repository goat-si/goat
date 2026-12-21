import Foundation

/// Pure-Swift Mermaid detector and structured offline parser (flowchart, sequence, state, class, ER, xychart).
/// Delegates flowchart/graph parsing to `MermaidGraphParser` for full Unicode/Korean label and
/// inline-labeled arrow coverage, preserves sequence/state/class/ER/xychart support, and falls back
/// cleanly to raw source when unsupported block constructs or size budgets are exceeded.
public enum MermaidParser {
    // Keep the long sequence-message case supported. Check bytes before making
    // trimmed copies, line arrays or Character buffers, even for comment lines.
    private static let maxSourceBytes = 640 * 1024
    static let maxSequenceParticipants = 64
    static let maxSequenceMessages = 256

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
        guard let headerParts = MermaidGraphParser.splitTopLevelStatements(
            rawFirstLine,
            separator: ";",
            limit: MermaidGraphParser.maxStatements + 1
        ),
              let firstLine = headerParts.first
        else {
            return ParsedMermaidDiagram(diagramType: .unknown, rawSource: rawSource, isFallback: true)
        }
        let headerLower = firstLine.lowercased()
        let bodyLines = Array(headerParts.dropFirst()) + Array(cleanLines.dropFirst())

        if headerLower.hasPrefix("flowchart") || headerLower.hasPrefix("graph") {
            let direction = parseDirection(from: firstLine)
            let parsed = MermaidGraphParser.parseFlowchart(lines: bodyLines)
            return ParsedMermaidDiagram(
                diagramType: .flowchart,
                direction: direction,
                nodes: parsed.nodes,
                edges: parsed.edges,
                rawSource: rawSource,
                isFallback: parsed.hasUnsupportedBlock || (parsed.nodes.isEmpty && parsed.edges.isEmpty)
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
            let (direction, nodes, edges, unsupported) = parseStateDiagram(lines: bodyLines)
            return ParsedMermaidDiagram(
                diagramType: .state,
                direction: direction,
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

    private static let stateTransitionRegex = try? NSRegularExpression(
        pattern: #"^(\[\*\]|[^\s:\-\{][^\s:\{]*?)\s*-->\s*(\[\*\]|[^\s:\{]+?)(?:\s*:\s*(.+))?$"#
    )

    private static let classRelationRegex = try? NSRegularExpression(
        pattern: #"^([A-Za-z0-9_]+)\s*(<\|\-\-|\*\-\-|o\-\-|\-\->|\.\.>|\-\-)\s*([A-Za-z0-9_]+)(?:\s*:\s*(.+))?$"#
    )

    private static let erRelationRegex = try? NSRegularExpression(
        pattern: #"^([A-Za-z0-9_-]+)\s+([|o}\]{]+[\-\.]+[|o}\]{]+)\s+([A-Za-z0-9_-]+)(?:\s*:\s*(.+))?$"#
    )

    private static func parseSequence(lines: [String]) -> ([String], [MermaidSequenceMessage], Bool) {
        var participants: [String] = []
        var participantSet: Set<String> = []
        var messages: [MermaidSequenceMessage] = []
        var hasUnsupportedBlock = false

        func addParticipant(_ name: String) -> Bool {
            let trimmed = name.trimmingCharacters(in: .whitespaces)
            guard !trimmed.isEmpty else { return true }
            if participantSet.contains(trimmed) { return true }
            guard participants.count < maxSequenceParticipants else { return false }
            participantSet.insert(trimmed)
            participants.append(trimmed)
            return true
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
                if !addParticipant(aliasParts.first ?? rest) {
                    return ([], [], true)
                }
                continue
            }
            // ^([^:\-\s]+)\s*(-->>|->>|-->|->)\s*([^:\-\s]+)\s*:\s*(.+)$ as a scan: the regex ran out of ICU's
            // backtracking stack on a long line and dropped the message.
            var counter = MarkdownScanCounter()
            if let match = RichLineScanners.sequenceMessage(in: line, counter: &counter) {
                guard messages.count < maxSequenceMessages else {
                    return ([], [], true)
                }
                let sender = match.sender.trimmingCharacters(in: .whitespaces)
                let op = match.arrow
                let receiver = match.receiver.trimmingCharacters(in: .whitespaces)
                let label = match.label.trimmingCharacters(in: .whitespaces)
                guard addParticipant(sender), addParticipant(receiver) else {
                    return ([], [], true)
                }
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

    private static func parseStateDiagram(lines: [String]) -> (MermaidFlowDirection, [MermaidNode], [MermaidEdge], Bool) {
        var direction: MermaidFlowDirection = .topDown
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
            let lower = line.lowercased()
            if lower.hasPrefix("direction ") {
                direction = parseDirection(from: line)
                continue
            }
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

        return (direction, order.compactMap { nodesByID[$0] }, edges, hasUnsupportedBlock)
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
              open < close
        else {
            return nil
        }
        let inner = line[line.index(after: open)..<close]
        return inner.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
    }
}
