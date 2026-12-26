import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Mermaid Diagram Types & Theme Variables (RN MermaidCodeBlock Parity)

/// Supported Mermaid diagram families matching `DESIGN.md`, RN `MermaidCodeBlock.tsx`, and `pele 1.8.0` (all 33 types).
public enum MermaidDiagramType: String, Sendable, Equatable, Hashable, CaseIterable {
    case flowchart
    case sequence
    case state
    case classDiagram
    case erDiagram
    case xyChart
    case pie
    case gantt
    case gitGraph
    case mindmap
    case timeline
    case journey
    case quadrantChart
    case requirement
    case c4
    case sankey
    case block
    case packet
    case kanban
    case architecture
    case radar
    case treemap
    case info
    case agentflow
    case usecase
    case railroad
    case treeView
    case venn
    case cynefin
    case wardley
    case swimlane
    case ishikawa
    case eventmodeling
    case unknown

    /// All 33 concrete Mermaid diagram families supported offline via `pele 1.8.0`.
    public static let allSupportedTypes: [MermaidDiagramType] = allCases.filter { $0 != .unknown }

    public var displayName: String {
        switch self {
        case .flowchart: return "Flowchart"
        case .sequence: return "Sequence"
        case .state: return "State"
        case .classDiagram: return "Class"
        case .erDiagram: return "ER Diagram"
        case .xyChart: return "XY Chart"
        case .pie: return "Pie Chart"
        case .gantt: return "Gantt"
        case .gitGraph: return "Git Graph"
        case .mindmap: return "Mindmap"
        case .timeline: return "Timeline"
        case .journey: return "User Journey"
        case .quadrantChart: return "Quadrant Chart"
        case .requirement: return "Requirement"
        case .c4: return "C4 Diagram"
        case .sankey: return "Sankey"
        case .block: return "Block"
        case .packet: return "Packet"
        case .kanban: return "Kanban"
        case .architecture: return "Architecture"
        case .radar: return "Radar Chart"
        case .treemap: return "Treemap"
        case .info: return "Info"
        case .agentflow: return "Agentflow"
        case .usecase: return "Use Case"
        case .railroad: return "Railroad"
        case .treeView: return "Tree View"
        case .venn: return "Venn"
        case .cynefin: return "Cynefin"
        case .wardley: return "Wardley Map"
        case .swimlane: return "Swimlane"
        case .ishikawa: return "Ishikawa"
        case .eventmodeling: return "Event Modeling"
        case .unknown: return "Diagram"
        }
    }

    func localizedName(locale: Locale) -> String {
        switch self {
        case .flowchart: return GoatL10n.sourceText("Flowchart", locale: locale)
        case .sequence: return GoatL10n.sourceText("Sequence", locale: locale)
        case .state: return GoatL10n.sourceTextInContext("diagram", "State", locale: locale)
        case .classDiagram: return GoatL10n.sourceTextInContext("diagram", "Class", locale: locale)
        case .erDiagram: return GoatL10n.sourceText("ER Diagram", locale: locale)
        case .xyChart: return GoatL10n.sourceText("XY Chart", locale: locale)
        case .pie: return GoatL10n.sourceText("Pie Chart", locale: locale)
        case .gantt: return GoatL10n.sourceText("Gantt", locale: locale)
        case .gitGraph: return GoatL10n.sourceText("Git Graph", locale: locale)
        case .mindmap: return GoatL10n.sourceText("Mindmap", locale: locale)
        case .timeline: return GoatL10n.sourceTextInContext("diagram", "Timeline", locale: locale)
        case .journey: return GoatL10n.sourceText("User Journey", locale: locale)
        case .quadrantChart: return GoatL10n.sourceText("Quadrant Chart", locale: locale)
        case .requirement: return GoatL10n.sourceTextInContext("diagram", "Requirement", locale: locale)
        case .c4: return GoatL10n.sourceText("C4 Diagram", locale: locale)
        case .sankey: return GoatL10n.sourceText("Sankey", locale: locale)
        case .block: return GoatL10n.sourceTextInContext("diagram", "Block", locale: locale)
        case .packet: return GoatL10n.sourceTextInContext("diagram", "Packet", locale: locale)
        case .kanban: return GoatL10n.sourceText("Kanban", locale: locale)
        case .architecture: return GoatL10n.sourceTextInContext("diagram", "Architecture", locale: locale)
        case .radar: return GoatL10n.sourceText("Radar Chart", locale: locale)
        case .treemap: return GoatL10n.sourceText("Treemap", locale: locale)
        case .info: return GoatL10n.sourceTextInContext("diagram", "Info", locale: locale)
        case .agentflow: return GoatL10n.sourceText("Agentflow", locale: locale)
        case .usecase: return GoatL10n.sourceText("Use Case", locale: locale)
        case .railroad: return GoatL10n.sourceText("Railroad", locale: locale)
        case .treeView: return GoatL10n.sourceText("Tree View", locale: locale)
        case .venn: return GoatL10n.sourceText("Venn", locale: locale)
        case .cynefin: return GoatL10n.sourceText("Cynefin", locale: locale)
        case .wardley: return GoatL10n.sourceText("Wardley Map", locale: locale)
        case .swimlane: return GoatL10n.sourceText("Swimlane", locale: locale)
        case .ishikawa: return GoatL10n.sourceText("Ishikawa", locale: locale)
        case .eventmodeling: return GoatL10n.sourceText("Event Modeling", locale: locale)
        case .unknown: return GoatL10n.sourceText("Diagram", locale: locale)
        }
    }

    /// The name inside a sentence for VoiceOver.
    func spokenName(locale: Locale) -> String {
        GoatSupportedLocale.resolve(from: locale) == .en ? displayName.lowercased() : localizedName(locale: locale)
    }

    /// Canonical `pele 1.8.0` `DiagramType` string identifier.
    public var peleTypeName: String? {
        switch self {
        case .flowchart: return "flowchart"
        case .sequence: return "sequence"
        case .state: return "state"
        case .classDiagram: return "class"
        case .erDiagram: return "er"
        case .xyChart: return "xychart"
        case .pie: return "pie"
        case .gantt: return "gantt"
        case .gitGraph: return "gitGraph"
        case .mindmap: return "mindmap"
        case .timeline: return "timeline"
        case .journey: return "journey"
        case .quadrantChart: return "quadrantChart"
        case .requirement: return "requirement"
        case .c4: return "c4"
        case .sankey: return "sankey"
        case .block: return "block"
        case .packet: return "packet"
        case .kanban: return "kanban"
        case .architecture: return "architecture"
        case .radar: return "radar"
        case .treemap: return "treemap"
        case .info: return "info"
        case .agentflow: return "agentflow"
        case .usecase: return "usecase"
        case .railroad: return "railroad"
        case .treeView: return "treeView"
        case .venn: return "venn"
        case .cynefin: return "cynefin"
        case .wardley: return "wardley"
        case .swimlane: return "swimlane"
        case .ishikawa: return "ishikawa"
        case .eventmodeling: return "eventmodeling"
        case .unknown: return nil
        }
    }

    /// Maps a `pele 1.8.0` `DiagramType` identifier back to `MermaidDiagramType`.
    public init(peleType: String) {
        switch peleType {
        case "flowchart": self = .flowchart
        case "sequence": self = .sequence
        case "state": self = .state
        case "class": self = .classDiagram
        case "er": self = .erDiagram
        case "xychart": self = .xyChart
        case "pie": self = .pie
        case "gantt": self = .gantt
        case "gitGraph": self = .gitGraph
        case "mindmap": self = .mindmap
        case "timeline": self = .timeline
        case "journey": self = .journey
        case "quadrantChart": self = .quadrantChart
        case "requirement": self = .requirement
        case "c4": self = .c4
        case "sankey": self = .sankey
        case "block": self = .block
        case "packet": self = .packet
        case "kanban": self = .kanban
        case "architecture": self = .architecture
        case "radar": self = .radar
        case "treemap": self = .treemap
        case "info": self = .info
        case "agentflow": self = .agentflow
        case "usecase": self = .usecase
        case "railroad": self = .railroad
        case "treeView": self = .treeView
        case "venn": self = .venn
        case "cynefin": self = .cynefin
        case "wardley": self = .wardley
        case "swimlane": self = .swimlane
        case "ishikawa": self = .ishikawa
        case "eventmodeling": self = .eventmodeling
        default: self = .unknown
        }
    }

    // Hoisted detectors matching `pele 1.8.0` `detect.js` order.
    private static let detectors: [(type: MermaidDiagramType, regex: NSRegularExpression)] = {
        let specs: [(MermaidDiagramType, String, NSRegularExpression.Options)] = [
            (.flowchart, #"^\s*flowchart-elk\b"#, []),
            (.mindmap, #"^\s*mindmap\b"#, []),
            (.architecture, #"^\s*architecture\b"#, []),
            (.agentflow, #"^\s*agentflow-beta\b"#, []),
            (.c4, #"^\s*(?:C4Context|C4Container|C4Component|C4Dynamic|C4Deployment)\b"#, []),
            (.kanban, #"^\s*kanban\b"#, []),
            (.classDiagram, #"^\s*classDiagram\b"#, []),
            (.erDiagram, #"^\s*erDiagram\b"#, []),
            (.gantt, #"^\s*gantt\b"#, []),
            (.info, #"^\s*info\b"#, []),
            (.pie, #"^\s*pie\b"#, []),
            (.requirement, #"^\s*requirement(?:Diagram)?\b"#, []),
            (.sequence, #"^\s*sequenceDiagram\b"#, []),
            (.swimlane, #"^\s*swimlane-beta\b"#, []),
            (.flowchart, #"^\s*(?:graph|flowchart)\b"#, []),
            (.timeline, #"^\s*timeline\b"#, []),
            (.gitGraph, #"^\s*gitGraph\b"#, []),
            (.state, #"^\s*stateDiagram(?:-v2)?\b"#, []),
            (.journey, #"^\s*journey\b"#, []),
            (.quadrantChart, #"^\s*quadrantChart\b"#, []),
            (.sankey, #"^\s*sankey(?:-beta)?\b"#, []),
            (.packet, #"^\s*packet(?:-beta)?\b"#, []),
            (.xyChart, #"^\s*xychart(?:-beta)?\b"#, []),
            (.block, #"^\s*block(?:-beta)?\b"#, []),
            (.eventmodeling, #"^\s*eventmodeling\b"#, []),
            (.treeView, #"^\s*treeView-beta\b"#, []),
            (.radar, #"^\s*radar-beta\b"#, []),
            (.ishikawa, #"^\s*ishikawa(?:-beta)?\b"#, [.caseInsensitive]),
            (.treemap, #"^\s*treemap(?:-beta)?\b"#, []),
            (.railroad, #"^\s*railroad(?:-(?:ebnf|abnf|peg))?-beta\b"#, [.caseInsensitive]),
            (.venn, #"^\s*venn-beta\b"#, []),
            (.wardley, #"^\s*wardley-beta\b"#, [.caseInsensitive]),
            (.cynefin, #"^\s*cynefin-beta(?:[\s:]|$)"#, []),
            (.usecase, #"^\s*usecase-beta(?:\s|$)"#, []),
        ]
        return specs.compactMap { type, pattern, options in
            guard let regex = try? NSRegularExpression(pattern: pattern, options: options) else { return nil }
            return (type, regex)
        }
    }()

    /// Detects the Mermaid diagram family from raw source (skipping YAML frontmatter and `%%` comments/directives).
    public static func detect(from rawSource: String) -> MermaidDiagramType {
        guard let header = firstDirectiveLine(in: rawSource) else { return .unknown }
        let range = NSRange(header.startIndex..., in: header)
        for entry in detectors where entry.regex.firstMatch(in: header, range: range) != nil {
            return entry.type
        }
        return .unknown
    }

    private static func firstDirectiveLine(in rawSource: String) -> String? {
        let normalized = rawSource
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        var inFrontmatter = false
        var inDirectiveBlock = false
        var sawContent = false

        for line in normalized.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.isEmpty { continue }
            if !sawContent && trimmed == "---" {
                inFrontmatter = true
                sawContent = true
                continue
            }
            if inFrontmatter {
                if trimmed == "---" { inFrontmatter = false }
                continue
            }
            sawContent = true
            if inDirectiveBlock {
                if trimmed.contains("}%%") { inDirectiveBlock = false }
                continue
            }
            if trimmed.hasPrefix("%%{") {
                if !trimmed.contains("}%%") { inDirectiveBlock = true }
                continue
            }
            if trimmed.hasPrefix("%%") { continue }
            return trimmed
        }
        return nil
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

    /// Vertical equivalent used when reflowing horizontal graphs onto compact portrait viewports.
    public var portraitVerticalReflowed: MermaidFlowDirection {
        switch self {
        case .leftRight: return .topDown
        case .rightLeft: return .bottomTop
        case .topDown: return .topDown
        case .bottomTop: return .bottomTop
        }
    }
}

/// User-selectable layout orientation override for originally horizontal (`LR`/`RL`) Mermaid graphs.
public enum MermaidDirectionPreference: String, Sendable, Equatable, Hashable {
    /// Automatically reflows horizontal graphs to vertical when inline width `< 520pt`.
    case auto
    /// Forces vertical (`LR -> TD`, `RL -> BT`) regardless of viewport width.
    case vertical
    /// Preserves the diagram's declared orientation (`LR`/`RL`).
    case original
}

/// Visual shape hint for a flowchart/state node.
public enum MermaidNodeShape: Sendable, Equatable, Hashable {
    case rectangle
    case rounded
    case diamond
    case circle
    case stadium
    case cylinder
    case hexagon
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
    public let hasArrowhead: Bool
    public let isThick: Bool

    public init(
        id: String,
        fromID: String,
        toID: String,
        label: String? = nil,
        isDashed: Bool = false,
        hasArrowhead: Bool = true,
        isThick: Bool = false
    ) {
        self.id = id
        self.fromID = fromID
        self.toID = toID
        self.label = label
        self.isDashed = isDashed
        self.hasArrowhead = hasArrowhead
        self.isThick = isThick
    }
}

public struct MermaidSubgraph: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String
    public let parentSubgraphID: String?
    public let memberNodeIDs: [String]
    public let direction: MermaidFlowDirection?

    public init(
        id: String,
        title: String,
        parentSubgraphID: String? = nil,
        memberNodeIDs: [String] = [],
        direction: MermaidFlowDirection? = nil
    ) {
        self.id = id
        self.title = title
        self.parentSubgraphID = parentSubgraphID
        self.memberNodeIDs = memberNodeIDs
        self.direction = direction
    }
}

public struct MermaidSequenceMessage: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let sender: String
    public let receiver: String
    public let label: String
    public let isDashed: Bool
    public let timelineIndex: Int

    public init(
        id: String,
        sender: String,
        receiver: String,
        label: String,
        isDashed: Bool = false,
        timelineIndex: Int = 0
    ) {
        self.id = id
        self.sender = sender
        self.receiver = receiver
        self.label = label
        self.isDashed = isDashed
        self.timelineIndex = timelineIndex
    }
}

public struct MermaidSequenceBlockDivider: Sendable, Equatable, Hashable {
    public let kind: String
    public let label: String
    public let beforeMessageIndex: Int
    public let beforeTimelineIndex: Int

    public init(kind: String, label: String, beforeMessageIndex: Int, beforeTimelineIndex: Int? = nil) {
        self.kind = kind
        self.label = label
        self.beforeMessageIndex = beforeMessageIndex
        self.beforeTimelineIndex = beforeTimelineIndex ?? beforeMessageIndex
    }
}

public struct MermaidSequenceBlock: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let kind: String
    public let label: String
    public let startMessageIndex: Int
    public let endMessageIndex: Int
    public let startTimelineIndex: Int
    public let endTimelineIndex: Int
    public let depth: Int
    public let dividers: [MermaidSequenceBlockDivider]

    public init(
        id: String,
        kind: String,
        label: String,
        startMessageIndex: Int,
        endMessageIndex: Int,
        startTimelineIndex: Int? = nil,
        endTimelineIndex: Int? = nil,
        depth: Int = 0,
        dividers: [MermaidSequenceBlockDivider] = []
    ) {
        self.id = id
        self.kind = kind
        self.label = label
        self.startMessageIndex = startMessageIndex
        self.endMessageIndex = endMessageIndex
        self.startTimelineIndex = startTimelineIndex ?? startMessageIndex
        self.endTimelineIndex = endTimelineIndex ?? endMessageIndex
        self.depth = depth
        self.dividers = dividers
    }
}

public enum MermaidSequenceNotePosition: String, Sendable, Equatable, Hashable {
    case over
    case leftOf
    case rightOf
}

public struct MermaidSequenceNote: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let position: MermaidSequenceNotePosition
    public let participants: [String]
    public let text: String
    public let beforeMessageIndex: Int
    public let timelineIndex: Int

    public init(
        id: String,
        position: MermaidSequenceNotePosition,
        participants: [String],
        text: String,
        beforeMessageIndex: Int,
        timelineIndex: Int? = nil
    ) {
        self.id = id
        self.position = position
        self.participants = participants
        self.text = text
        self.beforeMessageIndex = beforeMessageIndex
        self.timelineIndex = timelineIndex ?? beforeMessageIndex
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
    public let subgraphs: [MermaidSubgraph]
    /// Participant ids, in the order they are drawn.
    public let participants: [String]
    /// What a participant's box says, by id, where it is not the id itself (`participant U as 사용자`).
    public let participantLabels: [String: String]
    public let sequenceMessages: [MermaidSequenceMessage]
    public let sequenceBlocks: [MermaidSequenceBlock]
    public let sequenceNotes: [MermaidSequenceNote]
    public let xyLabels: [String]
    public let xySeries: [MermaidXYSeries]
    public let rawSource: String
    public let isFallback: Bool

    /// Convenience accessor for the first XY series values.
    public var xyValues: [Double] {
        xySeries.first?.values ?? []
    }

    /// True when this flowchart or state graph declares horizontal flow (`LR`/`RL`) at top level
    /// or inside a subgraph and can reflow cleanly to vertical on compact portrait viewports.
    public var supportsPortraitVerticalReflow: Bool {
        guard diagramType == .flowchart || diagramType == .state else { return false }
        return direction.isHorizontal || subgraphs.contains(where: { $0.direction?.isHorizontal == true })
    }

    public init(
        diagramType: MermaidDiagramType,
        direction: MermaidFlowDirection = .topDown,
        title: String? = nil,
        nodes: [MermaidNode] = [],
        edges: [MermaidEdge] = [],
        subgraphs: [MermaidSubgraph] = [],
        participants: [String] = [],
        participantLabels: [String: String] = [:],
        sequenceMessages: [MermaidSequenceMessage] = [],
        sequenceBlocks: [MermaidSequenceBlock] = [],
        sequenceNotes: [MermaidSequenceNote] = [],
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
        self.subgraphs = subgraphs
        self.participants = participants
        self.participantLabels = participantLabels
        self.sequenceMessages = sequenceMessages
        self.sequenceBlocks = sequenceBlocks
        self.sequenceNotes = sequenceNotes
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
