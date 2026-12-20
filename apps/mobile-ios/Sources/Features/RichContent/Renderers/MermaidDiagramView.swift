import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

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
