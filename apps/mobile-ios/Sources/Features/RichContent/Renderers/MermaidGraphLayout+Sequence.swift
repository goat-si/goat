import CoreGraphics
import Foundation

extension MermaidGraphLayoutEngine {
    // MARK: - Sequence Layout (Source-Ordered Structural Timeline + Bottom-Up Block Framing)

    private enum SequenceStepKind {
        case openBlock(MermaidSequenceBlock)
        case divider(blockID: String, depth: Int, divider: MermaidSequenceBlockDivider)
        case message(MermaidSequenceMessage)
        case note(MermaidSequenceNote)
        case closeBlock(MermaidSequenceBlock)

        var tieBreakRank: Int {
            switch self {
            case .openBlock: return 0
            case .divider: return 1
            case .message: return 2
            case .note: return 3
            case .closeBlock: return 4
            }
        }
    }

    private static let maxParticipantBoxWidth: CGFloat = 220
    static let participantLineHeight: CGFloat = 16

    private struct SequenceLayoutStep {
        let order: Int
        let kind: SequenceStepKind
        let depthSortKey: Int
        let sourceSeq: Int
    }

    public static func layoutSequence(_ diagram: ParsedMermaidDiagram) -> MermaidSequenceLayout {
        let boundedParticipants = Array(diagram.participants.prefix(MermaidParser.maxSequenceParticipants))
        let participants = boundedParticipants.isEmpty ? ["Actor"] : boundedParticipants
        let messages = Array(diagram.sequenceMessages.prefix(MermaidParser.maxSequenceMessages))
        let blocks = Array(diagram.sequenceBlocks.prefix(MermaidParser.maxSequenceBlocks))
        let notes = Array(diagram.sequenceNotes.prefix(MermaidParser.maxSequenceNotes))

        // A box says the participant's alias and is as wide as it, up to a limit past which the alias wraps.
        let labelLines = participants.map { id in
            let label = diagram.participantLabels[id] ?? id
            let lines = wrapLabel(label, fontSize: 12.5, maxLineWidth: maxParticipantBoxWidth - 28)
            return lines.isEmpty ? [label] : lines
        }
        let boxHeight = max(38, CGFloat(labelLines.map(\.count).max() ?? 1) * participantLineHeight + 14)
        let boxWidth = labelLines.joined().map { line in
            min(max(estimatedTextWidth(line, fontSize: 12.5) + 28, 92), maxParticipantBoxWidth)
        }.max() ?? 100

        let participantIndex = Dictionary(
            participants.enumerated().map { ($0.element, $0.offset) },
            uniquingKeysWith: { first, _ in first }
        )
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

        // Build a flat, duplicate-safe, source-ordered sequence of structural & timeline steps.
        var steps: [SequenceLayoutStep] = []
        var seqCounter = 0
        var dividerBudgetRemaining = MermaidParser.maxSequenceDividers

        for block in blocks {
            steps.append(
                SequenceLayoutStep(
                    order: block.startTimelineIndex,
                    kind: .openBlock(block),
                    depthSortKey: block.depth,
                    sourceSeq: seqCounter
                )
            )
            seqCounter += 1

            for div in block.dividers.prefix(dividerBudgetRemaining) {
                dividerBudgetRemaining -= 1
                steps.append(
                    SequenceLayoutStep(
                        order: div.beforeTimelineIndex,
                        kind: .divider(blockID: block.id, depth: block.depth, divider: div),
                        depthSortKey: block.depth,
                        sourceSeq: seqCounter
                    )
                )
                seqCounter += 1
            }

            let closeOrder = max(block.endTimelineIndex, block.startTimelineIndex)
            steps.append(
                SequenceLayoutStep(
                    order: closeOrder,
                    kind: .closeBlock(block),
                    depthSortKey: -block.depth,
                    sourceSeq: seqCounter
                )
            )
            seqCounter += 1
        }

        for (idx, msg) in messages.enumerated() {
            let order = hasBlocksOrNotes ? msg.timelineIndex : idx
            steps.append(
                SequenceLayoutStep(
                    order: order,
                    kind: .message(msg),
                    depthSortKey: 0,
                    sourceSeq: seqCounter
                )
            )
            seqCounter += 1
        }

        for note in notes {
            steps.append(
                SequenceLayoutStep(
                    order: note.timelineIndex,
                    kind: .note(note),
                    depthSortKey: 0,
                    sourceSeq: seqCounter
                )
            )
            seqCounter += 1
        }

        steps.sort { lhs, rhs in
            if lhs.order != rhs.order { return lhs.order < rhs.order }
            if lhs.kind.tieBreakRank != rhs.kind.tieBreakRank {
                return lhs.kind.tieBreakRank < rhs.kind.tieBreakRank
            }
            if lhs.depthSortKey != rhs.depthSortKey { return lhs.depthSortKey < rhs.depthSortKey }
            return lhs.sourceSeq < rhs.sourceSeq
        }

        var cursorY = messagesStartY
        var positionedMessages: [MermaidPositionedSequenceMessage] = []
        var positionedNotes: [MermaidPositionedSequenceNote] = []
        var extraRight: CGFloat = maxParticipantRight
        var minLeftX: CGFloat = minParticipantLeft

        var openBlockStack: [String] = []
        var parentBlockByID: [String: String] = [:]
        var blockStartY: [String: CGFloat] = [:]
        var blockEndY: [String: CGFloat] = [:]
        var dividerYs: [String: [MermaidPositionedSequenceDivider]] = [:]
        var blockContentMinX: [String: CGFloat] = [:]
        var blockContentMaxX: [String: CGFloat] = [:]

        func expandOpenBlocksHorizontally(minX: CGFloat, maxX: CGFloat) {
            for bID in openBlockStack {
                blockContentMinX[bID] = min(blockContentMinX[bID] ?? minX, minX)
                blockContentMaxX[bID] = max(blockContentMaxX[bID] ?? maxX, maxX)
            }
        }

        for step in steps {
            switch step.kind {
            case .openBlock(let block):
                if let parentID = openBlockStack.last {
                    parentBlockByID[block.id] = parentID
                }
                openBlockStack.append(block.id)
                blockStartY[block.id] = cursorY
                cursorY += 30

            case .divider(let blockID, _, let divider):
                let divY = cursorY + 4
                dividerYs[blockID, default: []].append(
                    MermaidPositionedSequenceDivider(kind: divider.kind, label: divider.label, y: divY)
                )
                cursorY += 28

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
                    let rightEdge = fromX + 44 + maxLineW
                    extraRight = max(extraRight, rightEdge)
                    expandOpenBlocksHorizontally(minX: fromX - 10, maxX: rightEdge + 10)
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
                expandOpenBlocksHorizontally(minX: noteRect.minX - 10, maxX: noteRect.maxX + 10)
                positionedNotes.append(
                    MermaidPositionedSequenceNote(id: note.id, text: note.text, lines: noteLines, rect: noteRect)
                )
                cursorY = noteRect.maxY + 12

            case .closeBlock(let block):
                if let idx = openBlockStack.lastIndex(of: block.id) {
                    openBlockStack.remove(at: idx)
                }
                if let startY = blockStartY[block.id], cursorY - startY < 36 {
                    cursorY = startY + 36
                }
                cursorY += 12
                blockEndY[block.id] = cursorY
                cursorY += 8
            }
        }

        // Compute horizontal block bounds bottom-up (innermost depth first) so parent blocks
        // cleanly enclose left/right notes, long divider pills, and wide nested child blocks.
        let blockOuterPad: CGFloat = 14
        let nestingInset: CGFloat = 8
        var rawBlockLeft: [String: CGFloat] = [:]
        var rawBlockRight: [String: CGFloat] = [:]

        for block in blocks.sorted(by: { $0.depth > $1.depth }) {
            let depthOffset = CGFloat(block.depth) * nestingInset
            let defaultLeft = (minParticipantLeft - blockOuterPad) + depthOffset
            let defaultRight = (maxParticipantRight + blockOuterPad) - depthOffset

            let left = min(defaultLeft, blockContentMinX[block.id] ?? defaultLeft)
            let headerReqW = estimatedTextWidth("\(block.kind) \(block.label)", fontSize: 12) + 44
            let dividerReqW = (dividerYs[block.id] ?? []).map { div -> CGFloat in
                let title = div.label.isEmpty ? "[\(div.kind)]" : "[\(div.kind) \(div.label)]"
                return estimatedTextWidth(title, fontSize: 11) + 32
            }.max() ?? 0
            let minFrameW = max(136, headerReqW, dividerReqW)
            let right = max(defaultRight, blockContentMaxX[block.id] ?? defaultRight, left + minFrameW)

            rawBlockLeft[block.id] = left
            rawBlockRight[block.id] = right

            if let parentID = parentBlockByID[block.id] {
                blockContentMinX[parentID] = min(blockContentMinX[parentID] ?? (left - nestingInset), left - nestingInset)
                blockContentMaxX[parentID] = max(blockContentMaxX[parentID] ?? (right + nestingInset), right + nestingInset)
            }
        }

        let globalMinLeft = min(minLeftX, rawBlockLeft.values.min() ?? minLeftX)
        let globalMaxRight = max(extraRight, rawBlockRight.values.max() ?? extraRight)
        let shiftX = max(0, canvasPadding - globalMinLeft)
        let bottomBoxY = max(messagesStartY + 46, cursorY + 14)

        let positionedParticipants: [MermaidPositionedParticipant] = participants.enumerated().map { idx, name in
            let left = participantLefts[idx] + shiftX
            let topRect = CGRect(x: left, y: topY, width: boxWidth, height: boxHeight)
            let bottomRect = CGRect(x: left, y: bottomBoxY, width: boxWidth, height: boxHeight)
            return MermaidPositionedParticipant(
                name: name,
                topRect: topRect,
                bottomRect: bottomRect,
                lifelineX: topRect.midX,
                labelLines: labelLines[idx]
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

        let positionedBlocks: [MermaidPositionedSequenceBlock] = blocks.compactMap { block in
            guard let startY = blockStartY[block.id],
                  let endY = blockEndY[block.id],
                  let left = rawBlockLeft[block.id],
                  let right = rawBlockRight[block.id]
            else { return nil }
            return MermaidPositionedSequenceBlock(
                id: block.id,
                kind: block.kind,
                label: block.label,
                depth: block.depth,
                rect: CGRect(x: left + shiftX, y: startY, width: max(136, right - left), height: max(36, endY - startY)),
                dividers: dividerYs[block.id] ?? []
            )
        }

        let width = max(globalMaxRight + shiftX + canvasPadding, 240)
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
}
