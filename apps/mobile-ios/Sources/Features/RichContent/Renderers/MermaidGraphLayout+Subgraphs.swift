import CoreGraphics
import Foundation

extension MermaidGraphLayoutEngine {
    static let subgraphTitleFontSize: CGFloat = 12.5
    static let subgraphTitleLineHeight: CGFloat = 17
    static let subgraphPaddingX: CGFloat = 16
    static let subgraphPaddingBottom: CGFloat = 16
    static let subgraphHeaderBodyGap: CGFloat = 12
    static let subgraphSiblingGap: CGFloat = 32
    static let portraitSubgraphSiblingGap: CGFloat = 24
    static let subgraphLayerGap: CGFloat = 64
    static let portraitSubgraphLayerGap: CGFloat = 48

    private struct LocalScopeLayout {
        let size: CGSize
        let nodes: [String: MermaidPositionedNode]
        let subgraphs: [String: MermaidPositionedSubgraph]
        let localDirections: [String: MermaidFlowDirection]
        let localVisualLayers: [String: Int]
    }

    private struct ScopeItem {
        let key: String
        let size: CGSize
        let isCluster: Bool
        let node: MermaidNode?
        let childLayout: LocalScopeLayout?
    }

    /// Hierarchical bottom-up compound layout for flowcharts containing `subgraph ... end` clusters.
    /// Groups member nodes inside crisp rounded containers, respects nested subgraphs and per-subgraph
    /// `direction`, prevents any node or sibling subgraph overlap, and routes cross-subgraph edges cleanly.
    static func layoutGraphWithSubgraphs(
        _ diagram: ParsedMermaidDiagram,
        effectiveDirection: MermaidFlowDirection? = nil,
        reflowToVertical: Bool = false
    ) -> MermaidGraphLayout {
        let rootDirection = effectiveDirection ?? diagram.direction
        let activeCanvasPadding = reflowToVertical ? portraitCanvasPadding : canvasPadding
        let activeNodeSiblingGap = reflowToVertical ? portraitSiblingGap : siblingGap
        let activeClusterSiblingGap = reflowToVertical ? portraitSubgraphSiblingGap : subgraphSiblingGap
        let activeClusterLayerGap = reflowToVertical ? portraitSubgraphLayerGap : subgraphLayerGap
        let activeVerticalBaseGap = reflowToVertical ? portraitVerticalLayerGap : baseVerticalLayerGap
        let nodes = Array(diagram.nodes.prefix(MermaidGraphParser.maxFlowNodes))
        let edges = Array(diagram.edges.prefix(MermaidGraphParser.maxFlowEdges))
        let subgraphs = Array(diagram.subgraphs.prefix(MermaidGraphParser.maxSubgraphs))

        guard !nodes.isEmpty || !subgraphs.isEmpty else {
            return MermaidGraphLayout(
                width: 200,
                height: 88,
                direction: rootDirection,
                nodes: [],
                edges: [],
                subgraphs: []
            )
        }

        let nodeByID = Dictionary(nodes.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let subgraphByID = Dictionary(subgraphs.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let subgraphOrder = Dictionary(
            subgraphs.enumerated().map { ($0.element.id, $0.offset) },
            uniquingKeysWith: { first, _ in first }
        )

        var childrenByParent: [String?: [MermaidSubgraph]] = [:]
        for sg in subgraphs {
            let parentKey: String? = sg.parentSubgraphID.flatMap { subgraphByID[$0] != nil ? $0 : nil }
            childrenByParent[parentKey, default: []].append(sg)
        }

        var depthByID: [String: Int] = [:]
        func computeDepth(_ id: String, visited: Set<String> = []) -> Int {
            if let cached = depthByID[id] { return cached }
            guard !visited.contains(id), let sg = subgraphByID[id], let parentID = sg.parentSubgraphID,
                  subgraphByID[parentID] != nil else {
                depthByID[id] = 0
                return 0
            }
            var nextVisited = visited
            nextVisited.insert(id)
            let d = computeDepth(parentID, visited: nextVisited) + 1
            depthByID[id] = d
            return d
        }
        for sg in subgraphs {
            _ = computeDepth(sg.id)
        }

        var ownerSubgraphByNodeID: [String: String] = [:]
        for sg in subgraphs {
            for memberID in sg.memberNodeIDs where nodeByID[memberID] != nil {
                ownerSubgraphByNodeID[memberID] = sg.id
            }
        }
        let topLevelNodes = nodes.filter { ownerSubgraphByNodeID[$0.id] == nil }

        var measuredByID: [String: (size: CGSize, lines: [String])] = [:]
        for node in nodes {
            measuredByID[node.id] = measureNode(node)
        }

        /// Resolves any node or subgraph ID to its direct item key inside `scopeID` (`nil` for root).
        func directItemKey(for entityID: String, inScope scopeID: String?) -> String? {
            if nodeByID[entityID] != nil {
                let owner = ownerSubgraphByNodeID[entityID]
                if owner == scopeID { return "node:\(entityID)" }
                var currentSG = owner
                var hops = 0
                while let sgID = currentSG, hops <= subgraphs.count {
                    hops += 1
                    let parent = subgraphByID[sgID]?.parentSubgraphID
                    let validParent = parent.flatMap { subgraphByID[$0] != nil ? $0 : nil }
                    if validParent == scopeID { return "sg:\(sgID)" }
                    currentSG = validParent
                }
                return nil
            }
            if subgraphByID[entityID] != nil {
                var currentSG: String? = entityID
                var hops = 0
                while let sgID = currentSG, hops <= subgraphs.count {
                    hops += 1
                    let parent = subgraphByID[sgID]?.parentSubgraphID
                    let validParent = parent.flatMap { subgraphByID[$0] != nil ? $0 : nil }
                    if validParent == scopeID { return "sg:\(sgID)" }
                    currentSG = validParent
                }
            }
            return nil
        }

        var rootVisualLayerByItemKey: [String: Int] = [:]

        func layoutScope(
            subgraph: MermaidSubgraph?,
            inheritedDirection: MermaidFlowDirection
        ) -> LocalScopeLayout {
            let resolvedSubgraphDirection = subgraph?.direction.map {
                reflowToVertical ? $0.portraitVerticalReflowed : $0
            }
            let effectiveDirection = resolvedSubgraphDirection ?? inheritedDirection
            let scopeID = subgraph?.id
            let childSGs = childrenByParent[scopeID] ?? []
            let directNodes: [MermaidNode] = if let subgraph {
                subgraph.memberNodeIDs.compactMap { nodeByID[$0] }
            } else {
                topLevelNodes
            }

            var items: [ScopeItem] = []
            for node in directNodes {
                let size = measuredByID[node.id]?.size ?? CGSize(width: 96, height: 44)
                items.append(ScopeItem(key: "node:\(node.id)", size: size, isCluster: false, node: node, childLayout: nil))
            }
            for childSG in childSGs {
                let childLayout = layoutScope(subgraph: childSG, inheritedDirection: effectiveDirection)
                items.append(
                    ScopeItem(
                        key: "sg:\(childSG.id)",
                        size: childLayout.size,
                        isCluster: true,
                        node: nil,
                        childLayout: childLayout
                    )
                )
            }

            // Build lifted edges strictly internal to this scope.
            var liftedEdges: [MermaidEdge] = []
            var seenPairs: Set<String> = []
            for edge in edges {
                guard let fromKey = directItemKey(for: edge.fromID, inScope: scopeID),
                      let toKey = directItemKey(for: edge.toID, inScope: scopeID),
                      fromKey != toKey
                else { continue }
                let pairKey = "\(fromKey)->\(toKey)"
                if seenPairs.insert(pairKey).inserted || edge.label != nil {
                    liftedEdges.append(
                        MermaidEdge(
                            id: "lifted-\(liftedEdges.count)",
                            fromID: fromKey,
                            toID: toKey,
                            label: edge.label,
                            isDashed: edge.isDashed,
                            hasArrowhead: edge.hasArrowhead,
                            isThick: edge.isThick
                        )
                    )
                }
            }

            let placed = placeScopeItems(
                items: items,
                liftedEdges: liftedEdges,
                direction: effectiveDirection,
                reflowToVertical: reflowToVertical,
                nodeSiblingGap: activeNodeSiblingGap,
                clusterSiblingGap: activeClusterSiblingGap,
                clusterLayerGap: activeClusterLayerGap,
                baseVerticalGap: activeVerticalBaseGap
            )

            if scopeID == nil {
                rootVisualLayerByItemKey = placed.visualLayerByKey
            }

            var positionedNodes: [String: MermaidPositionedNode] = [:]
            var positionedSubgraphs: [String: MermaidPositionedSubgraph] = [:]
            var localDirections: [String: MermaidFlowDirection] = [:]
            var localVisualLayers: [String: Int] = [:]

            for item in items {
                guard let itemRect = placed.rects[item.key] else { continue }
                if let node = item.node {
                    let measured = measuredByID[node.id] ?? (item.size, [node.label])
                    positionedNodes[node.id] = MermaidPositionedNode(
                        node: node,
                        rect: itemRect,
                        rank: placed.ranks[item.key] ?? 0,
                        laneIndex: placed.lanes[item.key] ?? 0,
                        wrappedLines: measured.lines
                    )
                    localDirections[node.id] = effectiveDirection
                    localVisualLayers[node.id] = placed.visualLayerByKey[item.key] ?? 0
                } else if let child = item.childLayout {
                    let dx = itemRect.minX
                    let dy = itemRect.minY
                    for (nID, pNode) in child.nodes {
                        positionedNodes[nID] = MermaidPositionedNode(
                            node: pNode.node,
                            rect: pNode.rect.offsetBy(dx: dx, dy: dy),
                            rank: pNode.rank,
                            laneIndex: pNode.laneIndex,
                            wrappedLines: pNode.wrappedLines
                        )
                    }
                    for (sgID, pSG) in child.subgraphs {
                        positionedSubgraphs[sgID] = MermaidPositionedSubgraph(
                            id: pSG.id,
                            title: pSG.title,
                            titleLines: pSG.titleLines,
                            parentSubgraphID: pSG.parentSubgraphID,
                            depth: pSG.depth,
                            rect: pSG.rect.offsetBy(dx: dx, dy: dy),
                            headerHeight: pSG.headerHeight
                        )
                    }
                    for (nID, dir) in child.localDirections { localDirections[nID] = dir }
                    for (nID, layer) in child.localVisualLayers { localVisualLayers[nID] = layer }
                }
            }

            var contentBounds = CGRect.null
            for pNode in positionedNodes.values { contentBounds = contentBounds.union(pNode.rect) }
            for pSG in positionedSubgraphs.values { contentBounds = contentBounds.union(pSG.rect) }
            if contentBounds.isNull {
                contentBounds = CGRect(x: 0, y: 0, width: 120, height: 44)
            }

            guard let subgraph else {
                return LocalScopeLayout(
                    size: contentBounds.size,
                    nodes: positionedNodes,
                    subgraphs: positionedSubgraphs,
                    localDirections: localDirections,
                    localVisualLayers: localVisualLayers
                )
            }

            let titleMaxW = max(contentBounds.width, 224)
            let titleLines = subgraph.title.isEmpty
                ? []
                : wrapLabel(subgraph.title, fontSize: subgraphTitleFontSize, maxLineWidth: titleMaxW)
            let titleWidth = titleLines
                .map { estimatedTextWidth($0, fontSize: subgraphTitleFontSize) }
                .max() ?? 0
            let headerHeight: CGFloat = titleLines.isEmpty
                ? 12
                : ceil(CGFloat(titleLines.count) * subgraphTitleLineHeight + 16)

            // Reserve interior space for intra-subgraph back-edges and self-loops so their curves
            // stay inside this subgraph container instead of crossing into sibling subgraphs.
            let directNodeIDSet = Set(directNodes.map(\.id))
            var intraBackCount = 0
            var intraBackMaxLabelHalfW: CGFloat = 0
            var intraSelfLoopMaxLabelW: CGFloat = 0
            var hasIntraSelfLoop = false
            let reversedAxis = (effectiveDirection == .rightLeft || effectiveDirection == .bottomTop)
            for edge in edges where directNodeIDSet.contains(edge.fromID) && directNodeIDSet.contains(edge.toID) {
                if edge.fromID == edge.toID {
                    hasIntraSelfLoop = true
                    let lw = measureEdgeLabel(edge.label)?.width ?? 0
                    intraSelfLoopMaxLabelW = max(intraSelfLoopMaxLabelW, lw)
                } else {
                    let fromL = localVisualLayers[edge.fromID] ?? 0
                    let toL = localVisualLayers[edge.toID] ?? 0
                    if fromL != toL && (reversedAxis ? (toL > fromL) : (toL < fromL)) {
                        intraBackCount += 1
                        let lw = measureEdgeLabel(edge.label)?.width ?? 0
                        intraBackMaxLabelHalfW = max(intraBackMaxLabelHalfW, lw / 2)
                    }
                }
            }

            let extraTopForArch: CGFloat = (effectiveDirection.isHorizontal && intraBackCount > 0)
                ? CGFloat(44 + (intraBackCount - 1) * 24)
                : 0
            let extraRightForBack: CGFloat = (!effectiveDirection.isHorizontal && intraBackCount > 0)
                ? CGFloat(44 + (intraBackCount - 1) * 24) + intraBackMaxLabelHalfW
                : 0
            let extraRightForSelf: CGFloat = hasIntraSelfLoop ? (52 + intraSelfLoopMaxLabelW) : 0
            let extraRight = max(extraRightForBack, extraRightForSelf)

            let boxWidth = ceil(max(
                contentBounds.width + subgraphPaddingX * 2 + extraRight,
                titleWidth + subgraphPaddingX * 2,
                152
            ))
            let boxHeight = ceil(
                headerHeight + subgraphHeaderBodyGap + extraTopForArch + contentBounds.height + subgraphPaddingBottom
            )
            let availableContentW = boxWidth - extraRight
            let innerShiftX = (availableContentW - contentBounds.width) / 2 - contentBounds.minX
            let innerShiftY = headerHeight + subgraphHeaderBodyGap + extraTopForArch - contentBounds.minY

            for (nID, pNode) in positionedNodes {
                positionedNodes[nID] = MermaidPositionedNode(
                    node: pNode.node,
                    rect: pNode.rect.offsetBy(dx: innerShiftX, dy: innerShiftY),
                    rank: pNode.rank,
                    laneIndex: pNode.laneIndex,
                    wrappedLines: pNode.wrappedLines
                )
            }
            for (sgID, pSG) in positionedSubgraphs {
                positionedSubgraphs[sgID] = MermaidPositionedSubgraph(
                    id: pSG.id,
                    title: pSG.title,
                    titleLines: pSG.titleLines,
                    parentSubgraphID: pSG.parentSubgraphID,
                    depth: pSG.depth,
                    rect: pSG.rect.offsetBy(dx: innerShiftX, dy: innerShiftY),
                    headerHeight: pSG.headerHeight
                )
            }

            positionedSubgraphs[subgraph.id] = MermaidPositionedSubgraph(
                id: subgraph.id,
                title: subgraph.title,
                titleLines: titleLines,
                parentSubgraphID: subgraph.parentSubgraphID,
                depth: depthByID[subgraph.id] ?? 0,
                rect: CGRect(x: 0, y: 0, width: boxWidth, height: boxHeight),
                headerHeight: headerHeight
            )

            return LocalScopeLayout(
                size: CGSize(width: boxWidth, height: boxHeight),
                nodes: positionedNodes,
                subgraphs: positionedSubgraphs,
                localDirections: localDirections,
                localVisualLayers: localVisualLayers
            )
        }

        let rootLayout = layoutScope(subgraph: nil, inheritedDirection: rootDirection)
        var positionedNodes = rootLayout.nodes
        var positionedSubgraphs = rootLayout.subgraphs

        // Route all edges (both intra-subgraph and cross-subgraph / subgraph-to-subgraph).
        var globalBounds = CGRect.null
        for pNode in positionedNodes.values { globalBounds = globalBounds.union(pNode.rect) }
        for pSG in positionedSubgraphs.values { globalBounds = globalBounds.union(pSG.rect) }

        let positionedEdges = routeCompoundEdges(
            edges: edges,
            positionedNodes: positionedNodes,
            positionedSubgraphs: positionedSubgraphs,
            ownerSubgraphByNodeID: ownerSubgraphByNodeID,
            localDirections: rootLayout.localDirections,
            localVisualLayers: rootLayout.localVisualLayers,
            rootVisualLayerByItemKey: rootVisualLayerByItemKey,
            directRootItemKey: { directItemKey(for: $0, inScope: nil) },
            diagramDirection: rootDirection,
            globalBounds: globalBounds
        )

        var fullBounds = globalBounds
        for item in positionedEdges {
            fullBounds = fullBounds.union(edgeEnvelope(item))
        }
        let shiftX = fullBounds.isNull ? 0 : (activeCanvasPadding - fullBounds.minX)
        let shiftY = fullBounds.isNull ? 0 : (activeCanvasPadding - fullBounds.minY)

        if abs(shiftX) > 0.5 || abs(shiftY) > 0.5 {
            for (id, placed) in positionedNodes {
                positionedNodes[id] = MermaidPositionedNode(
                    node: placed.node,
                    rect: placed.rect.offsetBy(dx: shiftX, dy: shiftY),
                    rank: placed.rank,
                    laneIndex: placed.laneIndex,
                    wrappedLines: placed.wrappedLines
                )
            }
            for (id, sg) in positionedSubgraphs {
                positionedSubgraphs[id] = MermaidPositionedSubgraph(
                    id: sg.id,
                    title: sg.title,
                    titleLines: sg.titleLines,
                    parentSubgraphID: sg.parentSubgraphID,
                    depth: sg.depth,
                    rect: sg.rect.offsetBy(dx: shiftX, dy: shiftY),
                    headerHeight: sg.headerHeight
                )
            }
        }

        let finalNodes = nodes.compactMap { positionedNodes[$0.id] }
        let finalSubgraphs = positionedSubgraphs.values.sorted { lhs, rhs in
            if lhs.depth != rhs.depth { return lhs.depth < rhs.depth }
            return (subgraphOrder[lhs.id] ?? 0) < (subgraphOrder[rhs.id] ?? 0)
        }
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
            direction: rootDirection,
            nodes: finalNodes,
            edges: finalEdges,
            subgraphs: finalSubgraphs
        )
    }

    // MARK: - Scope Item Placement

    private struct PlacedScopeItems {
        let rects: [String: CGRect]
        let ranks: [String: Int]
        let lanes: [String: Int]
        let visualLayerByKey: [String: Int]
    }

    private static func placeScopeItems(
        items: [ScopeItem],
        liftedEdges: [MermaidEdge],
        direction: MermaidFlowDirection,
        reflowToVertical: Bool,
        nodeSiblingGap: CGFloat,
        clusterSiblingGap: CGFloat,
        clusterLayerGap: CGFloat,
        baseVerticalGap: CGFloat
    ) -> PlacedScopeItems {
        guard !items.isEmpty else {
            return PlacedScopeItems(rects: [:], ranks: [:], lanes: [:], visualLayerByKey: [:])
        }

        let syntheticNodes = items.map { MermaidNode(id: $0.key, label: $0.key, shape: .rectangle) }
        let itemByKey = Dictionary(items.map { ($0.key, $0) }, uniquingKeysWith: { first, _ in first })
        let ranks = computeRanks(nodes: syntheticNodes, edges: liftedEdges)
        let maxRank = min(ranks.values.max() ?? 0, maxLayoutLayers - 1)
        let nodesByRank = Dictionary(grouping: syntheticNodes) { min(max(ranks[$0.id] ?? 0, 0), maxRank) }

        let rankOrder: [Int] = (direction == .rightLeft || direction == .bottomTop)
            ? Array((0...maxRank).reversed())
            : Array(0...maxRank)
        let rawLayers = rankOrder.compactMap { rank -> [MermaidNode]? in
            guard let group = nodesByRank[rank], !group.isEmpty else { return nil }
            return group
        }

        var layers = reduceLayerCrossings(layers: rawLayers, edges: liftedEdges)
        let isHorizontal = direction.isHorizontal
        let hasClusters = items.contains(where: \.isCluster)
        if reflowToVertical && !isHorizontal && hasClusters {
            var incidentKeys: Set<String> = []
            for edge in liftedEdges {
                incidentKeys.insert(edge.fromID)
                incidentKeys.insert(edge.toID)
            }
            var stackedLayers: [[MermaidNode]] = []
            var disconnectedClusters: [MermaidNode] = []
            for layer in layers {
                var kept: [MermaidNode] = []
                for node in layer {
                    if itemByKey[node.id]?.isCluster == true && !incidentKeys.contains(node.id) {
                        disconnectedClusters.append(node)
                    } else {
                        kept.append(node)
                    }
                }
                if !kept.isEmpty { stackedLayers.append(kept) }
            }
            for cluster in disconnectedClusters {
                stackedLayers.append([cluster])
            }
            if !stackedLayers.isEmpty { layers = stackedLayers }
        }

        let visualLayerByKey = buildLayerIndexMap(layers: layers)
        let perpGap = hasClusters ? clusterSiblingGap : nodeSiblingGap

        var layerGaps = computeLayerGaps(
            layers: layers,
            edges: liftedEdges,
            visualLayerByID: visualLayerByKey,
            isHorizontal: isHorizontal,
            baseVerticalGap: baseVerticalGap
        )
        if hasClusters {
            layerGaps = layerGaps.map { max($0, clusterLayerGap) }
        }

        var visualPredecessors: [String: [String]] = [:]
        for edge in liftedEdges {
            guard let fromL = visualLayerByKey[edge.fromID],
                  let toL = visualLayerByKey[edge.toID],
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
                let size = itemByKey[node.id]?.size ?? CGSize(width: 96, height: 44)
                return isHorizontal ? size.width : size.height
            }.max() ?? 44
        }

        let perpSpans: [CGFloat] = layers.map { layer in
            let sum = layer.reduce(CGFloat(0)) { partial, node in
                let size = itemByKey[node.id]?.size ?? CGSize(width: 96, height: 44)
                return partial + (isHorizontal ? size.height : size.width)
            }
            return sum + perpGap * CGFloat(max(0, layer.count - 1))
        }
        let maxPerpSpan = perpSpans.max() ?? 44
        let defaultAxisCenter = maxPerpSpan / 2

        var primaryCursor: CGFloat = 0
        var rects: [String: CGRect] = [:]
        var lanes: [String: Int] = [:]

        for (layerIdx, layer) in layers.enumerated() {
            let layerPrimarySpan = primarySpans[layerIdx]
            let perpSizes: [CGFloat] = layer.map { node in
                let size = itemByKey[node.id]?.size ?? CGSize(width: 96, height: 44)
                return isHorizontal ? size.height : size.width
            }

            var desiredCenters: [CGFloat] = []
            for node in layer {
                let preds = visualPredecessors[node.id] ?? []
                let placedPreds = preds.compactMap { rects[$0] }
                if !placedPreds.isEmpty {
                    let avg = placedPreds.reduce(CGFloat(0)) { partial, rect in
                        partial + (isHorizontal ? rect.midY : rect.midX)
                    } / CGFloat(placedPreds.count)
                    desiredCenters.append(avg)
                } else {
                    desiredCenters.append(defaultAxisCenter)
                }
            }

            let resolvedCenters = resolveNonOverlappingCenters(
                desiredCenters: desiredCenters,
                sizes: perpSizes,
                gap: perpGap
            )

            for (laneIdx, node) in layer.enumerated() {
                guard let item = itemByKey[node.id] else { continue }
                let size = item.size
                let perpCenter = resolvedCenters[laneIdx]
                let rect: CGRect
                if isHorizontal {
                    // Align sibling cluster columns on their leading edge so subgraph titles line up cleanly.
                    let x = item.isCluster ? primaryCursor : (primaryCursor + (layerPrimarySpan - size.width) / 2)
                    let y = perpCenter - size.height / 2
                    rect = CGRect(x: x, y: y, width: size.width, height: size.height)
                } else {
                    let x = perpCenter - size.width / 2
                    let y = item.isCluster ? primaryCursor : (primaryCursor + (layerPrimarySpan - size.height) / 2)
                    rect = CGRect(x: x, y: y, width: size.width, height: size.height)
                }
                rects[item.key] = rect
                lanes[item.key] = laneIdx
            }

            primaryCursor += layerPrimarySpan + (layerIdx < layerGaps.count ? layerGaps[layerIdx] : 0)
        }

        return PlacedScopeItems(rects: rects, ranks: ranks, lanes: lanes, visualLayerByKey: visualLayerByKey)
    }

    // MARK: - Compound & Cross-Subgraph Edge Routing

    private static func routeCompoundEdges(
        edges: [MermaidEdge],
        positionedNodes: [String: MermaidPositionedNode],
        positionedSubgraphs: [String: MermaidPositionedSubgraph],
        ownerSubgraphByNodeID: [String: String],
        localDirections: [String: MermaidFlowDirection],
        localVisualLayers: [String: Int],
        rootVisualLayerByItemKey: [String: Int],
        directRootItemKey: (String) -> String?,
        diagramDirection: MermaidFlowDirection,
        globalBounds: CGRect
    ) -> [MermaidPositionedEdge] {
        var pairTotals: [String: Int] = [:]
        for edge in edges {
            pairTotals["\(edge.fromID)->\(edge.toID)", default: 0] += 1
        }
        var pairSeen: [String: Int] = [:]
        var intraNodeBoundsBySubgraph: [String: CGRect] = [:]
        for (nodeID, placed) in positionedNodes {
            if let owner = ownerSubgraphByNodeID[nodeID] {
                if let existing = intraNodeBoundsBySubgraph[owner] {
                    intraNodeBoundsBySubgraph[owner] = existing.union(placed.rect)
                } else {
                    intraNodeBoundsBySubgraph[owner] = placed.rect
                }
            }
        }
        var intraBackIndexBySubgraph: [String: Int] = [:]
        var globalBackEdgeIndex = 0

        return edges.compactMap { edge in
            guard let fromRect = positionedNodes[edge.fromID]?.rect ?? positionedSubgraphs[edge.fromID]?.rect,
                  let toRect = positionedNodes[edge.toID]?.rect ?? positionedSubgraphs[edge.toID]?.rect
            else { return nil }

            let pairKey = "\(edge.fromID)->\(edge.toID)"
            let slotIndex = pairSeen[pairKey, default: 0]
            pairSeen[pairKey] = slotIndex + 1
            let slotCount = pairTotals[pairKey, default: 1]
            let parallelOffset = (CGFloat(slotIndex) - CGFloat(slotCount - 1) / 2) * 18

            let fromOwner = ownerSubgraphByNodeID[edge.fromID]
            let toOwner = ownerSubgraphByNodeID[edge.toID]
            let sameSubgraph = (fromOwner != nil && fromOwner == toOwner
                && positionedNodes[edge.fromID] != nil && positionedNodes[edge.toID] != nil)

            let edgeDirection: MermaidFlowDirection
            let sameLayer: Bool
            let isBackward: Bool
            let boundsForArch: CGRect
            let archIndex: Int

            if sameSubgraph, let sgID = fromOwner {
                let dir = localDirections[edge.fromID] ?? diagramDirection
                edgeDirection = dir
                let fromL = localVisualLayers[edge.fromID] ?? 0
                let toL = localVisualLayers[edge.toID] ?? 0
                sameLayer = (fromL == toL) && (edge.fromID != edge.toID)
                let reversedAxis = (dir == .rightLeft || dir == .bottomTop)
                isBackward = (edge.fromID != edge.toID)
                    && !sameLayer
                    && (reversedAxis ? (toL > fromL) : (toL < fromL))
                boundsForArch = intraNodeBoundsBySubgraph[sgID] ?? fromRect.union(toRect)
                if isBackward {
                    archIndex = intraBackIndexBySubgraph[sgID, default: 0]
                    intraBackIndexBySubgraph[sgID] = archIndex + 1
                } else {
                    archIndex = 0
                }
            } else {
                let dx = abs(toRect.midX - fromRect.midX)
                let dy = abs(toRect.midY - fromRect.midY)
                let fromRoot = directRootItemKey(edge.fromID).flatMap { rootVisualLayerByItemKey[$0] }
                let toRoot = directRootItemKey(edge.toID).flatMap { rootVisualLayerByItemKey[$0] }
                let sameRootLayer = (fromRoot != nil && fromRoot == toRoot && edge.fromID != edge.toID)
                if sameRootLayer {
                    edgeDirection = (dx >= dy) ? .leftRight : .topDown
                    sameLayer = false
                    isBackward = false
                } else {
                    let computedBackward: Bool
                    if let fL = fromRoot, let tL = toRoot {
                        let reversedAxis = (diagramDirection == .rightLeft || diagramDirection == .bottomTop)
                        computedBackward = reversedAxis ? (tL > fL) : (tL < fL)
                    } else {
                        computedBackward = false
                    }
                    isBackward = computedBackward
                    sameLayer = false
                    // Keep backward cross-subgraph edges on the diagram's primary axis so TB/BT
                    // back-edges arch cleanly outside `globalBounds.maxX` instead of cutting through upper clusters.
                    if computedBackward {
                        edgeDirection = diagramDirection
                    } else {
                        edgeDirection = (dx > dy * 1.25 && !diagramDirection.isHorizontal) ? .leftRight : diagramDirection
                    }
                }
                boundsForArch = globalBounds
                if isBackward {
                    archIndex = globalBackEdgeIndex
                    globalBackEdgeIndex += 1
                } else {
                    archIndex = 0
                }
            }

            return routeEdge(
                edge: edge,
                from: fromRect,
                to: toRect,
                direction: edgeDirection,
                isBackward: isBackward,
                sameLayer: sameLayer,
                parallelOffset: parallelOffset,
                backArchIndex: archIndex,
                nodeBounds: boundsForArch
            )
        }
    }
}
