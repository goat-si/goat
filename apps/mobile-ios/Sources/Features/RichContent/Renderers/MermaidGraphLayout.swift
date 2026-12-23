import CoreGraphics
import Foundation

// MARK: - Positioned Layout Models

public struct MermaidPositionedNode: Identifiable, Sendable, Equatable {
    public var id: String { node.id }
    public let node: MermaidNode
    public let rect: CGRect
    public let rank: Int
    public let laneIndex: Int
    public let wrappedLines: [String]

    public init(
        node: MermaidNode,
        rect: CGRect,
        rank: Int,
        laneIndex: Int,
        wrappedLines: [String]
    ) {
        self.node = node
        self.rect = rect
        self.rank = rank
        self.laneIndex = laneIndex
        self.wrappedLines = wrappedLines
    }
}

public struct MermaidPositionedEdge: Identifiable, Sendable, Equatable {
    public var id: String { edge.id }
    public let edge: MermaidEdge
    public let start: CGPoint
    public let control1: CGPoint
    public let control2: CGPoint
    public let end: CGPoint
    public let labelCenter: CGPoint?
    public let labelSize: CGSize?
    public let isBackward: Bool

    public init(
        edge: MermaidEdge,
        start: CGPoint,
        control1: CGPoint,
        control2: CGPoint,
        end: CGPoint,
        labelCenter: CGPoint?,
        labelSize: CGSize?,
        isBackward: Bool
    ) {
        self.edge = edge
        self.start = start
        self.control1 = control1
        self.control2 = control2
        self.end = end
        self.labelCenter = labelCenter
        self.labelSize = labelSize
        self.isBackward = isBackward
    }
}

public struct MermaidPositionedSubgraph: Identifiable, Sendable, Equatable {
    public let id: String
    public let title: String
    public let titleLines: [String]
    public let parentSubgraphID: String?
    public let depth: Int
    public let rect: CGRect
    public let headerHeight: CGFloat

    public init(
        id: String,
        title: String,
        titleLines: [String],
        parentSubgraphID: String?,
        depth: Int,
        rect: CGRect,
        headerHeight: CGFloat
    ) {
        self.id = id
        self.title = title
        self.titleLines = titleLines
        self.parentSubgraphID = parentSubgraphID
        self.depth = depth
        self.rect = rect
        self.headerHeight = headerHeight
    }
}

public struct MermaidGraphLayout: Sendable, Equatable {
    public let width: CGFloat
    public let height: CGFloat
    public let direction: MermaidFlowDirection
    public let nodes: [MermaidPositionedNode]
    public let edges: [MermaidPositionedEdge]
    public let subgraphs: [MermaidPositionedSubgraph]

    public init(
        width: CGFloat,
        height: CGFloat,
        direction: MermaidFlowDirection,
        nodes: [MermaidPositionedNode],
        edges: [MermaidPositionedEdge],
        subgraphs: [MermaidPositionedSubgraph] = []
    ) {
        self.width = width
        self.height = height
        self.direction = direction
        self.nodes = nodes
        self.edges = edges
        self.subgraphs = subgraphs
    }
}

public struct MermaidPositionedParticipant: Identifiable, Sendable, Equatable {
    public var id: String { name }
    public let name: String
    public let topRect: CGRect
    public let bottomRect: CGRect
    public let lifelineX: CGFloat
    /// The box's text, wrapped to its width.
    public var labelLines: [String] = []
}

public struct MermaidPositionedSequenceMessage: Identifiable, Sendable, Equatable {
    public var id: String { message.id }
    public let message: MermaidSequenceMessage
    public let fromX: CGFloat
    public let toX: CGFloat
    public let y: CGFloat
    public let isSelf: Bool
    public let labelLines: [String]

    public init(
        message: MermaidSequenceMessage,
        fromX: CGFloat,
        toX: CGFloat,
        y: CGFloat,
        isSelf: Bool,
        labelLines: [String]? = nil
    ) {
        self.message = message
        self.fromX = fromX
        self.toX = toX
        self.y = y
        self.isSelf = isSelf
        self.labelLines = labelLines ?? message.label.components(separatedBy: "\n")
    }
}

public struct MermaidPositionedSequenceDivider: Sendable, Equatable {
    public let kind: String
    public let label: String
    public let y: CGFloat

    public init(kind: String, label: String, y: CGFloat) {
        self.kind = kind
        self.label = label
        self.y = y
    }
}

public struct MermaidPositionedSequenceBlock: Identifiable, Sendable, Equatable {
    public let id: String
    public let kind: String
    public let label: String
    public let depth: Int
    public let rect: CGRect
    public let dividers: [MermaidPositionedSequenceDivider]

    public init(
        id: String,
        kind: String,
        label: String,
        depth: Int,
        rect: CGRect,
        dividers: [MermaidPositionedSequenceDivider]
    ) {
        self.id = id
        self.kind = kind
        self.label = label
        self.depth = depth
        self.rect = rect
        self.dividers = dividers
    }
}

public struct MermaidPositionedSequenceNote: Identifiable, Sendable, Equatable {
    public let id: String
    public let text: String
    public let lines: [String]
    public let rect: CGRect

    public init(id: String, text: String, lines: [String], rect: CGRect) {
        self.id = id
        self.text = text
        self.lines = lines
        self.rect = rect
    }
}

public struct MermaidSequenceLayout: Sendable, Equatable {
    public let width: CGFloat
    public let height: CGFloat
    public let participants: [MermaidPositionedParticipant]
    public let messages: [MermaidPositionedSequenceMessage]
    public let blocks: [MermaidPositionedSequenceBlock]
    public let notes: [MermaidPositionedSequenceNote]

    public init(
        width: CGFloat,
        height: CGFloat,
        participants: [MermaidPositionedParticipant],
        messages: [MermaidPositionedSequenceMessage],
        blocks: [MermaidPositionedSequenceBlock] = [],
        notes: [MermaidPositionedSequenceNote] = []
    ) {
        self.width = width
        self.height = height
        self.participants = participants
        self.messages = messages
        self.blocks = blocks
        self.notes = notes
    }
}

// MARK: - Deterministic 2D Layered DAG Layout Engine

/// Pure-Swift Sugiyama-style layered DAG layout engine with CJK/Korean-aware glyph sizing,
/// cycle-safe bounded topological ranking, barycenter crossing reduction, parent-centroid lane
/// alignment, dynamic edge-label gap sizing, and smooth cubic Bezier routing.
public enum MermaidGraphLayoutEngine {
    static let maxLayoutLayers = 128
    static let maxLayoutRelaxations = 4_096
    static let maxCrossingPasses = 4

    static let canvasPadding: CGFloat = 24
    static let portraitCanvasPadding: CGFloat = 16
    static let nodeFontSize: CGFloat = 13
    static let edgeLabelFontSize: CGFloat = 12
    static let nodeLineHeight: CGFloat = 17.5
    static let baseHorizontalLayerGap: CGFloat = 62
    static let baseVerticalLayerGap: CGFloat = 56
    static let portraitVerticalLayerGap: CGFloat = 44
    static let siblingGap: CGFloat = 28
    static let portraitSiblingGap: CGFloat = 20

    /// Compact inline viewport width threshold below which horizontal (`LR`/`RL`) flowcharts
    /// and state graphs automatically reflow to vertical (`TD`/`BT`).
    public static let portraitVerticalReflowThreshold: CGFloat = 520

    /// Returns whether a parsed diagram should reflow horizontal flow (`LR`/`RL`) to vertical
    /// (`TD`/`BT`) for the given inline viewport width and user orientation preference.
    public static func shouldReflowToVertical(
        diagram: ParsedMermaidDiagram,
        availableWidth: CGFloat?,
        preference: MermaidDirectionPreference = .auto
    ) -> Bool {
        guard diagram.supportsPortraitVerticalReflow else { return false }
        switch preference {
        case .original:
            return false
        case .vertical:
            return true
        case .auto:
            guard let availableWidth, availableWidth.isFinite, availableWidth > 0 else {
                return false
            }
            return availableWidth < portraitVerticalReflowThreshold
        }
    }

    // MARK: - Graph Layout

    public static func layoutGraph(
        _ diagram: ParsedMermaidDiagram,
        availableWidth: CGFloat? = nil,
        directionPreference: MermaidDirectionPreference = .auto
    ) -> MermaidGraphLayout {
        let reflowToVertical = shouldReflowToVertical(
            diagram: diagram,
            availableWidth: availableWidth,
            preference: directionPreference
        )
        let effectiveDirection = reflowToVertical
            ? diagram.direction.portraitVerticalReflowed
            : diagram.direction

        if !diagram.subgraphs.isEmpty {
            return layoutGraphWithSubgraphs(
                diagram,
                effectiveDirection: effectiveDirection,
                reflowToVertical: reflowToVertical
            )
        }
        let nodes = Array(diagram.nodes.prefix(MermaidGraphParser.maxFlowNodes))
        let edges = Array(diagram.edges.prefix(MermaidGraphParser.maxFlowEdges))
        guard !nodes.isEmpty else {
            return MermaidGraphLayout(
                width: 200,
                height: 88,
                direction: effectiveDirection,
                nodes: [],
                edges: []
            )
        }

        let activeCanvasPadding = reflowToVertical ? portraitCanvasPadding : canvasPadding
        let activeSiblingGap = reflowToVertical ? portraitSiblingGap : siblingGap
        let activeVerticalBaseGap = reflowToVertical ? portraitVerticalLayerGap : baseVerticalLayerGap

        let ranks = computeRanks(nodes: nodes, edges: edges)
        let maxRank = min(ranks.values.max() ?? 0, maxLayoutLayers - 1)
        let nodesByRank = Dictionary(grouping: nodes) { min(max(ranks[$0.id] ?? 0, 0), maxRank) }

        let rankOrder: [Int] = (effectiveDirection == .rightLeft || effectiveDirection == .bottomTop)
            ? Array((0...maxRank).reversed())
            : Array(0...maxRank)

        let rawLayers = rankOrder.compactMap { rank -> [MermaidNode]? in
            guard let group = nodesByRank[rank], !group.isEmpty else { return nil }
            return group
        }

        let layers = reduceLayerCrossings(layers: rawLayers, edges: edges)
        let visualLayerByID = buildLayerIndexMap(layers: layers)

        var measuredByID: [String: (size: CGSize, lines: [String])] = [:]
        for node in nodes {
            measuredByID[node.id] = measureNode(node)
        }

        let isHorizontal = effectiveDirection.isHorizontal
        let layerGaps = computeLayerGaps(
            layers: layers,
            edges: edges,
            visualLayerByID: visualLayerByID,
            isHorizontal: isHorizontal,
            baseVerticalGap: activeVerticalBaseGap
        )

        var positionedByID = placeNodes(
            layers: layers,
            edges: edges,
            ranks: ranks,
            visualLayerByID: visualLayerByID,
            measuredByID: measuredByID,
            layerGaps: layerGaps,
            isHorizontal: isHorizontal,
            nodeSiblingGap: activeSiblingGap,
            padding: activeCanvasPadding
        )

        // Compute outer envelope so cycle back-edges arch cleanly around intermediate nodes.
        let nodeBounds = positionedByID.values.reduce(CGRect.null) { $0.union($1.rect) }
        let positionedEdges = routeAllEdges(
            edges: edges,
            positionedByID: positionedByID,
            visualLayerByID: visualLayerByID,
            direction: effectiveDirection,
            nodeBounds: nodeBounds
        )

        // Normalize coordinates so every node, back-edge arc, self-loop, and label pill fits with canvasPadding.
        var fullBounds = nodeBounds
        for item in positionedEdges {
            fullBounds = fullBounds.union(edgeEnvelope(item))
        }
        let shiftX = fullBounds.isNull ? 0 : (activeCanvasPadding - fullBounds.minX)
        let shiftY = fullBounds.isNull ? 0 : (activeCanvasPadding - fullBounds.minY)

        if abs(shiftX) > 0.5 || abs(shiftY) > 0.5 {
            for (id, placed) in positionedByID {
                positionedByID[id] = MermaidPositionedNode(
                    node: placed.node,
                    rect: placed.rect.offsetBy(dx: shiftX, dy: shiftY),
                    rank: placed.rank,
                    laneIndex: placed.laneIndex,
                    wrappedLines: placed.wrappedLines
                )
            }
        }

        let finalNodes = nodes.compactMap { positionedByID[$0.id] }
        let finalEdges = positionedEdges.map { item -> MermaidPositionedEdge in
            guard abs(shiftX) > 0.5 || abs(shiftY) > 0.5 else { return item }
            return MermaidPositionedEdge(
                edge: item.edge,
                start: CGPoint(x: item.start.x + shiftX, y: item.start.y + shiftY),
                control1: CGPoint(x: item.control1.x + shiftX, y: item.control1.y + shiftY),
                control2: CGPoint(x: item.control2.x + shiftX, y: item.control2.y + shiftY),
                end: CGPoint(x: item.end.x + shiftX, y: item.end.y + shiftY),
                labelCenter: item.labelCenter.map { CGPoint(x: $0.x + shiftX, y: $0.y + shiftY) },
                labelSize: item.labelSize,
                isBackward: item.isBackward
            )
        }

        let totalWidth = max((fullBounds.isNull ? 160 : fullBounds.width) + activeCanvasPadding * 2, 180)
        let totalHeight = max((fullBounds.isNull ? 96 : fullBounds.height) + activeCanvasPadding * 2, 108)

        return MermaidGraphLayout(
            width: ceil(totalWidth),
            height: ceil(totalHeight),
            direction: effectiveDirection,
            nodes: finalNodes,
            edges: finalEdges
        )
    }

    // MARK: - CJK / Korean-Aware Text Sizing & Wrapping

    /// Deterministic glyph width estimate handling Hangul/CJK wide characters (~1em) vs Latin (~0.6em)
    /// so Korean labels never clip inside boxes, diamonds, or edge pills.
    public static func estimatedTextWidth(_ text: String, fontSize: CGFloat) -> CGFloat {
        var width: CGFloat = 0
        for scalar in text.unicodeScalars {
            let v = scalar.value
            if scalar.properties.isWhitespace {
                width += fontSize * 0.34
            } else if isWideScalar(v) {
                width += fontSize * 0.98
            } else if (0x2190...0x21FF).contains(v) {
                width += fontSize * 0.88
            } else if v == 0x69 || v == 0x6C || v == 0x49 || v == 0x74 || v == 0x66 || v == 0x72 || v == 0x6A
                || v == 0x2E || v == 0x2C || v == 0x3A || v == 0x3B || v == 0x21 || v == 0x7C || v == 0x27 {
                width += fontSize * 0.38
            } else if v == 0x4D || v == 0x57 || v == 0x40 || v == 0x25 || (v >= 0x41 && v <= 0x5A) {
                width += fontSize * 0.72
            } else {
                width += fontSize * 0.60
            }
        }
        return width * 1.06
    }

    private static func isWideScalar(_ v: UInt32) -> Bool {
        (0x1100...0x11FF).contains(v)       // Hangul Jamo
            || (0x2E80...0x9FFF).contains(v) // CJK Radicals, Ideographs, Kana
            || (0xAC00...0xD7AF).contains(v) // Hangul Syllables
            || (0xF900...0xFAFF).contains(v) // CJK Compatibility Ideographs
            || (0xFE30...0xFE6F).contains(v) // CJK Compatibility Forms
            || (0xFF00...0xFF60).contains(v) // Fullwidth Forms
            || (0x1F300...0x1FAFF).contains(v) // Emoji
            || (0x20000...0x2FA1F).contains(v) // CJK Extensions
    }

    static func wrapLabel(_ label: String, fontSize: CGFloat, maxLineWidth: CGFloat) -> [String] {
        let explicitLines = label.components(separatedBy: "\n")
        var result: [String] = []
        func appendWordBroken(_ word: String) {
            if estimatedTextWidth(word, fontSize: fontSize) <= maxLineWidth {
                result.append(word)
                return
            }
            var chunk = ""
            for ch in word {
                let candidate = chunk + String(ch)
                if !chunk.isEmpty && estimatedTextWidth(candidate, fontSize: fontSize) > maxLineWidth {
                    result.append(chunk)
                    chunk = String(ch)
                } else {
                    chunk = candidate
                }
            }
            if !chunk.isEmpty {
                result.append(chunk)
            }
        }

        for rawLine in explicitLines {
            let trimmed = rawLine.trimmingCharacters(in: .whitespaces)
            guard !trimmed.isEmpty else { continue }
            if estimatedTextWidth(trimmed, fontSize: fontSize) <= maxLineWidth {
                result.append(trimmed)
                continue
            }
            let words = trimmed.split(whereSeparator: \.isWhitespace).map(String.init)
            if words.count > 1 {
                var current = ""
                for word in words {
                    let candidate = current.isEmpty ? word : "\(current) \(word)"
                    if !current.isEmpty && estimatedTextWidth(candidate, fontSize: fontSize) > maxLineWidth {
                        result.append(current)
                        if estimatedTextWidth(word, fontSize: fontSize) > maxLineWidth {
                            appendWordBroken(word)
                            current = ""
                        } else {
                            current = word
                        }
                    } else if current.isEmpty && estimatedTextWidth(word, fontSize: fontSize) > maxLineWidth {
                        appendWordBroken(word)
                    } else {
                        current = candidate
                    }
                }
                if !current.isEmpty {
                    result.append(current)
                }
            } else {
                appendWordBroken(trimmed)
            }
        }
        return result.isEmpty ? [label] : result
    }

    static func measureNode(_ node: MermaidNode) -> (size: CGSize, lines: [String]) {
        let maxSingleLine: CGFloat
        switch node.shape {
        case .diamond: maxSingleLine = 98
        case .circle: maxSingleLine = 78
        case .hexagon: maxSingleLine = 156
        case .rectangle, .rounded, .stadium, .cylinder: maxSingleLine = 188
        }

        let lines = wrapLabel(node.label, fontSize: nodeFontSize, maxLineWidth: maxSingleLine)
        let textW = lines.map { estimatedTextWidth($0, fontSize: nodeFontSize) }.max() ?? 36
        let textH = CGFloat(lines.count) * nodeLineHeight

        switch node.shape {
        case .diamond:
            let h = max(72, textH + 46)
            let chordFraction = max(0.45, 1.0 - (textH + 10) / h)
            let w = min(max((textW + 24) / chordFraction, 118), 260)
            return (CGSize(width: ceil(w), height: ceil(h)), lines)
        case .circle:
            let diameter = min(max(hypot(textW, textH) + 24, 58), 116)
            return (CGSize(width: ceil(diameter), height: ceil(diameter)), lines)
        case .cylinder:
            let w = min(max(textW + 34, 96), 252)
            let h = max(52, textH + 34)
            return (CGSize(width: ceil(w), height: ceil(h)), lines)
        case .hexagon:
            let w = min(max(textW + 52, 108), 264)
            let h = max(46, textH + 24)
            return (CGSize(width: ceil(w), height: ceil(h)), lines)
        case .stadium:
            let w = min(max(textW + 38, 96), 260)
            let h = max(44, textH + 22)
            return (CGSize(width: ceil(w), height: ceil(h)), lines)
        case .rectangle, .rounded:
            let w = min(max(textW + 32, 92), 268)
            let h = max(44, textH + 22)
            return (CGSize(width: ceil(w), height: ceil(h)), lines)
        }
    }

    static func measureEdgeLabel(_ label: String?) -> CGSize? {
        guard let label, !label.isEmpty else { return nil }
        let lines = label.components(separatedBy: "\n").filter { !$0.isEmpty }
        let effectiveLines = lines.isEmpty ? [label] : lines
        let textW = effectiveLines.map { estimatedTextWidth($0, fontSize: edgeLabelFontSize) }.max() ?? 0
        let height = CGFloat(effectiveLines.count) * 15.5 + 6.5
        return CGSize(width: ceil(textW + 16), height: ceil(height))
    }
}
