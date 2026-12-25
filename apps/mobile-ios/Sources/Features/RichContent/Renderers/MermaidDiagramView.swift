import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - MermaidDiagramView

/// Native SwiftUI Mermaid diagram renderer matching RN `MermaidCodeBlock.tsx`:
/// - Renders simple flowchart, sequence, state, class, ER, and xychart diagrams via native vector canvases
///   (`MermaidGraphLayoutEngine` + `MermaidGraphCanvasView` / `MermaidSequenceCanvasView`).
/// - Renders ALL 33 Mermaid diagram types (including `gantt`, `pie`, `gitGraph`, `mindmap`, `timeline`, `journey`,
///   `quadrantChart`, `requirement`, `c4`, `sankey`, `block`, `packet`, `kanban`, `architecture`, `radar`,
///   `treemap`, `info`, `agentflow`, `usecase`, `railroad`, `treeView`, `venn`, `cynefin`, `wardley`,
///   `swimlane`, `ishikawa`, `eventmodeling`, plus advanced syntax for the core 6 types) offline via
///   `MermaidPeleEngine` (`pele 1.8.0` + Apple `JavaScriptCore`) through hardened
///   `LiveHtmlWebView(mode: .svg, chromeStyle: .embedded, fullscreen: false)`.
/// - Diagram / Source toggle, Copy source button, tap-to-fullscreen viewer, and optional expand callback.
public struct MermaidDiagramView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @Environment(\.goatHaptics) private var haptics
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    #endif

    public let source: String
    public let preRenderedSVG: String?
    public let slotID: String?
    public let availableWidth: CGFloat?
    public let onExpand: ((MermaidExpandPayload) -> Void)?

    @State private var showSource: Bool = false
    @State private var didCopy: Bool = false
    @State private var expandedDiagram: URL?
    @State private var isSVGFullscreenPresented: Bool = false
    @State private var generatedSlotID: String = UUID().uuidString
    @State private var measuredWidth: CGFloat?
    @State private var directionPreference: MermaidDirectionPreference
    @State private var peleResult: MermaidPeleRenderResult?
    @State private var peleRenderedSource: String?

    /// Minimum inline scale before falling back to horizontal scrolling so node text stays `>= 12pt`.
    private static let minInlineFitScale: CGFloat = 0.92

    public init(
        source: String,
        preRenderedSVG: String? = nil,
        slotID: String? = nil,
        availableWidth: CGFloat? = nil,
        initialDirectionPreference: MermaidDirectionPreference = .auto,
        onExpand: ((MermaidExpandPayload) -> Void)? = nil
    ) {
        self.source = source
        self.preRenderedSVG = preRenderedSVG
        self.slotID = slotID
        self.availableWidth = availableWidth
        self._directionPreference = State(initialValue: initialDirectionPreference)
        self.onExpand = onExpand
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private var isCompactHorizontalSizeClass: Bool {
        #if os(iOS)
        return horizontalSizeClass == .compact
        #else
        return false
        #endif
    }

    private var effectiveViewportWidth: CGFloat? {
        Self.resolvedViewportWidth(
            explicitWidth: availableWidth,
            measuredWidth: measuredWidth,
            isCompactHorizontalSizeClass: isCompactHorizontalSizeClass
        )
    }

    private var effectiveSlotID: String {
        if let slotID, !slotID.isEmpty {
            return slotID
        }
        return "mermaid-svg:\(generatedSlotID)"
    }

    private var activePeleResult: MermaidPeleRenderResult? {
        if peleRenderedSource == source, let peleResult {
            return peleResult
        }
        return MermaidPeleEngine.shared.cachedResult(for: source)
    }

    public var body: some View {
        let parsed = MermaidParser.parse(source)
        let hasPreRenderedSVG = preRenderedSVG?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
        let needsPeleRender = !hasPreRenderedSVG && parsed.isFallback
        let currentPeleResult = needsPeleRender ? activePeleResult : nil
        let effectiveDiagramType = Self.resolvedDiagramType(
            parsed: parsed,
            source: source,
            peleResult: currentPeleResult
        )
        let rawSVGForDisplay: String? = {
            if let preRenderedSVG, hasPreRenderedSVG { return preRenderedSVG }
            if case .ready(let diagram) = currentPeleResult { return diagram.svg }
            return nil
        }()
        let themedSVGFragment = rawSVGForDisplay.map { themedSVG($0) }
        let canToggleSource = !parsed.isFallback || themedSVGFragment != nil
        let viewportWidth = effectiveViewportWidth
        let autoReflows = MermaidGraphLayoutEngine.shouldReflowToVertical(
            diagram: parsed,
            availableWidth: viewportWidth,
            preference: .auto
        )
        let isReflowedVertical = MermaidGraphLayoutEngine.shouldReflowToVertical(
            diagram: parsed,
            availableWidth: viewportWidth,
            preference: directionPreference
        )

        VStack(alignment: .leading, spacing: 0) {
            headerBar(
                parsed: parsed,
                diagramType: effectiveDiagramType,
                canToggleSource: canToggleSource,
                rawSVG: rawSVGForDisplay,
                hasSVGDisplay: themedSVGFragment != nil,
                isReflowedVertical: isReflowedVertical,
                autoReflows: autoReflows
            )

            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)

            Group {
                if showSource && canToggleSource {
                    sourceCodeView
                } else if let svgFragment = themedSVGFragment {
                    svgDiagramPreview(
                        fragment: svgFragment,
                        rawSVG: rawSVGForDisplay,
                        diagramType: effectiveDiagramType
                    )
                } else if !parsed.isFallback {
                    interactiveDiagramPreview(
                        parsed: parsed,
                        viewportWidth: viewportWidth,
                        confirmedWidth: availableWidth ?? measuredWidth
                    )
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
                } else if case .error(let message) = currentPeleResult {
                    errorPreview(message: message, rawSource: source)
                } else {
                    loadingPreview
                }
            }
        }
        .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        .onGeometryChange(for: CGFloat.self) { proxy in
            proxy.size.width
        } action: { newWidth in
            guard newWidth.isFinite, newWidth > 0 else { return }
            if let current = measuredWidth, abs(current - newWidth) < 1 { return }
            measuredWidth = newWidth
        }
        .task(id: "\(needsPeleRender):\(source)") {
            guard needsPeleRender else { return }
            if let cached = MermaidPeleEngine.shared.cachedResult(for: source) {
                peleRenderedSource = source
                peleResult = cached
                return
            }
            let rendered = await MermaidPeleEngine.shared.render(source)
            guard !Task.isCancelled else { return }
            peleRenderedSource = source
            peleResult = rendered
        }
        .onChange(of: source) { _, _ in
            showSource = false
            didCopy = false
            isSVGFullscreenPresented = false
        }
        .sheet(isPresented: $isSVGFullscreenPresented) {
            MermaidSVGFullscreenSheet(
                fragment: themedSVGFragment,
                diagramType: effectiveDiagramType
            ) {
                isSVGFullscreenPresented = false
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(accessibilitySummary(
            for: parsed,
            diagramType: effectiveDiagramType,
            peleResult: currentPeleResult,
            hasPreRenderedSVG: hasPreRenderedSVG
        ))
    }

    private func headerBar(
        parsed: ParsedMermaidDiagram,
        diagramType: MermaidDiagramType,
        canToggleSource: Bool,
        rawSVG: String?,
        hasSVGDisplay: Bool,
        isReflowedVertical: Bool,
        autoReflows: Bool
    ) -> some View {
        HStack(spacing: 4) {
            // RN header: "Mermaid", icon-only Show code / Show diagram and Copy code (`MermaidCodeBlock.tsx:121-140`).
            Text("Mermaid")
                .font(ThreadRNFeedStyle.codeHeaderFont)
                .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                .lineLimit(1)

            Spacer(minLength: 8)

            if Self.isDirectionToggleVisible(
                for: parsed,
                showSource: showSource,
                preRenderedSVG: preRenderedSVG
            ) {
                directionToggleButton(
                    isReflowedVertical: isReflowedVertical,
                    autoReflows: autoReflows
                )
            }

            if canToggleSource {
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
                .accessibilityLabel(showSource ? GoatL10n.sourceText("Show diagram", locale: effectiveLocale) : GoatL10n.sourceText("Show code", locale: effectiveLocale))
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
            .accessibilityLabel(GoatL10n.sourceText("Copy Mermaid source", locale: effectiveLocale))

            if onExpand != nil || hasSVGDisplay {
                Button {
                    triggerExpand(diagramType: diagramType, rawSVG: rawSVG)
                } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Expand Mermaid diagram fullscreen", locale: effectiveLocale))
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, 4)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
    }

    private func triggerExpand(diagramType: MermaidDiagramType, rawSVG: String?) {
        haptics?.selectionTick()
        if let onExpand {
            onExpand(
                MermaidExpandPayload(
                    diagramType: diagramType,
                    source: source,
                    preRenderedSVG: rawSVG ?? preRenderedSVG
                )
            )
        } else {
            isSVGFullscreenPresented = true
        }
    }

    private func svgDiagramPreview(
        fragment: String,
        rawSVG: String?,
        diagramType: MermaidDiagramType
    ) -> some View {
        let slotKey = effectiveSlotID
        return MermaidSVGTapExpandHost(slotID: slotKey) {
            triggerExpand(diagramType: diagramType, rawSVG: rawSVG)
        } content: {
            LiveHtmlWebView(
                fragment: fragment,
                mode: .svg,
                chromeStyle: .embedded,
                title: "Mermaid · \(diagramType.localizedName(locale: effectiveLocale))",
                slotID: slotKey,
                minHeight: 88,
                maxHeight: 480,
                fullscreen: false
            )
        }
    }

    private func directionToggleButton(
        isReflowedVertical: Bool,
        autoReflows: Bool
    ) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let isOverridden = (isReflowedVertical != autoReflows)
        let label = Self.directionToggleLabel(isVertical: isReflowedVertical, locale: effectiveLocale)
        let accessibilityActionLabel = isReflowedVertical
            ? GoatL10n.sourceText("Switch diagram to original horizontal layout", locale: effectiveLocale)
            : GoatL10n.sourceText("Switch diagram to vertical layout", locale: effectiveLocale)

        return Button {
            haptics?.selectionTick()
            let nextVertical = !isReflowedVertical
            directionPreference = (nextVertical == autoReflows)
                ? .auto
                : (nextVertical ? .vertical : .original)
        } label: {
            HStack(spacing: 4) {
                Image(systemName: isReflowedVertical ? "arrow.up.arrow.down" : "arrow.left.arrow.right")
                    .font(.system(size: 11, weight: .semibold))
                Text(label)
                    .font(.system(size: 12, weight: .medium))
                    .lineLimit(1)
            }
            .foregroundStyle(
                isOverridden
                    ? palette.foreground.color
                    : ThreadRNFeedStyle.footerSecondaryInk(for: palette).color
            )
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(
                Capsule(style: .continuous)
                    .fill(isOverridden ? palette.recessedTray.color : Color.clear)
            )
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityActionLabel)
        .accessibilityValue(label)
    }

    // MARK: - Interactive & Exportable Native Vector Previews

    @ViewBuilder
    private func interactiveDiagramPreview(
        parsed: ParsedMermaidDiagram,
        viewportWidth: CGFloat?,
        confirmedWidth: CGFloat?
    ) -> some View {
        switch parsed.diagramType {
        case .flowchart, .state, .classDiagram, .erDiagram:
            let layout = MermaidGraphLayoutEngine.layoutGraph(
                parsed,
                availableWidth: viewportWidth,
                directionPreference: directionPreference
            )
            if staticRendering {
                MermaidGraphCanvasView(
                    layout: layout,
                    palette: palette,
                    colorScheme: colorScheme,
                    fitToContainer: true
                )
                .frame(maxWidth: layout.width)
                .frame(minWidth: 0, maxWidth: .infinity, alignment: .center)
                .padding(8)
            } else {
                let innerWidth = confirmedWidth
                    .flatMap { ($0.isFinite && $0 > 0) ? max(120, $0 - 16) : nil }
                let fitsNatively = innerWidth.map { layout.width <= $0 } ?? false
                let fitsWithGentleScale = innerWidth.map {
                    layout.width > $0 && ($0 / max(layout.width, 1)) >= Self.minInlineFitScale
                } ?? false

                if fitsNatively {
                    graphFullscreenButton(layout: layout, fitToContainer: false)
                        .frame(minWidth: 0, maxWidth: .infinity, alignment: .center)
                        .clipped()
                        .padding(8)
                } else if fitsWithGentleScale, let innerWidth {
                    let scale = innerWidth / max(layout.width, 1)
                    graphFullscreenButton(layout: layout, fitToContainer: true)
                        .frame(width: innerWidth, height: ceil(layout.height * scale))
                        .frame(minWidth: 0, maxWidth: .infinity, alignment: .center)
                        .clipped()
                        .padding(8)
                } else {
                    // Wide diagrams (e.g. Original LR or multi-column TB) scroll smoothly at 1:1 legibility.
                    ScrollView(.horizontal, showsIndicators: true) {
                        graphFullscreenButton(layout: layout, fitToContainer: false)
                            .padding(8)
                    }
                    .frame(height: layout.height + 16)
                }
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
                    .accessibilityLabel(GoatL10n.sourceText("Mermaid diagram", locale: effectiveLocale))
                    .accessibilityHint(GoatL10n.sourceText("Opens the diagram full screen", locale: effectiveLocale))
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
            .accessibilityLabel(GoatL10n.sourceText("Mermaid diagram", locale: effectiveLocale))
            .accessibilityHint(GoatL10n.sourceText("Opens the diagram full screen", locale: effectiveLocale))

        default:
            loadingPreview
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

    // MARK: - Source, Loading & Explicit Error Views

    private var sourceCodeView: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Text(source)
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
                .padding(12)
        }
    }

    private var loadingPreview: some View {
        HStack(spacing: 8) {
            ProgressView()
                .controlSize(.small)
                .tint(palette.foregroundMuted.color)
            Text(GoatL10n.sourceText("Rendering diagram…", locale: effectiveLocale))
                .font(.system(size: 12, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity, minHeight: 88, alignment: .center)
        .padding(12)
    }

    /// The engine keeps its results, so its own messages are translated here. A syntax error from Mermaid stays as it is.
    private static func shownError(_ message: String, locale: Locale) -> String {
        switch message {
        case "Empty Mermaid diagram.": GoatL10n.sourceText("Empty Mermaid diagram.", locale: locale)
        case "The diagram could not be rendered.": GoatL10n.sourceText("The diagram could not be rendered.", locale: locale)
        case "The diagram rendered with invalid dimensions.": GoatL10n.sourceText("The diagram rendered with invalid dimensions.", locale: locale)
        case "The diagram renderer failed to load.": GoatL10n.sourceText("The diagram renderer failed to load.", locale: locale)
        case "Diagram source exceeds the \(MermaidPeleEngine.maxSourceCharacters) character limit.":
            GoatL10n.sourceText("Diagram source exceeds the \(MermaidPeleEngine.maxSourceCharacters) character limit.", locale: locale)
        default: message
        }
    }

    /// Explicit syntax/render error banner + source matching RN `MermaidCodeBlock.tsx:141-145`.
    private func errorPreview(message: String, rawSource: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(GoatL10n.sourceText("Unable to render diagram: \(Self.shownError(message, locale: effectiveLocale))", locale: effectiveLocale))
                .font(.system(size: 12, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
            let code = Text(verbatim: rawSource)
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

    private func graphFullscreenButton(
        layout: MermaidGraphLayout,
        fitToContainer: Bool
    ) -> some View {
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
                fitToContainer: fitToContainer
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.sourceText("Mermaid diagram", locale: effectiveLocale))
        .accessibilityHint(GoatL10n.sourceText("Opens the diagram full screen", locale: effectiveLocale))
    }

    /// Resolves the inline width used for automatic portrait vertical reflow:
    /// explicit override > live measured width > iOS compact size class Frame-0 default (390pt).
    nonisolated static func resolvedViewportWidth(
        explicitWidth: CGFloat?,
        measuredWidth: CGFloat?,
        isCompactHorizontalSizeClass: Bool
    ) -> CGFloat? {
        if let explicitWidth, explicitWidth.isFinite, explicitWidth > 0 {
            return explicitWidth
        }
        if let measuredWidth, measuredWidth.isFinite, measuredWidth > 0 {
            return measuredWidth
        }
        return isCompactHorizontalSizeClass ? 390 : nil
    }

    /// Direction toggle is only surfaced for originally horizontal (`LR`/`RL`) flowcharts/state graphs
    /// when rendering the native vector diagram (stays silent on `TD`/`BT`/sequence/xychart/source/SVG).
    nonisolated static func isDirectionToggleVisible(
        for parsed: ParsedMermaidDiagram,
        showSource: Bool,
        preRenderedSVG: String?
    ) -> Bool {
        let hasSVG = preRenderedSVG?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
        return !showSource && !hasSVG && !parsed.isFallback && parsed.supportsPortraitVerticalReflow
    }

    nonisolated static func directionToggleLabel(isVertical: Bool, isKorean: Bool) -> String {
        directionToggleLabel(isVertical: isVertical, locale: Locale(identifier: isKorean ? "ko" : "en"))
    }

    nonisolated static func directionToggleLabel(isVertical: Bool, locale: Locale) -> String {
        isVertical ? GoatL10n.sourceText("Vertical", locale: locale) : GoatL10n.sourceText("Original", locale: locale)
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

    nonisolated static func shouldTriggerSVGTapExpand(slotID: String, isSlotActive: Bool) -> Bool {
        !slotID.isEmpty && isSlotActive
    }

    nonisolated static func resolvedDiagramType(
        parsed: ParsedMermaidDiagram,
        source: String,
        peleResult: MermaidPeleRenderResult?
    ) -> MermaidDiagramType {
        if case .ready(let rendered) = peleResult, rendered.diagramType != .unknown {
            return rendered.diagramType
        }
        if parsed.diagramType != .unknown {
            return parsed.diagramType
        }
        return MermaidDiagramType.detect(from: source)
    }

    private func themedSVG(_ rawSVG: String) -> String {
        let resolved = MermaidPeleEngine.themedSVG(rawSVG, palette: palette)
        guard resolved.contains("<style") else { return resolved }
        let vars = MermaidThemeVariables.variables(for: palette)
            .sorted(by: { $0.key < $1.key })
            .map { "\($0.key):\(LiveHtmlSecurityPolicy.sanitizeCSSValue($0.value));" }
            .joined()
        return "<style>:root{\(vars)}</style>\(resolved)"
    }

    private func accessibilitySummary(
        for parsed: ParsedMermaidDiagram,
        diagramType: MermaidDiagramType,
        peleResult: MermaidPeleRenderResult?,
        hasPreRenderedSVG: Bool
    ) -> String {
        if case .error = peleResult {
            return GoatL10n.sourceText("Mermaid diagram syntax error", locale: effectiveLocale)
        }
        if parsed.isFallback {
            if hasPreRenderedSVG || peleResult != nil {
                return GoatL10n.sourceText("Mermaid \(diagramType.spokenName(locale: effectiveLocale)) diagram", locale: effectiveLocale)
            }
            return GoatL10n.sourceText("Mermaid diagram", locale: effectiveLocale)
        }
        switch parsed.diagramType {
        case .sequence:
            return GoatL10n.sourceText("Mermaid sequence diagram with \(parsed.participants.count) participants and \(parsed.sequenceMessages.count) messages", locale: effectiveLocale)
        case .xyChart:
            return GoatL10n.sourceText("Mermaid XY chart with \(parsed.xySeries.count) series", locale: effectiveLocale)
        case .unknown:
            return GoatL10n.sourceText("Mermaid diagram", locale: effectiveLocale)
        default:
            if parsed.subgraphs.isEmpty {
                return GoatL10n.sourceText("Mermaid \(parsed.diagramType.spokenName(locale: effectiveLocale)) diagram with \(parsed.nodes.count) nodes and \(parsed.edges.count) connections", locale: effectiveLocale)
            }
            return GoatL10n.sourceText("Mermaid \(parsed.diagramType.spokenName(locale: effectiveLocale)) diagram with \(parsed.subgraphs.count) groups, \(parsed.nodes.count) nodes, and \(parsed.edges.count) connections", locale: effectiveLocale)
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
