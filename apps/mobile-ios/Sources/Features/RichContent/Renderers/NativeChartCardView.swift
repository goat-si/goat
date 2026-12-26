import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Chart Series Palette (Recessed Precision Light/Dark Data Series)

/// 6-color data series palette matching `@goat2/shared/chartJson` (`--chart-1..6`).
/// Uses explicit `GoatHexColor` tokens so controls stay pure neutral ink (`PHIL-03`, `NativeDesignGateTests`).
public enum GoatChartSeriesPalette {
    public static let light: [GoatHexColor] = [
        GoatHexColor(hex: 0x2563EB),
        GoatHexColor(hex: 0x0D9488),
        GoatHexColor(hex: 0xD97706),
        GoatHexColor(hex: 0x9333EA),
        GoatHexColor(hex: 0xE11D48),
        GoatHexColor(hex: 0x65A30D),
    ]

    public static let dark: [GoatHexColor] = [
        GoatHexColor(hex: 0x60A5FA),
        GoatHexColor(hex: 0x2DD4BF),
        GoatHexColor(hex: 0xFBBF24),
        GoatHexColor(hex: 0xC084FC),
        GoatHexColor(hex: 0xFB7185),
        GoatHexColor(hex: 0xA3E635),
    ]

    public static func color(
        for seriesIndex: Int,
        explicitHex: String?,
        colorScheme: ColorScheme
    ) -> Color {
        if let explicitHex, let parsed = parseHexColor(explicitHex) {
            return parsed.color
        }
        let entries = colorScheme == .dark ? dark : light
        let safeIndex = ((seriesIndex % entries.count) + entries.count) % entries.count
        return entries[safeIndex].color
    }

    private static func parseHexColor(_ raw: String) -> GoatHexColor? {
        let stripped = raw.hasPrefix("#") ? String(raw.dropFirst()) : raw
        if stripped.count == 6, let value = UInt32(stripped, radix: 16) {
            return GoatHexColor(hex: value)
        }
        if stripped.count == 3 {
            let expanded = stripped.map { "\($0)\($0)" }.joined()
            if let value = UInt32(expanded, radix: 16) {
                return GoatHexColor(hex: value)
            }
        }
        return nil
    }
}

// MARK: - Safe Tick Math (Crash-Free Against Extreme Double Bounds)

/// Deterministic, overflow-safe 1-2-5 axis tick computation (never passes `NaN`/`Inf` to `Int`).
public enum GoatChartScaleMath {
    public static func niceTicks(minValue: Double, maxValue: Double, targetCount: Int = 4) -> [Double] {
        var lo = minValue.isFinite ? minValue : 0
        var hi = maxValue.isFinite ? maxValue : 1
        if lo > hi { swap(&lo, &hi) }
        if lo == hi {
            if lo == 0 {
                hi = 1
            } else if lo > 0 {
                lo = 0
                let expanded = hi * 1.2
                hi = expanded.isFinite ? expanded : hi
            } else {
                hi = 0
                let expanded = lo * 1.2
                lo = expanded.isFinite ? expanded : lo
            }
        }

        let range = hi - lo
        guard range.isFinite, range > 0 else {
            return [0, 1]
        }

        let rawStep = range / Double(max(2, targetCount - 1))
        guard rawStep.isFinite, rawStep > 0 else {
            return [lo, hi]
        }

        let exp = floor(log10(rawStep))
        let mag = pow(10, exp)
        guard mag.isFinite, mag > 0 else {
            return [lo, hi]
        }

        let frac = rawStep / mag
        guard frac.isFinite else {
            return [lo, hi]
        }

        let niceFrac: Double = frac <= 1 ? 1 : (frac <= 2 ? 2 : (frac <= 5 ? 5 : 10))
        let step = niceFrac * mag
        guard step.isFinite, step > 0 else {
            return [lo, hi]
        }

        let niceMin = floor(lo / step) * step
        let niceMax = ceil(hi / step) * step
        let span = niceMax - niceMin
        guard niceMin.isFinite, niceMax.isFinite, span.isFinite, span > 0 else {
            return [lo, hi]
        }

        let rawCount = (span / step).rounded()
        guard rawCount.isFinite, rawCount >= 1, rawCount <= 32 else {
            let mid = lo + range * 0.5
            return mid.isFinite ? [lo, mid, hi] : [lo, hi]
        }

        let tickCount = min(8, max(2, Int(rawCount) + 1))
        let effectiveStep = span / Double(tickCount - 1)
        guard effectiveStep.isFinite, effectiveStep > 0 else {
            return [lo, hi]
        }

        return (0..<tickCount).map { idx in
            let v = niceMin + Double(idx) * effectiveStep
            guard v.isFinite else { return idx == 0 ? lo : hi }
            return abs(v) < effectiveStep * 1e-9 ? 0 : v
        }
    }
}

// MARK: - NativeChartCardView

/// Pure SwiftUI native chart card rendering GOAT `chart-json` specs in Recessed Precision tokens.
/// Single-layer `16pt` card (`goatCardStyle`), zero box-in-box, `>= 12pt` floor, `monospacedDigit()`,
/// interactive tap/scrub readout, series legend toggles, VoiceOver adjustable navigation,
/// streaming last-valid retention, and safe malformed fallback.
public struct NativeChartCardView: View {
    @Environment(\.goatPalette) var palette
    @Environment(\.colorScheme) var colorScheme
    @Environment(\.locale) private var locale

    private let rawJSON: String?
    private let directSpec: GoatChartSpec?
    let fallbackTitle: String?
    private let isFinal: Bool

    @State var selectedIndex: Int?
    @State var hiddenSeriesIndices: Set<Int> = []
    @State private var lastValidStreamingSpec: GoatChartSpec?
    @State var didCopyFallback: Bool = false

    /// Initializes from raw `chart-json` text (safe fallback on malformed JSON; retains last valid frame while streaming).
    public init(rawJSON: String, title: String? = nil, isFinal: Bool = true) {
        self.rawJSON = rawJSON
        self.directSpec = nil
        self.fallbackTitle = title
        self.isFinal = isFinal
    }

    /// Initializes directly from a parsed `GoatChartSpec`.
    public init(spec: GoatChartSpec, isFinal: Bool = true) {
        self.rawJSON = nil
        self.directSpec = spec
        self.fallbackTitle = spec.title
        self.isFinal = isFinal
    }

    var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    public var body: some View {
        let parsedCurrent = currentParsedSpec
        let activeSpec: GoatChartSpec? = isFinal ? parsedCurrent : (parsedCurrent ?? lastValidStreamingSpec)

        Group {
            if let spec = activeSpec {
                chartCard(for: spec)
            } else if !isFinal {
                streamingSkeletonCard
            } else {
                malformedFallbackCard(raw: rawJSON ?? "")
            }
        }
        .onAppear {
            if !isFinal, let parsedCurrent {
                lastValidStreamingSpec = parsedCurrent
            }
        }
        .onChange(of: rawJSON) { _, _ in
            if !isFinal, let parsed = currentParsedSpec {
                lastValidStreamingSpec = parsed
            }
        }
    }

    private var currentParsedSpec: GoatChartSpec? {
        if let directSpec { return directSpec }
        guard let rawJSON else { return nil }
        if case .success(let spec, _) = GoatChartParser.parse(rawJSON, streaming: !isFinal) {
            return spec
        }
        return nil
    }

    // MARK: - Main Chart Card

    private func chartCard(for spec: GoatChartSpec) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            headerView(for: spec)

            if spec.kind != .kpi && spec.kind != .table {
                readoutStrip(for: spec)
            }

            plotBody(for: spec)

            if let xLabel = spec.xLabel, !xLabel.isEmpty,
               spec.kind != .donut, spec.kind != .pie, spec.kind != .kpi, spec.kind != .table {
                Text(xLabel)
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .center)
                    .lineLimit(1)
            }

            if spec.showLegend && !legendEntries(for: spec).isEmpty {
                legendView(for: spec)
            }

            if let footer = spec.footer {
                Text(footer)
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(voiceOverSummary(for: spec))
    }

    @ViewBuilder
    private func headerView(for spec: GoatChartSpec) -> some View {
        let displayTitle = spec.title ?? fallbackTitle
        if displayTitle != nil || spec.subtitle != nil || !isFinal {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    if let displayTitle {
                        Text(displayTitle)
                            .font(.system(size: 15, weight: .semibold))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(2)
                    }
                    if let subtitle = spec.subtitle {
                        Text(subtitle)
                            .font(.system(size: 12, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                    }
                }
                Spacer(minLength: 8)
                if !isFinal {
                    Text(GoatL10n.sourceTextInContext("streaming", "Live", locale: effectiveLocale))
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(subSurfaceColor)
                        .clipShape(Capsule())
                }
            }
        }
    }

    // MARK: - Interactive Readout Strip (Borderless Recessed Strip, Zero Box-in-Box)

    private func readoutStrip(for spec: GoatChartSpec) -> some View {
        let activeSeries = visibleSeries(in: spec)
        let isRadial = (spec.kind == .donut || spec.kind == .pie)

        return HStack(spacing: 8) {
            if spec.kind == .scatter {
                scatterReadoutContent(for: spec, activeSeries: activeSeries)
            } else if let idx = selectedIndex, idx >= 0, idx < spec.labels.count {
                Text(spec.labels[idx])
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)

                if isRadial, let first = spec.series.first, idx < first.values.count, let value = first.values[idx] {
                    let total = first.values.compactMap { $0 }.reduce(0, +)
                    let pct = total > 0 ? (value / total) * 100 : 0
                    Circle()
                        .fill(GoatChartSeriesPalette.color(for: idx, explicitHex: nil, colorScheme: colorScheme))
                        .frame(width: 8, height: 8)
                    Text("\(GoatChartValueFormatter.format(value, unit: spec.unit, format: spec.format)) (\(String(format: "%.0f%%", pct)))")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                } else {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 10) {
                            ForEach(activeSeries) { entry in
                                if idx < entry.values.count, let value = entry.values[idx] {
                                    HStack(spacing: 4) {
                                        Circle()
                                            .fill(GoatChartSeriesPalette.color(for: entry.colorIndex, explicitHex: entry.hexColor, colorScheme: colorScheme))
                                            .frame(width: 7, height: 7)
                                        let formatted = GoatChartValueFormatter.format(
                                            value,
                                            unit: spec.unit,
                                            format: spec.format,
                                            prefix: entry.valuePrefix,
                                            suffix: entry.valueSuffix
                                        )
                                        Text(activeSeries.count > 1 ? "\(entry.name): \(formatted)" : formatted)
                                            .font(.system(size: 12, weight: .medium))
                                            .foregroundStyle(palette.foregroundMuted.color)
                                            .goatTabularDigits()
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                Text(defaultReadoutHint(for: spec, activeCount: activeSeries.count))
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .frame(minHeight: 30)
        .background(subSurfaceColor)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    /// Tonal sub-surface fill inside a `card` (`#EAECF0` on `#FDFDFE` light, `#2B2E35` on `#24262C` dark)
    /// providing Recessed Precision tonal stepping without nested borders (`PHIL-01`).
    var subSurfaceColor: Color {
        palette.groupedCard.color
    }

    func defaultReadoutHint(for spec: GoatChartSpec, activeCount: Int) -> String {
        if activeCount == 0 && !spec.series.isEmpty {
            return GoatL10n.sourceText("All series hidden — tap a legend item to restore", locale: effectiveLocale)
        }
        if let yLabel = spec.yLabel, !yLabel.isEmpty {
            return GoatL10n.sourceText("\(yLabel) · Tap or drag to inspect", locale: effectiveLocale)
        }
        return GoatL10n.sourceText("Tap or drag chart to inspect values", locale: effectiveLocale)
    }

    // MARK: - Plot Router

    @ViewBuilder
    private func plotBody(for spec: GoatChartSpec) -> some View {
        switch spec.kind {
        case .bar, .groupedBar, .stackedBar:
            verticalBarPlot(for: spec)
        case .horizontalBar:
            horizontalBarPlot(for: spec)
        case .line, .area:
            lineAreaPlot(for: spec, filled: spec.kind == .area)
        case .scatter:
            scatterPlot(for: spec)
        case .donut, .pie:
            radialPlot(for: spec, isDonut: spec.kind == .donut)
        case .kpi:
            kpiGridPlot(for: spec)
        case .table:
            tablePlot(for: spec)
        }
    }

    // MARK: - Vertical / Grouped / Stacked Bar Chart (Positive + Negative Stacked Support)

    private func verticalBarPlot(for spec: GoatChartSpec) -> some View {
        let activeSeries = visibleSeries(in: spec)
        let count = spec.labels.count
        let range = cartesianRange(for: spec, activeSeries: activeSeries)
        let ticks = GoatChartScaleMath.niceTicks(minValue: range.min, maxValue: range.max, targetCount: 4)
        let maxTick = ticks.last ?? 1
        let minTick = ticks.first ?? 0
        let span = max(maxTick - minTick, 0.0001)

        return VStack(alignment: .leading, spacing: 6) {
            GeometryReader { geo in
                let yAxisWidth: CGFloat = 46
                let topInset: CGFloat = spec.showValues ? 18 : 8
                let plotWidth = max(40, geo.size.width - yAxisWidth)
                let plotHeight = max(80, geo.size.height - 26 - topInset)
                let stepX = plotWidth / CGFloat(max(count, 1))

                ZStack(alignment: .topLeading) {
                    Canvas { context, _ in
                        // Hairline horizontal grid lines
                        for tick in ticks {
                            let ratio = CGFloat((tick - minTick) / span)
                            let y = topInset + plotHeight * (1 - ratio)
                            var linePath = Path()
                            linePath.move(to: CGPoint(x: yAxisWidth, y: y))
                            linePath.addLine(to: CGPoint(x: yAxisWidth + plotWidth, y: y))
                            context.stroke(
                                linePath,
                                with: .color(palette.hairlineColor),
                                lineWidth: GoatTokens.Layout.hairlineWidth
                            )
                        }

                        guard !activeSeries.isEmpty, count > 0 else { return }

                        if spec.kind == .stackedBar {
                            let barWidth = max(6, min(32, stepX * 0.56))
                            for idx in 0..<count {
                                var runningPositive: Double = 0
                                var runningNegative: Double = 0
                                let isDimmed = selectedIndex != nil && selectedIndex != idx
                                for entry in activeSeries {
                                    guard idx < entry.values.count, let val = entry.values[idx], val != 0 else { continue }
                                    let startVal: Double
                                    let endVal: Double
                                    if val > 0 {
                                        startVal = runningPositive
                                        runningPositive += val
                                        endVal = runningPositive
                                    } else {
                                        startVal = runningNegative
                                        runningNegative += val
                                        endVal = runningNegative
                                    }
                                    let y1 = topInset + plotHeight * (1 - CGFloat((startVal - minTick) / span))
                                    let y2 = topInset + plotHeight * (1 - CGFloat((endVal - minTick) / span))
                                    let rect = CGRect(
                                        x: yAxisWidth + CGFloat(idx) * stepX + (stepX - barWidth) / 2,
                                        y: min(y1, y2),
                                        width: barWidth,
                                        height: max(2, abs(y2 - y1))
                                    )
                                    let fillColor = GoatChartSeriesPalette.color(
                                        for: entry.colorIndex,
                                        explicitHex: entry.hexColor,
                                        colorScheme: colorScheme
                                    ).opacity(isDimmed ? 0.38 : 0.94)
                                    context.fill(
                                        Path(roundedRect: rect, cornerRadius: 3),
                                        with: .color(fillColor)
                                    )
                                }
                            }
                        } else {
                            let groupWidth = stepX * 0.68
                            let seriesCount = max(activeSeries.count, 1)
                            let innerGap: CGFloat = seriesCount > 1 ? 3 : 0
                            let rawBarWidth = (groupWidth - innerGap * CGFloat(seriesCount - 1)) / CGFloat(seriesCount)
                            let barWidth = max(4, min(34, rawBarWidth))
                            let totalBarsWidth = barWidth * CGFloat(seriesCount) + innerGap * CGFloat(seriesCount - 1)
                            let zeroY = topInset + plotHeight * (1 - CGFloat((0 - minTick) / span))

                            for idx in 0..<count {
                                let groupStartX = yAxisWidth + CGFloat(idx) * stepX + (stepX - totalBarsWidth) / 2
                                let isDimmed = selectedIndex != nil && selectedIndex != idx

                                for (sOffset, entry) in activeSeries.enumerated() {
                                    guard idx < entry.values.count, let val = entry.values[idx] else { continue }
                                    let valY = topInset + plotHeight * (1 - CGFloat((val - minTick) / span))
                                    let topY = min(valY, zeroY)
                                    let barHeight = max(2, abs(zeroY - valY))
                                    let rect = CGRect(
                                        x: groupStartX + CGFloat(sOffset) * (barWidth + innerGap),
                                        y: topY,
                                        width: barWidth,
                                        height: barHeight
                                    )
                                    let fillColor = GoatChartSeriesPalette.color(
                                        for: entry.colorIndex,
                                        explicitHex: entry.hexColor,
                                        colorScheme: colorScheme
                                    ).opacity(isDimmed ? 0.38 : 0.94)
                                    context.fill(
                                        Path(roundedRect: rect, cornerRadius: 4),
                                        with: .color(fillColor)
                                    )
                                }
                            }
                        }
                    }

                    // Optional showValues labels above single- and multi-series bars (>= 12pt)
                    if spec.showValues, !activeSeries.isEmpty {
                        ForEach(0..<count, id: \.self) { idx in
                            let centerX = yAxisWidth + (CGFloat(idx) + 0.5) * stepX
                            if spec.kind == .stackedBar {
                                let totalVal = activeSeries.reduce(0.0) { acc, entry in
                                    acc + ((idx < entry.values.count ? entry.values[idx] : nil) ?? 0)
                                }
                                let valY = topInset + plotHeight * (1 - CGFloat((totalVal - minTick) / span))
                                Text(GoatChartValueFormatter.format(totalVal, unit: spec.unit, format: spec.format))
                                    .font(.system(size: 12, weight: .medium))
                                    .foregroundStyle(palette.foreground.color)
                                    .goatTabularDigits()
                                    .lineLimit(1)
                                    .position(x: centerX, y: max(8, valY - 10))
                            } else if activeSeries.count == 1, let single = activeSeries.first,
                                      idx < single.values.count, let val = single.values[idx] {
                                let valY = topInset + plotHeight * (1 - CGFloat((val - minTick) / span))
                                Text(GoatChartValueFormatter.format(val, unit: spec.unit, format: spec.format))
                                    .font(.system(size: 12, weight: .medium))
                                    .foregroundStyle(palette.foreground.color)
                                    .goatTabularDigits()
                                    .lineLimit(1)
                                    .position(x: centerX, y: max(8, valY - 10))
                            } else {
                                let vals = activeSeries.compactMap { entry in
                                    idx < entry.values.count ? entry.values[idx] : nil
                                }
                                if let topVal = vals.max() {
                                    let valY = topInset + plotHeight * (1 - CGFloat((topVal - minTick) / span))
                                    let text = vals.map { GoatChartValueFormatter.format($0, unit: spec.unit, format: spec.format) }.joined(separator: "/")
                                    Text(text)
                                        .font(.system(size: 12, weight: .medium))
                                        .foregroundStyle(palette.foreground.color)
                                        .goatTabularDigits()
                                        .lineLimit(1)
                                        .position(x: centerX, y: max(8, valY - 10))
                                }
                            }
                        }
                    }

                    // Y-axis tick labels (>= 12pt, tabular digits)
                    ForEach(Array(ticks.enumerated()), id: \.offset) { _, tick in
                        let ratio = CGFloat((tick - minTick) / span)
                        let y = topInset + plotHeight * (1 - ratio)
                        Text(GoatChartValueFormatter.format(tick, unit: spec.unit, format: spec.format))
                            .font(.system(size: 12, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                            .lineLimit(1)
                            .frame(width: yAxisWidth - 6, alignment: .trailing)
                            .position(x: (yAxisWidth - 6) / 2, y: y)
                    }

                    // X-axis category labels (>= 12pt)
                    let strideStep = max(1, Int(ceil(CGFloat(count) / max(1, plotWidth / 44))))
                    ForEach(0..<count, id: \.self) { idx in
                        if idx % strideStep == 0 || idx == count - 1 {
                            let centerX = yAxisWidth + (CGFloat(idx) + 0.5) * stepX
                            Text(spec.labels[idx])
                                .font(.system(size: 12, weight: selectedIndex == idx ? .semibold : .regular))
                                .foregroundStyle(selectedIndex == idx ? palette.foreground.color : palette.foregroundMuted.color)
                                .lineLimit(1)
                                .frame(width: max(36, stepX * CGFloat(strideStep)))
                                .position(x: centerX, y: topInset + plotHeight + 14)
                        }
                    }
                }
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { value in
                            let localX = value.location.x - yAxisWidth
                            guard count > 0, localX >= 0, localX <= plotWidth else { return }
                            let idx = min(count - 1, max(0, Int(localX / stepX)))
                            selectedIndex = idx
                        }
                )
            }
            .frame(height: 196)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(plotAccessibilityValue(for: spec))
            .accessibilityAdjustableAction { direction in
                adjustSelectedIndex(direction: direction, count: count)
            }
        }
    }

    // MARK: - Horizontal Bar Chart (Multi-Series + 44pt Touch Targets)

    private func horizontalBarPlot(for spec: GoatChartSpec) -> some View {
        let activeSeries = visibleSeries(in: spec)
        let allMagnitudes = activeSeries.flatMap { $0.values.compactMap { $0 }.map { abs($0) } }
        let maxValue = max(allMagnitudes.max() ?? 1, 0.0001)

        return VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(spec.labels.enumerated()), id: \.offset) { idx, label in
                let isSelected = selectedIndex == idx

                Button {
                    selectedIndex = isSelected ? nil : idx
                } label: {
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(spacing: 8) {
                            Text(label)
                                .font(.system(size: 13, weight: isSelected ? .semibold : .medium))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            Spacer(minLength: 8)
                            if activeSeries.count == 1, let single = activeSeries.first {
                                let value = idx < single.values.count ? single.values[idx] : nil
                                Text(value.map { GoatChartValueFormatter.format($0, unit: spec.unit, format: spec.format) } ?? "—")
                                    .font(.system(size: 13, weight: .medium))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                            } else {
                                let summary = activeSeries.compactMap { entry -> String? in
                                    guard idx < entry.values.count, let v = entry.values[idx] else { return nil }
                                    return GoatChartValueFormatter.format(v, unit: spec.unit, format: spec.format)
                                }.joined(separator: " / ")
                                Text(summary.isEmpty ? "—" : summary)
                                    .font(.system(size: 12, weight: .medium))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                    .lineLimit(1)
                            }
                        }

                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(activeSeries) { entry in
                                let value = idx < entry.values.count ? entry.values[idx] : nil
                                let fraction = CGFloat(max(0, min(1, abs(value ?? 0) / maxValue)))
                                let barColor = GoatChartSeriesPalette.color(
                                    for: entry.colorIndex,
                                    explicitHex: entry.hexColor,
                                    colorScheme: colorScheme
                                )
                                GeometryReader { barGeo in
                                    ZStack(alignment: .leading) {
                                        Capsule()
                                            .fill(subSurfaceColor)
                                        Capsule()
                                            .fill(barColor.opacity(selectedIndex == nil || isSelected ? 0.94 : 0.42))
                                            .frame(width: max(4, barGeo.size.width * fraction))
                                    }
                                }
                                .frame(height: activeSeries.count > 1 ? 8 : 10)
                            }
                        }
                    }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
    }

}
