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
