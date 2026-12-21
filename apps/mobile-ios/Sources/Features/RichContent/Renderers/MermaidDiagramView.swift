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
/// - Renders real 2D layered vector diagrams via `MermaidGraphLayoutEngine` + `MermaidGraphCanvasView`
///   and `MermaidSequenceCanvasView`, wrapped in horizontal scroll for wide graphs.
/// - Diagram / Source toggle, Copy source button, tap-to-fullscreen PNG export, and optional expand callback.
/// - Renders pre-rendered SVG through hardened `LiveHtmlWebView(mode: .svg, chromeStyle: .embedded, fullscreen: false)`
///   so inline SVGs still obey `GoatWebViewLRUPolicy` (`2/1/0`).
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
                    interactiveDiagramPreview(parsed: parsed)
                        .threadMediaViewer(
                            isPresented: Binding(get: { expandedDiagram != nil }, set: {
                                guard !$0 else { return }
                                if let expandedDiagram { MermaidDiagramExport.discard(expandedDiagram) }
                                expandedDiagram = nil
                            }),
                            items: expandedDiagram.map { [MermaidDiagramExport.viewerItem($0)] } ?? [],
                            index: 0,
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

    // MARK: - Interactive & Exportable Native Vector Previews

    @ViewBuilder
    private func interactiveDiagramPreview(parsed: ParsedMermaidDiagram) -> some View {
        switch parsed.diagramType {
        case .flowchart, .state, .classDiagram, .erDiagram:
            let layout = MermaidGraphLayoutEngine.layoutGraph(parsed)
            if staticRendering {
                MermaidGraphCanvasView(
                    layout: layout,
                    palette: palette,
                    colorScheme: colorScheme,
                    fitToContainer: true
                )
                .padding(8)
            } else {
                // Wide LR diagrams scroll smoothly without squishing Korean labels; tapping opens 3x fullscreen PNG.
                ScrollView(.horizontal, showsIndicators: true) {
                    Button {
                        haptics?.selectionTick()
                        expandedDiagram = MermaidDiagramExport.png(
                            MermaidGraphCanvasView(
                                layout: layout,
                                palette: palette,
                                colorScheme: colorScheme,
                                fitToContainer: true
                            ),
                            palette: palette,
                            colorScheme: colorScheme,
                            width: Self.exportWidth(for: CGSize(width: layout.width, height: layout.height))
                        )
                    } label: {
                        MermaidGraphCanvasView(
                            layout: layout,
                            palette: palette,
                            colorScheme: colorScheme,
                            fitToContainer: false
                        )
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Mermaid diagram")
                    .accessibilityHint("Opens the diagram full screen")
                    .padding(8)
                }
                .frame(height: layout.height + 16)
            }

        case .sequence:
            let layout = MermaidGraphLayoutEngine.layoutSequence(parsed)
            if staticRendering {
                MermaidSequenceCanvasView(
                    layout: layout,
                    palette: palette,
                    colorScheme: colorScheme,
                    fitToContainer: true
                )
                .padding(8)
            } else {
                ScrollView(.horizontal, showsIndicators: true) {
                    Button {
                        haptics?.selectionTick()
                        expandedDiagram = MermaidDiagramExport.png(
                            MermaidSequenceCanvasView(
                                layout: layout,
                                palette: palette,
                                colorScheme: colorScheme,
                                fitToContainer: true
                            ),
                            palette: palette,
                            colorScheme: colorScheme,
                            width: Self.exportWidth(for: CGSize(width: layout.width, height: layout.height))
                        )
                    } label: {
                        MermaidSequenceCanvasView(
                            layout: layout,
                            palette: palette,
                            colorScheme: colorScheme,
                            fitToContainer: false
                        )
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Mermaid diagram")
                    .accessibilityHint("Opens the diagram full screen")
                    .padding(8)
                }
                .frame(height: layout.height + 16)
            }

        case .xyChart:
            Button {
                haptics?.selectionTick()
                expandedDiagram = MermaidDiagramExport.png(
                    xyChartPreview(parsed: parsed),
                    palette: palette,
                    colorScheme: colorScheme
                )
            } label: {
                xyChartPreview(parsed: parsed).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Mermaid diagram")
            .accessibilityHint("Opens the diagram full screen")

        case .unknown:
            fallbackPreview(parsed: parsed)
        }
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

    /// Bounds the longest exported PNG side to `<= 3072 px` (`<= 1024 pt` at 3x), matching RN/Android
    /// so tall vertical `TD` or wide `LR` diagrams never exceed Metal's texture limits.
    nonisolated static func exportWidth(for layoutSize: CGSize) -> CGFloat {
        let safeW = max(layoutSize.width, 1)
        let safeH = max(layoutSize.height, 1)
        let longest = max(safeW, safeH)
        let targetLongest = min(max(longest, 320), 1_024)
        let scale = targetLongest / longest
        return max(48, floor(safeW * scale))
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
            if parsed.subgraphs.isEmpty {
                return "Mermaid \(parsed.diagramType.displayName.lowercased()) diagram with \(parsed.nodes.count) nodes and \(parsed.edges.count) connections"
            }
            return "Mermaid \(parsed.diagramType.displayName.lowercased()) diagram with \(parsed.subgraphs.count) groups, \(parsed.nodes.count) nodes, and \(parsed.edges.count) connections"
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
