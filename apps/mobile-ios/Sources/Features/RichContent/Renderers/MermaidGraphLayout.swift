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
    static let nodeFontSize: CGFloat = 13
    static let edgeLabelFontSize: CGFloat = 12
    static let nodeLineHeight: CGFloat = 17.5
    static let baseHorizontalLayerGap: CGFloat = 62
    static let baseVerticalLayerGap: CGFloat = 56
    static let siblingGap: CGFloat = 28

    // MARK: - Graph Layout

    public static func layoutGraph(_ diagram: ParsedMermaidDiagram) -> MermaidGraphLayout {
        if !diagram.subgraphs.isEmpty {
            return layoutGraphWithSubgraphs(diagram)
        }
        let nodes = Array(diagram.nodes.prefix(MermaidGraphParser.maxFlowNodes))
        let edges = Array(diagram.edges.prefix(MermaidGraphParser.maxFlowEdges))
        guard !nodes.isEmpty else {
            return MermaidGraphLayout(
                width: 200,
                height: 88,
                direction: diagram.direction,
                nodes: [],
                edges: []
            )
        }

        let ranks = computeRanks(nodes: nodes, edges: edges)
        let maxRank = min(ranks.values.max() ?? 0, maxLayoutLayers - 1)
        let nodesByRank = Dictionary(grouping: nodes) { min(max(ranks[$0.id] ?? 0, 0), maxRank) }

        let rankOrder: [Int] = (diagram.direction == .rightLeft || diagram.direction == .bottomTop)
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

        let isHorizontal = diagram.direction.isHorizontal
        let layerGaps = computeLayerGaps(
            layers: layers,
            edges: edges,
            visualLayerByID: visualLayerByID,
            isHorizontal: isHorizontal
        )

        var positionedByID = placeNodes(
            layers: layers,
            edges: edges,
            ranks: ranks,
            visualLayerByID: visualLayerByID,
            measuredByID: measuredByID,
            layerGaps: layerGaps,
            isHorizontal: isHorizontal
        )

        // Compute outer envelope so cycle back-edges arch cleanly around intermediate nodes.
        let nodeBounds = positionedByID.values.reduce(CGRect.null) { $0.union($1.rect) }
        let positionedEdges = routeAllEdges(
            edges: edges,
            positionedByID: positionedByID,
            visualLayerByID: visualLayerByID,
            direction: diagram.direction,
            nodeBounds: nodeBounds
        )

        // Normalize coordinates so every node, back-edge arc, self-loop, and label pill fits with canvasPadding.
        var fullBounds = nodeBounds
        for item in positionedEdges {
            fullBounds = fullBounds.union(edgeEnvelope(item))
        }
        let shiftX = fullBounds.isNull ? 0 : (canvasPadding - fullBounds.minX)
        let shiftY = fullBounds.isNull ? 0 : (canvasPadding - fullBounds.minY)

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

        let totalWidth = max((fullBounds.isNull ? 160 : fullBounds.width) + canvasPadding * 2, 180)
        let totalHeight = max((fullBounds.isNull ? 96 : fullBounds.height) + canvasPadding * 2, 108)

        return MermaidGraphLayout(
            width: ceil(totalWidth),
            height: ceil(totalHeight),
            direction: diagram.direction,
            nodes: finalNodes,
            edges: finalEdges
        )
    }

    // MARK: - Sequence Layout

    public static func layoutSequence(_ diagram: ParsedMermaidDiagram) -> MermaidSequenceLayout {
        let boundedParticipants = Array(diagram.participants.prefix(MermaidParser.maxSequenceParticipants))
        let participants = boundedParticipants.isEmpty ? ["Actor"] : boundedParticipants
        let messages = Array(diagram.sequenceMessages.prefix(MermaidParser.maxSequenceMessages))
        let blocks = Array(diagram.sequenceBlocks.prefix(MermaidParser.maxSequenceBlocks))
        let notes = Array(diagram.sequenceNotes.prefix(MermaidParser.maxSequenceNotes))

        let boxHeight: CGFloat = 38
        let boxWidth = participants.map { name in
            min(max(estimatedTextWidth(name, fontSize: 12.5) + 28, 92), 172)
        }.max() ?? 100

        // Expand column gap when message labels between adjacent participants are wide.
        let participantIndex = Dictionary(uniqueKeysWithValues: participants.enumerated().map { ($0.element, $0.offset) })
        var maxLabelPerSpan: CGFloat = 0
        for msg in messages where msg.sender != msg.receiver {
            let fromIdx = participantIndex[msg.sender] ?? 0
            let toIdx = participantIndex[msg.receiver] ?? 0
            let span = CGFloat(max(1, abs(toIdx - fromIdx)))
            let maxLineW = msg.label.components(separatedBy: "\n")
                .map { estimatedTextWidth($0, fontSize: 12) }
                .max() ?? 0
            let needed = (maxLineW + 32) / span
            maxLabelPerSpan = max(maxLabelPerSpan, needed)
        }

        let columnGap = max(40, maxLabelPerSpan - boxWidth + 24)
        let topY = canvasPadding
        let messagesStartY = topY + boxHeight + 28

        var lifelineByName: [String: CGFloat] = [:]
        var participantLefts: [CGFloat] = []
        for (idx, name) in participants.enumerated() {
            let left = canvasPadding + CGFloat(idx) * (boxWidth + columnGap)
            participantLefts.append(left)
            lifelineByName[name] = left + boxWidth / 2
        }

        let minParticipantLeft = participantLefts.first ?? canvasPadding
        let maxParticipantRight = (participantLefts.last ?? canvasPadding) + boxWidth
        let hasBlocksOrNotes = !blocks.isEmpty || !notes.isEmpty

        var cursorY = messagesStartY
        var positionedMessages: [MermaidPositionedSequenceMessage] = []
        var positionedNotes: [MermaidPositionedSequenceNote] = []
        var extraRight: CGFloat = maxParticipantRight
        var minLeftX: CGFloat = minParticipantLeft

        // Map timeline indices to either a message or a note.
        enum TimelineEvent {
            case message(MermaidSequenceMessage)
            case note(MermaidSequenceNote)
        }
        var timelineEvents: [(index: Int, event: TimelineEvent)] = []
        if hasBlocksOrNotes {
            for msg in messages { timelineEvents.append((msg.timelineIndex, .message(msg))) }
            for note in notes { timelineEvents.append((note.timelineIndex, .note(note))) }
            timelineEvents.sort { $0.index < $1.index }
        } else {
            for (idx, msg) in messages.enumerated() { timelineEvents.append((idx, .message(msg))) }
        }

        let totalSlots = max(
            timelineEvents.map { $0.index + 1 }.max() ?? 0,
            blocks.map(\.endTimelineIndex).max() ?? 0
        )

        var blockStartY: [String: CGFloat] = [:]
        var blockEndY: [String: CGFloat] = [:]
        var dividerYs: [String: [MermaidPositionedSequenceDivider]] = [:]

        // Pre-index block openings, closings, and dividers by timeline slot.
        let blocksOpeningAt = Dictionary(grouping: blocks, by: \.startTimelineIndex)
        let blocksClosingAt = Dictionary(grouping: blocks, by: \.endTimelineIndex)
        var dividersAt: [Int: [(blockID: String, divider: MermaidSequenceBlockDivider)]] = [:]
        for block in blocks {
            for div in block.dividers {
                dividersAt[div.beforeTimelineIndex, default: []].append((block.id, div))
            }
        }
        let eventBySlot = Dictionary(uniqueKeysWithValues: timelineEvents.map { ($0.index, $0.event) })

        for slot in 0...totalSlots {
            // 1. Open blocks starting at this slot (outermost first).
            if let opening = blocksOpeningAt[slot]?.sorted(by: { $0.depth < $1.depth }) {
                for block in opening {
                    blockStartY[block.id] = cursorY
                    cursorY += 30
                }
            }
            // 2. Dividers occurring before this slot.
            if let divs = dividersAt[slot] {
                for entry in divs {
                    let divY = cursorY + 4
                    dividerYs[entry.blockID, default: []].append(
                        MermaidPositionedSequenceDivider(kind: entry.divider.kind, label: entry.divider.label, y: divY)
                    )
                    cursorY += 28
                }
            }
            // 3. Emit the timeline event at `slot`, if any.
            if slot < totalSlots, let event = eventBySlot[slot] {
                switch event {
                case .message(let msg):
                    let fromX = lifelineByName[msg.sender] ?? (minParticipantLeft + boxWidth / 2)
                    let toX = lifelineByName[msg.receiver] ?? (maxParticipantRight - boxWidth / 2)
                    let isSelf = msg.sender == msg.receiver
                    let lines = msg.label.components(separatedBy: "\n").filter { !$0.isEmpty }
                    let labelLines = lines.isEmpty ? [msg.label] : lines
                    let labelTopPad: CGFloat = hasBlocksOrNotes
                        ? (CGFloat(labelLines.count) * 15.5 + 10)
                        : (CGFloat(max(1, labelLines.count) - 1) * 15.5 + 16)
                    let arrowY = cursorY + labelTopPad
                    if isSelf {
                        let maxLineW = labelLines.map { estimatedTextWidth($0, fontSize: 12) }.max() ?? 0
                        extraRight = max(extraRight, fromX + 44 + maxLineW)
                    }
                    positionedMessages.append(
                        MermaidPositionedSequenceMessage(
                            message: msg,
                            fromX: fromX,
                            toX: toX,
                            y: arrowY,
                            isSelf: isSelf,
                            labelLines: labelLines
                        )
                    )
                    cursorY = arrowY + (isSelf ? 28 : 20)

                case .note(let note):
                    let noteLines = wrapLabel(note.text, fontSize: 11.5, maxLineWidth: max(boxWidth + 32, 176))
                    let textW = noteLines.map { estimatedTextWidth($0, fontSize: 11.5) }.max() ?? 60
                    let noteW = max(textW + 24, 96)
                    let noteH = max(30, CGFloat(noteLines.count) * 15.5 + 14)
                    let targetXs = note.participants.compactMap { lifelineByName[$0] }
                    let firstX = targetXs.min() ?? (minParticipantLeft + boxWidth / 2)
                    let lastX = targetXs.max() ?? firstX
                    let noteRect: CGRect
                    switch note.position {
                    case .over:
                        let spanW = max(noteW, (lastX - firstX) + boxWidth * 0.85)
                        let midX = (firstX + lastX) / 2
                        noteRect = CGRect(x: midX - spanW / 2, y: cursorY + 2, width: spanW, height: noteH)
                    case .leftOf:
                        noteRect = CGRect(x: firstX - noteW - 14, y: cursorY + 2, width: noteW, height: noteH)
                    case .rightOf:
                        noteRect = CGRect(x: lastX + 14, y: cursorY + 2, width: noteW, height: noteH)
                    }
                    minLeftX = min(minLeftX, noteRect.minX)
                    extraRight = max(extraRight, noteRect.maxX)
                    positionedNotes.append(
                        MermaidPositionedSequenceNote(id: note.id, text: note.text, lines: noteLines, rect: noteRect)
                    )
                    cursorY = noteRect.maxY + 12
                }
            }
            // 4. Close blocks ending after `slot` (innermost first).
            if let closing = blocksClosingAt[slot + 1]?.sorted(by: { $0.depth > $1.depth }) {
                for block in closing {
                    if let startY = blockStartY[block.id], cursorY - startY < 38 {
                        cursorY = startY + 38
                    }
                    cursorY += 12
                    blockEndY[block.id] = cursorY
                    cursorY += 6
                }
            }
        }
        // Handle empty blocks whose start == end == 0.
        for block in blocks where blockEndY[block.id] == nil {
            let startY = blockStartY[block.id] ?? cursorY
            let endY = max(startY + 40, cursorY + 12)
            blockStartY[block.id] = startY
            blockEndY[block.id] = endY
            cursorY = max(cursorY, endY + 8)
        }

        let blockOuterPad: CGFloat = 14
        if !blocks.isEmpty {
            minLeftX = min(minLeftX, minParticipantLeft - blockOuterPad)
            extraRight = max(extraRight, maxParticipantRight + blockOuterPad)
        }

        let shiftX = max(0, canvasPadding - minLeftX)
        let bottomBoxY = max(messagesStartY + 46, cursorY + 14)

        let positionedParticipants: [MermaidPositionedParticipant] = participants.enumerated().map { idx, name in
            let left = participantLefts[idx] + shiftX
            let topRect = CGRect(x: left, y: topY, width: boxWidth, height: boxHeight)
            let bottomRect = CGRect(x: left, y: bottomBoxY, width: boxWidth, height: boxHeight)
            return MermaidPositionedParticipant(
                name: name,
                topRect: topRect,
                bottomRect: bottomRect,
                lifelineX: topRect.midX
            )
        }

        let finalMessages = shiftX == 0 ? positionedMessages : positionedMessages.map { msg in
            MermaidPositionedSequenceMessage(
                message: msg.message,
                fromX: msg.fromX + shiftX,
                toX: msg.toX + shiftX,
                y: msg.y,
                isSelf: msg.isSelf,
                labelLines: msg.labelLines
            )
        }
        let finalNotes = shiftX == 0 ? positionedNotes : positionedNotes.map { note in
            MermaidPositionedSequenceNote(
                id: note.id,
                text: note.text,
                lines: note.lines,
                rect: note.rect.offsetBy(dx: shiftX, dy: 0)
            )
        }

        var maxBlockRight = extraRight + shiftX
        let positionedBlocks: [MermaidPositionedSequenceBlock] = blocks.compactMap { block in
            guard let startY = blockStartY[block.id], let endY = blockEndY[block.id] else { return nil }
            let depthInset = CGFloat(block.depth) * 8
            let left = (minParticipantLeft - blockOuterPad) + shiftX + depthInset
            let baseRight = (maxParticipantRight + blockOuterPad) + shiftX - depthInset
            let headerMinW = estimatedTextWidth("\(block.kind) \(block.label)", fontSize: 12) + 44
            let right = max(baseRight, left + max(136, headerMinW))
            maxBlockRight = max(maxBlockRight, right)
            return MermaidPositionedSequenceBlock(
                id: block.id,
                kind: block.kind,
                label: block.label,
                depth: block.depth,
                rect: CGRect(x: left, y: startY, width: right - left, height: max(36, endY - startY)),
                dividers: dividerYs[block.id] ?? []
            )
        }

        let width = max(maxBlockRight + canvasPadding, 240)
        let height = max(bottomBoxY + boxHeight + canvasPadding, 148)

        return MermaidSequenceLayout(
            width: ceil(width),
            height: ceil(height),
            participants: positionedParticipants,
            messages: finalMessages,
            blocks: positionedBlocks,
            notes: finalNotes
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
