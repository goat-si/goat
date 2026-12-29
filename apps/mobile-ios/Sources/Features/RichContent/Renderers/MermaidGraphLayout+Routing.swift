import CoreGraphics
import Foundation

extension MermaidGraphLayoutEngine {
    // MARK: - Topological Rank Assignment (Cycle-Safe)

    static func computeRanks(nodes: [MermaidNode], edges: [MermaidEdge]) -> [String: Int] {
        var rank: [String: Int] = [:]
        var inDegree: [String: Int] = [:]
        var outgoing: [String: [String]] = [:]

        for node in nodes {
            rank[node.id] = 0
            inDegree[node.id] = 0
            outgoing[node.id] = []
        }

        for edge in edges {
            guard edge.fromID != edge.toID,
                  outgoing[edge.fromID] != nil,
                  inDegree[edge.toID] != nil
            else { continue }
            outgoing[edge.fromID, default: []].append(edge.toID)
            inDegree[edge.toID, default: 0] += 1
        }

        let maxRankAllowed = min(max(0, nodes.count - 1), maxLayoutLayers - 1)
        var settled: Set<String> = []
        var queue: [String] = []
        var head = 0

        for node in nodes where (inDegree[node.id] ?? 0) == 0 {
            queue.append(node.id)
        }

        var relaxations = 0
        while head < queue.count && relaxations < maxLayoutRelaxations {
            let current = queue[head]
            head += 1
            guard settled.insert(current).inserted else { continue }
            let curRank = rank[current] ?? 0
            for next in outgoing[current] ?? [] {
                guard relaxations < maxLayoutRelaxations else { break }
                relaxations += 1
                let candidate = min(curRank + 1, maxRankAllowed)
                if candidate > (rank[next] ?? 0) {
                    rank[next] = candidate
                }
                let nextDeg = (inDegree[next] ?? 1) - 1
                inDegree[next] = nextDeg
                if nextDeg == 0 {
                    queue.append(next)
                }
            }
        }

        // Sweep any remaining cyclic components safely without infinite loops.
        while settled.count < nodes.count && relaxations < maxLayoutRelaxations {
            var seed: String?
            var bestRank = -1
            for node in nodes where !settled.contains(node.id) {
                let nodeRank = rank[node.id] ?? 0
                if nodeRank > bestRank {
                    bestRank = nodeRank
                    seed = node.id
                }
            }
            guard let startNode = seed else { break }
            settled.insert(startNode)
            var bfs: [String] = [startNode]
            var bfsHead = 0
            while bfsHead < bfs.count && relaxations < maxLayoutRelaxations {
                let current = bfs[bfsHead]
                bfsHead += 1
                let curRank = rank[current] ?? 0
                for next in outgoing[current] ?? [] {
                    guard relaxations < maxLayoutRelaxations else { break }
                    relaxations += 1
                    if settled.insert(next).inserted {
                        let candidate = min(curRank + 1, maxRankAllowed)
                        if candidate > (rank[next] ?? 0) {
                            rank[next] = candidate
                        }
                        bfs.append(next)
                    }
                }
            }
        }

        return rank
    }

    // MARK: - Crossing Reduction

    static func reduceLayerCrossings(layers: [[MermaidNode]], edges: [MermaidEdge]) -> [[MermaidNode]] {
        guard layers.count >= 2, !edges.isEmpty else { return layers }

        var neighbors: [String: [String]] = [:]
        for edge in edges where edge.fromID != edge.toID {
            neighbors[edge.fromID, default: []].append(edge.toID)
            neighbors[edge.toID, default: []].append(edge.fromID)
        }

        var mutableLayers = layers
        for pass in 0..<maxCrossingPasses {
            var changed = false
            let forward = (pass % 2 == 0)
            let indices: [Int] = forward
                ? Array(1..<mutableLayers.count)
                : Array((0..<(mutableLayers.count - 1)).reversed())

            for layerIdx in indices {
                let layer = mutableLayers[layerIdx]
                guard layer.count >= 2 else { continue }
                let refLayer = mutableLayers[forward ? (layerIdx - 1) : (layerIdx + 1)]
                let refPos = Dictionary(refLayer.enumerated().map { ($0.element.id, $0.offset) }, uniquingKeysWith: { _, latest in latest })

                let keyed = layer.enumerated().map { originalIndex, node -> (MermaidNode, CGFloat, Int) in
                    var sum: CGFloat = 0
                    var count = 0
                    for neighborID in neighbors[node.id] ?? [] {
                        if let pos = refPos[neighborID] {
                            sum += CGFloat(pos)
                            count += 1
                        }
                    }
                    let barycenter = count > 0 ? (sum / CGFloat(count)) : CGFloat(originalIndex)
                    return (node, barycenter, originalIndex)
                }

                let sorted = keyed.sorted { lhs, rhs in
                    if lhs.1 != rhs.1 { return lhs.1 < rhs.1 }
                    return lhs.2 < rhs.2
                }

                for i in layer.indices {
                    if mutableLayers[layerIdx][i].id != sorted[i].0.id {
                        mutableLayers[layerIdx][i] = sorted[i].0
                        changed = true
                    }
                }
            }
            if !changed { break }
        }
        return mutableLayers
    }

    static func buildLayerIndexMap(layers: [[MermaidNode]]) -> [String: Int] {
        var map: [String: Int] = [:]
        for (layerIdx, layer) in layers.enumerated() {
            for node in layer {
                map[node.id] = layerIdx
            }
        }
        return map
    }

    // MARK: - Dynamic Layer Gaps & Node Placement

    static func computeLayerGaps(
        layers: [[MermaidNode]],
        edges: [MermaidEdge],
        visualLayerByID: [String: Int],
        isHorizontal: Bool,
        baseVerticalGap: CGFloat = baseVerticalLayerGap
    ) -> [CGFloat] {
        guard layers.count > 1 else { return [] }
        let baseGap = isHorizontal ? baseHorizontalLayerGap : baseVerticalGap
        var gaps = Array(repeating: baseGap, count: layers.count - 1)

        for edge in edges {
            guard let labelSize = measureEdgeLabel(edge.label),
                  let fromLayer = visualLayerByID[edge.fromID],
                  let toLayer = visualLayerByID[edge.toID]
            else { continue }
            let span = abs(toLayer - fromLayer)
            guard span == 1 else { continue }
            let gapIdx = min(fromLayer, toLayer)
            let needed = isHorizontal ? (labelSize.width + 44) : (labelSize.height + 38)
            gaps[gapIdx] = max(gaps[gapIdx], needed)
        }
        return gaps
    }

    static func placeNodes(
        layers: [[MermaidNode]],
        edges: [MermaidEdge],
        ranks: [String: Int],
        visualLayerByID: [String: Int],
        measuredByID: [String: (size: CGSize, lines: [String])],
        layerGaps: [CGFloat],
        isHorizontal: Bool,
        nodeSiblingGap: CGFloat = siblingGap,
        padding: CGFloat = canvasPadding
    ) -> [String: MermaidPositionedNode] {
        var visualPredecessors: [String: [String]] = [:]
        for edge in edges {
            guard let fromL = visualLayerByID[edge.fromID],
                  let toL = visualLayerByID[edge.toID],
                  fromL != toL
            else { continue }
            if fromL < toL {
                visualPredecessors[edge.toID, default: []].append(edge.fromID)
            } else {
                visualPredecessors[edge.fromID, default: []].append(edge.toID)
            }
        }

        let primarySpans: [CGFloat] = layers.map { layer in
            layer.map { node in
                let s = measuredByID[node.id]?.size ?? CGSize(width: 96, height: 44)
                return isHorizontal ? s.width : s.height
            }.max() ?? 44
        }

        let perpendicularSpans: [CGFloat] = layers.map { layer in
            let sum = layer.reduce(CGFloat(0)) { partial, node in
                let s = measuredByID[node.id]?.size ?? CGSize(width: 96, height: 44)
                return partial + (isHorizontal ? s.height : s.width)
            }
            return sum + nodeSiblingGap * CGFloat(max(0, layer.count - 1))
        }
        let maxPerpSpan = perpendicularSpans.max() ?? 44
        let defaultAxisCenter = padding + maxPerpSpan / 2

        var primaryCursor = padding
        var positionedByID: [String: MermaidPositionedNode] = [:]

        for (layerIdx, layer) in layers.enumerated() {
            let layerPrimarySpan = primarySpans[layerIdx]
            let perpSizes: [CGFloat] = layer.map { node in
                let s = measuredByID[node.id]?.size ?? CGSize(width: 96, height: 44)
                return isHorizontal ? s.height : s.width
            }

            var desiredCenters: [CGFloat] = []
            for node in layer {
                let preds = visualPredecessors[node.id] ?? []
                let placedPreds = preds.compactMap { positionedByID[$0] }
                if !placedPreds.isEmpty {
                    let avg = placedPreds.reduce(CGFloat(0)) { partial, placed in
                        partial + (isHorizontal ? placed.rect.midY : placed.rect.midX)
                    } / CGFloat(placedPreds.count)
                    desiredCenters.append(avg)
                } else {
                    desiredCenters.append(defaultAxisCenter)
                }
            }

            let resolvedCenters = resolveNonOverlappingCenters(
                desiredCenters: desiredCenters,
                sizes: perpSizes,
                gap: nodeSiblingGap
            )

            for (laneIdx, node) in layer.enumerated() {
                let measured = measuredByID[node.id] ?? (CGSize(width: 96, height: 44), [node.label])
                let size = measured.size
                let perpCenter = resolvedCenters[laneIdx]
                let rect: CGRect
                if isHorizontal {
                    let x = primaryCursor + (layerPrimarySpan - size.width) / 2
                    let y = perpCenter - size.height / 2
                    rect = CGRect(x: x, y: y, width: size.width, height: size.height)
                } else {
                    let x = perpCenter - size.width / 2
                    let y = primaryCursor + (layerPrimarySpan - size.height) / 2
                    rect = CGRect(x: x, y: y, width: size.width, height: size.height)
                }
                positionedByID[node.id] = MermaidPositionedNode(
                    node: node,
                    rect: rect,
                    rank: ranks[node.id] ?? layerIdx,
                    laneIndex: laneIdx,
                    wrappedLines: measured.lines
                )
            }

            primaryCursor += layerPrimarySpan + (layerIdx < layerGaps.count ? layerGaps[layerIdx] : 0)
        }

        return positionedByID
    }

    static func resolveNonOverlappingCenters(
        desiredCenters: [CGFloat],
        sizes: [CGFloat],
        gap: CGFloat
    ) -> [CGFloat] {
        guard !desiredCenters.isEmpty else { return [] }
        if desiredCenters.count == 1 { return desiredCenters }

        var centers = desiredCenters
        for i in 1..<centers.count {
            let minAllowed = centers[i - 1] + (sizes[i - 1] + sizes[i]) / 2 + gap
            if centers[i] < minAllowed {
                centers[i] = minAllowed
            }
        }
        let desiredAvg = desiredCenters.reduce(0, +) / CGFloat(desiredCenters.count)
        let actualAvg = centers.reduce(0, +) / CGFloat(centers.count)
        let delta = desiredAvg - actualAvg
        return centers.map { $0 + delta }
    }

    // MARK: - Cubic Bezier Edge Routing

    static func routeAllEdges(
        edges: [MermaidEdge],
        positionedByID: [String: MermaidPositionedNode],
        visualLayerByID: [String: Int],
        direction: MermaidFlowDirection,
        nodeBounds: CGRect
    ) -> [MermaidPositionedEdge] {
        var pairTotals: [String: Int] = [:]
        for edge in edges {
            let key = "\(edge.fromID)->\(edge.toID)"
            pairTotals[key, default: 0] += 1
        }
        var pairSeen: [String: Int] = [:]
        var backEdgeIndex = 0

        return edges.compactMap { edge in
            guard let fromPlaced = positionedByID[edge.fromID],
                  let toPlaced = positionedByID[edge.toID]
            else { return nil }
            let pairKey = "\(edge.fromID)->\(edge.toID)"
            let slotIndex = pairSeen[pairKey, default: 0]
            pairSeen[pairKey] = slotIndex + 1
            let slotCount = pairTotals[pairKey, default: 1]
            let parallelOffset = (CGFloat(slotIndex) - CGFloat(slotCount - 1) / 2) * 18

            let fromLayer = visualLayerByID[edge.fromID] ?? 0
            let toLayer = visualLayerByID[edge.toID] ?? 0
            let sameLayer = (fromLayer == toLayer) && (edge.fromID != edge.toID)
            let reversedAxis = (direction == .rightLeft || direction == .bottomTop)
            let isBackward = (edge.fromID != edge.toID)
                && !sameLayer
                && (reversedAxis ? (toLayer > fromLayer) : (toLayer < fromLayer))
            let archIndex = isBackward ? backEdgeIndex : 0
            if isBackward { backEdgeIndex += 1 }

            return routeEdge(
                edge: edge,
                from: fromPlaced.rect,
                to: toPlaced.rect,
                direction: direction,
                isBackward: isBackward,
                sameLayer: sameLayer,
                parallelOffset: parallelOffset,
                backArchIndex: archIndex,
                nodeBounds: nodeBounds
            )
        }
    }

    static func routeEdge(
        edge: MermaidEdge,
        from: CGRect,
        to: CGRect,
        direction: MermaidFlowDirection,
        isBackward: Bool,
        sameLayer: Bool,
        parallelOffset: CGFloat,
        backArchIndex: Int,
        nodeBounds: CGRect
    ) -> MermaidPositionedEdge {
        let labelSize = measureEdgeLabel(edge.label)

        if edge.fromID == edge.toID {
            let start = CGPoint(x: from.maxX, y: from.midY - 10)
            let end = CGPoint(x: from.maxX, y: from.midY + 10)
            let loopReach: CGFloat = 44 + parallelOffset
            let c1 = CGPoint(x: from.maxX + loopReach, y: from.midY - 28)
            let c2 = CGPoint(x: from.maxX + loopReach, y: from.midY + 28)
            let mid = cubicPoint(t: 0.5, p0: start, c1: c1, c2: c2, p3: end)
            return MermaidPositionedEdge(
                edge: edge,
                start: start,
                control1: c1,
                control2: c2,
                end: end,
                labelCenter: labelSize == nil ? nil : CGPoint(x: mid.x + (labelSize?.width ?? 0) / 2 + 6, y: mid.y),
                labelSize: labelSize,
                isBackward: true
            )
        }

        let isHorizontal = direction.isHorizontal

        if sameLayer {
            if isHorizontal {
                let start = CGPoint(x: from.maxX, y: from.midY)
                let end = CGPoint(x: to.maxX, y: to.midY)
                let reach: CGFloat = 34 + abs(parallelOffset)
                let c1 = CGPoint(x: max(from.maxX, to.maxX) + reach, y: from.midY)
                let c2 = CGPoint(x: max(from.maxX, to.maxX) + reach, y: to.midY)
                let mid = cubicPoint(t: 0.5, p0: start, c1: c1, c2: c2, p3: end)
                return MermaidPositionedEdge(
                    edge: edge, start: start, control1: c1, control2: c2, end: end,
                    labelCenter: labelSize == nil ? nil : mid, labelSize: labelSize, isBackward: false
                )
            } else {
                let start = CGPoint(x: from.midX, y: from.maxY)
                let end = CGPoint(x: to.midX, y: to.maxY)
                let reach: CGFloat = 34 + abs(parallelOffset)
                let c1 = CGPoint(x: from.midX, y: max(from.maxY, to.maxY) + reach)
                let c2 = CGPoint(x: to.midX, y: max(from.maxY, to.maxY) + reach)
                let mid = cubicPoint(t: 0.5, p0: start, c1: c1, c2: c2, p3: end)
                return MermaidPositionedEdge(
                    edge: edge, start: start, control1: c1, control2: c2, end: end,
                    labelCenter: labelSize == nil ? nil : mid, labelSize: labelSize, isBackward: false
                )
            }
        }

        if isBackward {
            let clearance = CGFloat(34 + backArchIndex * 24)
            if isHorizontal {
                let start = CGPoint(x: from.midX, y: from.minY)
                let end = CGPoint(x: to.midX, y: to.minY)
                let archY = min(nodeBounds.minY, min(from.minY, to.minY)) - clearance
                let c1 = CGPoint(x: from.midX, y: archY)
                let c2 = CGPoint(x: to.midX, y: archY)
                let mid = cubicPoint(t: 0.5, p0: start, c1: c1, c2: c2, p3: end)
                return MermaidPositionedEdge(
                    edge: edge, start: start, control1: c1, control2: c2, end: end,
                    labelCenter: labelSize == nil ? nil : mid, labelSize: labelSize, isBackward: true
                )
            } else {
                let start = CGPoint(x: from.maxX, y: from.midY)
                let end = CGPoint(x: to.maxX, y: to.midY)
                let archX = max(nodeBounds.maxX, max(from.maxX, to.maxX)) + clearance
                let c1 = CGPoint(x: archX, y: from.midY)
                let c2 = CGPoint(x: archX, y: to.midY)
                let mid = cubicPoint(t: 0.5, p0: start, c1: c1, c2: c2, p3: end)
                return MermaidPositionedEdge(
                    edge: edge, start: start, control1: c1, control2: c2, end: end,
                    labelCenter: labelSize == nil ? nil : mid, labelSize: labelSize, isBackward: true
                )
            }
        }

        let start: CGPoint
        let end: CGPoint
        let c1: CGPoint
        let c2: CGPoint

        if isHorizontal {
            let goingRight = to.midX >= from.midX
            start = CGPoint(x: goingRight ? from.maxX : from.minX, y: from.midY + parallelOffset * 0.35)
            end = CGPoint(x: goingRight ? to.minX : to.maxX, y: to.midY + parallelOffset * 0.35)
            let dx = max(24, abs(end.x - start.x) * 0.45)
            let sign: CGFloat = goingRight ? 1 : -1
            c1 = CGPoint(x: start.x + sign * dx, y: start.y + parallelOffset)
            c2 = CGPoint(x: end.x - sign * dx, y: end.y + parallelOffset)
        } else {
            let goingDown = to.midY >= from.midY
            start = CGPoint(x: from.midX + parallelOffset * 0.35, y: goingDown ? from.maxY : from.minY)
            end = CGPoint(x: to.midX + parallelOffset * 0.35, y: goingDown ? to.minY : to.maxY)
            let dy = max(22, abs(end.y - start.y) * 0.45)
            let sign: CGFloat = goingDown ? 1 : -1
            c1 = CGPoint(x: start.x + parallelOffset, y: start.y + sign * dy)
            c2 = CGPoint(x: end.x + parallelOffset, y: end.y - sign * dy)
        }

        let labelCenter = labelSize == nil ? nil : cubicPoint(t: 0.5, p0: start, c1: c1, c2: c2, p3: end)
        return MermaidPositionedEdge(
            edge: edge,
            start: start,
            control1: c1,
            control2: c2,
            end: end,
            labelCenter: labelCenter,
            labelSize: labelSize,
            isBackward: false
        )
    }

    static func cubicPoint(t: CGFloat, p0: CGPoint, c1: CGPoint, c2: CGPoint, p3: CGPoint) -> CGPoint {
        let u = 1 - t
        let uu = u * u
        let tt = t * t
        let uuu = uu * u
        let ttt = tt * t
        let x = uuu * p0.x + 3 * uu * t * c1.x + 3 * u * tt * c2.x + ttt * p3.x
        let y = uuu * p0.y + 3 * uu * t * c1.y + 3 * u * tt * c2.y + ttt * p3.y
        return CGPoint(x: x, y: y)
    }

    static func edgeEnvelope(_ item: MermaidPositionedEdge) -> CGRect {
        var box = CGRect(origin: item.start, size: .zero)
        for t in stride(from: CGFloat(0.1), through: 1.0, by: 0.1) {
            let pt = cubicPoint(t: t, p0: item.start, c1: item.control1, c2: item.control2, p3: item.end)
            box = box.union(CGRect(origin: pt, size: .zero))
        }
        if let center = item.labelCenter, let size = item.labelSize {
            let labelRect = CGRect(
                x: center.x - size.width / 2,
                y: center.y - size.height / 2,
                width: size.width,
                height: size.height
            )
            box = box.union(labelRect)
        }
        return box
    }
}
