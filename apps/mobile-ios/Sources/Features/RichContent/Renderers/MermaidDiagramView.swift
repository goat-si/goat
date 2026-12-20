import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Mermaid Diagram Types & Theme Variables (RN MermaidCodeBlock Parity)

/// Supported Mermaid diagram families matching `DESIGN.md` and RN `MermaidCodeBlock.tsx`.
public enum MermaidDiagramType: String, Sendable, Equatable, Hashable, CaseIterable {
    case flowchart
    case sequence
    case state
    case classDiagram
    case erDiagram
    case xyChart
    case unknown

    public var displayName: String {
        switch self {
        case .flowchart: return "Flowchart"
        case .sequence: return "Sequence"
        case .state: return "State"
        case .classDiagram: return "Class"
        case .erDiagram: return "ER Diagram"
        case .xyChart: return "XY Chart"
        case .unknown: return "Diagram"
        }
    }
}

/// Flow direction parsed from `flowchart TD|LR|BT|RL` or `graph ...`.
public enum MermaidFlowDirection: String, Sendable, Equatable, Hashable {
    case topDown = "TD"
    case leftRight = "LR"
    case bottomTop = "BT"
    case rightLeft = "RL"

    public var isHorizontal: Bool {
        self == .leftRight || self == .rightLeft
    }
}

/// Visual shape hint for a flowchart/state node.
public enum MermaidNodeShape: Sendable, Equatable, Hashable {
    case rectangle
    case rounded
    case diamond
    case circle
    case stadium
}

public struct MermaidNode: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let shape: MermaidNodeShape

    public init(id: String, label: String, shape: MermaidNodeShape = .rectangle) {
        self.id = id
        self.label = label
        self.shape = shape
    }
}

public struct MermaidEdge: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let fromID: String
    public let toID: String
    public let label: String?
    public let isDashed: Bool

    public init(id: String, fromID: String, toID: String, label: String? = nil, isDashed: Bool = false) {
        self.id = id
        self.fromID = fromID
        self.toID = toID
        self.label = label
        self.isDashed = isDashed
    }
}

public struct MermaidSequenceMessage: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let sender: String
    public let receiver: String
    public let label: String
    public let isDashed: Bool

    public init(id: String, sender: String, receiver: String, label: String, isDashed: Bool = false) {
        self.id = id
        self.sender = sender
        self.receiver = receiver
        self.label = label
        self.isDashed = isDashed
    }
}

public enum MermaidXYSeriesKind: String, Sendable, Equatable, Hashable {
    case bar
    case line
}

public struct MermaidXYSeries: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let kind: MermaidXYSeriesKind
    public let values: [Double]

    public init(id: String, kind: MermaidXYSeriesKind, values: [Double]) {
        self.id = id
        self.kind = kind
        self.values = values
    }
}

/// Parsed offline Mermaid representation supporting native vector preview and graceful fallback.
public struct ParsedMermaidDiagram: Sendable, Equatable {
    public let diagramType: MermaidDiagramType
    public let direction: MermaidFlowDirection
    public let title: String?
    public let nodes: [MermaidNode]
    public let edges: [MermaidEdge]
    public let participants: [String]
    public let sequenceMessages: [MermaidSequenceMessage]
    public let xyLabels: [String]
    public let xySeries: [MermaidXYSeries]
    public let rawSource: String
    public let isFallback: Bool

    /// Convenience accessor for the first XY series values.
    public var xyValues: [Double] {
        xySeries.first?.values ?? []
    }

    public init(
        diagramType: MermaidDiagramType,
        direction: MermaidFlowDirection = .topDown,
        title: String? = nil,
        nodes: [MermaidNode] = [],
        edges: [MermaidEdge] = [],
        participants: [String] = [],
        sequenceMessages: [MermaidSequenceMessage] = [],
        xyLabels: [String] = [],
        xySeries: [MermaidXYSeries] = [],
        rawSource: String,
        isFallback: Bool
    ) {
        self.diagramType = diagramType
        self.direction = direction
        self.title = title
        self.nodes = nodes
        self.edges = edges
        self.participants = participants
        self.sequenceMessages = sequenceMessages
        self.xyLabels = xyLabels
        self.xySeries = xySeries
        self.rawSource = rawSource
        self.isFallback = isFallback
    }
}

/// Payload delivered when the user taps the fullscreen expand button on a Mermaid card.
public struct MermaidExpandPayload: Sendable, Equatable {
    public let diagramType: MermaidDiagramType
    public let source: String
    public let preRenderedSVG: String?

    public init(diagramType: MermaidDiagramType, source: String, preRenderedSVG: String? = nil) {
        self.diagramType = diagramType
        self.source = source
        self.preRenderedSVG = preRenderedSVG
    }
}

/// Exact RN `MermaidCodeBlock.tsx` Pele CSS theme variables mapped to `GoatColorPalette`.
public enum MermaidThemeVariables {
    public static func variables(for palette: GoatColorPalette) -> [String: String] {
        [
            "--pele-bg": palette.card.hexString,
            "--pele-fg": palette.foreground.hexString,
            "--pele-muted": palette.foregroundMuted.hexString,
            "--pele-line": palette.iconMuted.hexString,
            "--pele-surface": palette.recessedTray.hexString,
            "--pele-surface-alt": palette.groupedCard.hexString,
            "--pele-border": palette.border.hexString,
            "--pele-accent": palette.focus.hexString,
            "--pele-font": "Helvetica",
            "--pele-font-mono": "Menlo",
        ]
    }
}

// MARK: - Mermaid Parser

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

// MARK: - MermaidDiagramView

/// Native SwiftUI Mermaid diagram renderer matching RN `MermaidCodeBlock.tsx`:
/// - Supports flowchart, sequence, state, class, ER, and xychart diagrams.
/// - Diagram / Source toggle, Copy source button, Fullscreen expand callback.
/// - Renders pre-rendered SVG through hardened `LiveHtmlWebView(mode: .svg, chromeStyle: .embedded, fullscreen: false)`
///   so inline SVGs still obey `GoatWebViewLRUPolicy` (`2/1/0`), or crisp offline vector preview with graceful fallback.
public struct MermaidDiagramView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    public let source: String
    public let preRenderedSVG: String?
    public let slotID: String?
    public let onExpand: ((MermaidExpandPayload) -> Void)?

    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @State private var showSource: Bool = false
    @State private var didCopy: Bool = false
    @State private var expandedDiagram: URL?
    @Environment(\.goatHaptics) private var haptics

    public init(
        source: String,
        preRenderedSVG: String? = nil,
        slotID: String? = nil,
        onExpand: ((MermaidExpandPayload) -> Void)? = nil
    ) {
        self.source = source
        self.preRenderedSVG = preRenderedSVG
        self.slotID = slotID
        self.onExpand = onExpand
    }

    public var body: some View {
        let parsed = MermaidParser.parse(source)

        VStack(alignment: .leading, spacing: 0) {
            headerBar(parsed: parsed)

            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)

            Group {
                if showSource {
                    sourceCodeView
                } else if let preRenderedSVG, !preRenderedSVG.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    LiveHtmlWebView(
                        fragment: themedSVG(preRenderedSVG),
                        mode: .svg,
                        chromeStyle: .embedded,
                        title: "Mermaid · \(parsed.diagramType.displayName)",
                        slotID: slotID,
                        minHeight: 120,
                        maxHeight: 420,
                        fullscreen: false
                    )
                } else if !parsed.isFallback {
                    // RN opens the diagram full screen on tap (MermaidCodeBlock.tsx:153-198).
                    Button {
                        haptics?.selectionTick()
                        expandedDiagram = MermaidDiagramExport.png(offlineDiagramPreview(parsed: parsed), palette: palette, colorScheme: colorScheme)
                    } label: {
                        offlineDiagramPreview(parsed: parsed).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Mermaid diagram")
                    .accessibilityHint("Opens the diagram full screen")
                    .threadMediaViewer(
                        isPresented: Binding(get: { expandedDiagram != nil }, set: {
                            guard !$0 else { return }
                            if let expandedDiagram { MermaidDiagramExport.discard(expandedDiagram) }
                            expandedDiagram = nil
                        }),
                        items: expandedDiagram.map { [MermaidDiagramExport.viewerItem($0)] } ?? [], index: 0,
                        loader: ThreadMediaLoader(loadWorkspace: nil)
                    )
                } else {
                    fallbackPreview(parsed: parsed)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(accessibilitySummary(for: parsed))
    }

    private func headerBar(parsed: ParsedMermaidDiagram) -> some View {
        HStack(spacing: 4) {
            // RN header: "Mermaid", icon-only Show code / Show diagram and Copy code (`MermaidCodeBlock.tsx:121-140`).
            Text("Mermaid")
                .font(ThreadRNFeedStyle.codeHeaderFont)
                .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                .lineLimit(1)

            Spacer(minLength: 8)

            if !parsed.isFallback || preRenderedSVG != nil {
                Button {
                    showSource.toggle()
                } label: {
                    Image(systemName: showSource ? "flowchart" : "chevron.left.forwardslash.chevron.right")
                        .font(.system(size: 13, weight: .regular))
                        .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                        .padding(.horizontal, 6)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(showSource ? "Show diagram" : "Show code")
            }

            Button {
                copyToClipboard(source)
                didCopy = true
            } label: {
                Image(systemName: didCopy ? "checkmark" : "doc.on.doc")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Copy Mermaid source")

            if let onExpand {
                Button {
                    onExpand(
                        MermaidExpandPayload(
                            diagramType: parsed.diagramType,
                            source: source,
                            preRenderedSVG: preRenderedSVG
                        )
                    )
                } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Expand Mermaid diagram fullscreen")
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, 4)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
    }

    // MARK: - Offline Native Vector Previews

    @ViewBuilder
    private func offlineDiagramPreview(parsed: ParsedMermaidDiagram) -> some View {
        switch parsed.diagramType {
        case .sequence:
            sequencePreview(parsed: parsed)
        case .xyChart:
            xyChartPreview(parsed: parsed)
        case .flowchart, .state, .classDiagram, .erDiagram:
            graphFlowPreview(parsed: parsed)
        case .unknown:
            fallbackPreview(parsed: parsed)
        }
    }

    private func graphFlowPreview(parsed: ParsedMermaidDiagram) -> some View {
        let nodeLookup = Dictionary(uniqueKeysWithValues: parsed.nodes.map { ($0.id, $0) })
        let isHorizontal = parsed.direction.isHorizontal
        let isReversed = (parsed.direction == .rightLeft || parsed.direction == .bottomTop)

        return ScrollView(.horizontal, showsIndicators: false) {
            VStack(alignment: .leading, spacing: 10) {
                if !parsed.edges.isEmpty {
                    ForEach(parsed.edges) { edge in
                        let fromNode = nodeLookup[edge.fromID] ?? MermaidNode(id: edge.fromID, label: edge.fromID)
                        let toNode = nodeLookup[edge.toID] ?? MermaidNode(id: edge.toID, label: edge.toID)
                        let firstNode = isReversed ? toNode : fromNode
                        let secondNode = isReversed ? fromNode : toNode

                        if isHorizontal {
                            HStack(spacing: 8) {
                                nodeBadge(firstNode)
                                horizontalConnector(label: edge.label, isDashed: edge.isDashed, reversed: isReversed)
                                nodeBadge(secondNode)
                            }
                        } else {
                            VStack(alignment: .leading, spacing: 4) {
                                nodeBadge(firstNode)
                                verticalConnector(label: edge.label, isDashed: edge.isDashed, reversed: isReversed)
                                    .padding(.leading, 12)
                                nodeBadge(secondNode)
                            }
                        }
                    }
                } else {
                    HStack(spacing: 8) {
                        ForEach(parsed.nodes) { node in
                            nodeBadge(node)
                        }
                    }
                }
            }
            .padding(14)
        }
    }

    private func nodeBadge(_ node: MermaidNode) -> some View {
        let cornerRadius: CGFloat
        switch node.shape {
        case .rectangle: cornerRadius = 6
        case .rounded: cornerRadius = 12
        case .stadium, .circle: cornerRadius = 999
        case .diamond: cornerRadius = 8
        }

        return Text(node.label)
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }

    private func horizontalConnector(label: String?, isDashed: Bool, reversed: Bool) -> some View {
        VStack(spacing: 2) {
            if let label, !label.isEmpty {
                Text(label)
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            HStack(spacing: 2) {
                if reversed {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                Rectangle()
                    .fill(palette.iconMuted.color.opacity(isDashed ? 0.55 : 0.85))
                    .frame(width: 24, height: 1.5)
                if !reversed {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
            }
        }
    }

    private func verticalConnector(label: String?, isDashed: Bool, reversed: Bool) -> some View {
        HStack(spacing: 6) {
            VStack(spacing: 2) {
                if reversed {
                    Image(systemName: "chevron.up")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                Rectangle()
                    .fill(palette.iconMuted.color.opacity(isDashed ? 0.55 : 0.85))
                    .frame(width: 1.5, height: 14)
                if !reversed {
                    Image(systemName: "chevron.down")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
            }
            if let label, !label.isEmpty {
                Text(label)
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
        }
    }

    private func sequencePreview(parsed: ParsedMermaidDiagram) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if !parsed.participants.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(parsed.participants, id: \.self) { participant in
                            Text(participant)
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundStyle(palette.foreground.color)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 5)
                                .background(palette.groupedCard.color)
                                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        }
                    }
                }
            }

            VStack(alignment: .leading, spacing: 8) {
                ForEach(parsed.sequenceMessages) { msg in
                    HStack(spacing: 8) {
                        Text(msg.sender)
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.foreground.color)
                        Image(systemName: msg.isDashed ? "arrow.right.to.line" : "arrow.right")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                        Text(msg.receiver)
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.foreground.color)
                        Text(msg.label)
                            .font(.system(size: 12, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                        Spacer(minLength: 0)
                    }
                    .padding(.vertical, 4)
                }
            }
        }
        .padding(14)
    }

    private func xyChartPreview(parsed: ParsedMermaidDiagram) -> some View {
        let allValues = parsed.xySeries.flatMap(\.values)
        let maxVal = max(allValues.max() ?? 1, 0.0001)
        let minVal = min(0, allValues.min() ?? 0)
        let span = max(maxVal - minVal, 0.0001)
        let count = max(parsed.xyLabels.count, parsed.xySeries.map(\.values.count).max() ?? 0)

        return VStack(alignment: .leading, spacing: 10) {
            if let title = parsed.title, !title.isEmpty {
                Text(title)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
            }

            GeometryReader { geo in
                let plotHeight = max(60, geo.size.height - 24)
                let stepX = geo.size.width / CGFloat(max(count, 1))
                let barSeries = parsed.xySeries.enumerated().filter { $0.element.kind == .bar }
                let lineSeries = parsed.xySeries.enumerated().filter { $0.element.kind == .line }

                ZStack(alignment: .topLeading) {
                    Canvas { context, _ in
                        // Draw bar series
                        let barGroupCount = max(barSeries.count, 1)
                        let singleBarWidth = max(6, min(28, (stepX * 0.62) / CGFloat(barGroupCount)))
                        let zeroY = plotHeight * (1 - CGFloat((0 - minVal) / span))

                        for (bOffset, pair) in barSeries.enumerated() {
                            let color = GoatChartSeriesPalette.color(for: pair.offset, explicitHex: nil, colorScheme: colorScheme)
                            for idx in 0..<pair.element.values.count {
                                let v = pair.element.values[idx]
                                let y = plotHeight * (1 - CGFloat((v - minVal) / span))
                                let totalW = singleBarWidth * CGFloat(barGroupCount)
                                let x = CGFloat(idx) * stepX + (stepX - totalW) / 2 + CGFloat(bOffset) * singleBarWidth
                                let rect = CGRect(x: x, y: min(y, zeroY), width: singleBarWidth - 2, height: max(3, abs(zeroY - y)))
                                context.fill(Path(roundedRect: rect, cornerRadius: 3), with: .color(color.opacity(0.9)))
                            }
                        }

                        // Draw line series overlaid
                        for pair in lineSeries {
                            let color = GoatChartSeriesPalette.color(for: pair.offset, explicitHex: nil, colorScheme: colorScheme)
                            var path = Path()
                            var pts: [CGPoint] = []
                            for idx in 0..<pair.element.values.count {
                                let v = pair.element.values[idx]
                                let x = (CGFloat(idx) + 0.5) * stepX
                                let y = plotHeight * (1 - CGFloat((v - minVal) / span))
                                let pt = CGPoint(x: x, y: y)
                                pts.append(pt)
                                if idx == 0 { path.move(to: pt) } else { path.addLine(to: pt) }
                            }
                            context.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: 2.2, lineCap: .round, lineJoin: .round))
                            for pt in pts {
                                let dot = CGRect(x: pt.x - 3, y: pt.y - 3, width: 6, height: 6)
                                context.fill(Path(ellipseIn: dot), with: .color(color))
                                context.stroke(Path(ellipseIn: dot), with: .color(palette.card.color), lineWidth: 1.5)
                            }
                        }
                    }

                    ForEach(0..<count, id: \.self) { idx in
                        let label = idx < parsed.xyLabels.count ? parsed.xyLabels[idx] : "#\(idx + 1)"
                        Text(label)
                            .font(.system(size: 12, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .frame(width: max(32, stepX))
                            .position(x: (CGFloat(idx) + 0.5) * stepX, y: plotHeight + 13)
                    }
                }
            }
            .frame(height: 152)
        }
        .padding(14)
    }

    // MARK: - Source & Graceful Fallback Views

    private var sourceCodeView: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Text(source)
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
                .padding(12)
        }
    }

    private func fallbackPreview(parsed: ParsedMermaidDiagram) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Showing Mermaid source (offline preview unavailable)")
                .font(.system(size: 12, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
            let code = Text(verbatim: parsed.rawSource)
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
            Group {
                // ImageRenderer cannot draw ScrollView contents. Match ThreadCodeBlockView.
                if staticRendering {
                    code.fixedSize(horizontal: false, vertical: true)
                } else {
                    ScrollView(.horizontal, showsIndicators: false) { code }
                }
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
        .padding(12)
    }

    private func themedSVG(_ rawSVG: String) -> String {
        let vars = MermaidThemeVariables.variables(for: palette)
            .sorted(by: { $0.key < $1.key })
            .map { "\($0.key):\(LiveHtmlSecurityPolicy.sanitizeCSSValue($0.value));" }
            .joined()
        return "<style>:root{\(vars)}</style>\(rawSVG)"
    }

    private func accessibilitySummary(for parsed: ParsedMermaidDiagram) -> String {
        if parsed.isFallback && preRenderedSVG == nil { return "Mermaid diagram source" }
        switch parsed.diagramType {
        case .sequence:
            return "Mermaid sequence diagram with \(parsed.participants.count) participants and \(parsed.sequenceMessages.count) messages"
        case .xyChart:
            return "Mermaid XY chart with \(parsed.xySeries.count) series"
        case .unknown:
            return "Mermaid diagram source"
        default:
            return "Mermaid \(parsed.diagramType.displayName.lowercased()) diagram with \(parsed.nodes.count) nodes and \(parsed.edges.count) connections"
        }
    }

    private func copyToClipboard(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
    }
}
