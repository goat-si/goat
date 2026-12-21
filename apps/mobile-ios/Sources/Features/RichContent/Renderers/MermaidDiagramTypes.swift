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
    public let participants: [String]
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
