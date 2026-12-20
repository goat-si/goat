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
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    private let rawJSON: String?
    private let directSpec: GoatChartSpec?
    private let fallbackTitle: String?
    private let isFinal: Bool

    @State private var selectedIndex: Int?
    @State private var hiddenSeriesIndices: Set<Int> = []
    @State private var lastValidStreamingSpec: GoatChartSpec?
    @State private var didCopyFallback: Bool = false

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
                    Text("Live")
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
            if let idx = selectedIndex, idx >= 0, idx < spec.labels.count {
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
    private var subSurfaceColor: Color {
        palette.groupedCard.color
    }

    private func defaultReadoutHint(for spec: GoatChartSpec, activeCount: Int) -> String {
        if activeCount == 0 && !spec.series.isEmpty {
            return "All series hidden — tap a legend item to restore"
        }
        if let yLabel = spec.yLabel, !yLabel.isEmpty {
            return "\(yLabel) · Tap or drag to inspect"
        }
        return "Tap or drag chart to inspect values"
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

    // MARK: - Line / Area Chart

    private func lineAreaPlot(for spec: GoatChartSpec, filled: Bool) -> some View {
        let activeSeries = visibleSeries(in: spec)
        let count = spec.labels.count
        let range = cartesianRange(for: spec, activeSeries: activeSeries)
        let ticks = GoatChartScaleMath.niceTicks(minValue: range.min, maxValue: range.max, targetCount: 4)
        let maxTick = ticks.last ?? 1
        let minTick = ticks.first ?? 0
        let span = max(maxTick - minTick, 0.0001)

        return GeometryReader { geo in
            let yAxisWidth: CGFloat = 46
            let topInset: CGFloat = 8
            let plotWidth = max(40, geo.size.width - yAxisWidth - 8)
            let plotHeight = max(80, geo.size.height - 26 - topInset)
            let stepX = count > 1 ? plotWidth / CGFloat(count - 1) : plotWidth

            ZStack(alignment: .topLeading) {
                Canvas { context, _ in
                    for tick in ticks {
                        let ratio = CGFloat((tick - minTick) / span)
                        let y = topInset + plotHeight * (1 - ratio)
                        var gridPath = Path()
                        gridPath.move(to: CGPoint(x: yAxisWidth, y: y))
                        gridPath.addLine(to: CGPoint(x: yAxisWidth + plotWidth, y: y))
                        context.stroke(
                            gridPath,
                            with: .color(palette.hairlineColor),
                            lineWidth: GoatTokens.Layout.hairlineWidth
                        )
                    }

                    if let selectedIndex, selectedIndex >= 0, selectedIndex < count {
                        let guideX = yAxisWidth + (count > 1 ? CGFloat(selectedIndex) * stepX : plotWidth / 2)
                        var guide = Path()
                        guide.move(to: CGPoint(x: guideX, y: topInset))
                        guide.addLine(to: CGPoint(x: guideX, y: topInset + plotHeight))
                        context.stroke(
                            guide,
                            with: .color(palette.foregroundMuted.color.opacity(0.6)),
                            style: StrokeStyle(lineWidth: 1, dash: [3, 3])
                        )
                    }

                    for entry in activeSeries {
                        let strokeColor = GoatChartSeriesPalette.color(
                            for: entry.colorIndex,
                            explicitHex: entry.hexColor,
                            colorScheme: colorScheme
                        )
                        var points: [(Int, CGPoint)] = []
                        for idx in 0..<count {
                            guard idx < entry.values.count, let value = entry.values[idx] else { continue }
                            let x = yAxisWidth + (count > 1 ? CGFloat(idx) * stepX : plotWidth / 2)
                            let ratio = CGFloat((value - minTick) / span)
                            let y = topInset + plotHeight * (1 - ratio)
                            points.append((idx, CGPoint(x: x, y: y)))
                        }
                        guard !points.isEmpty else { continue }

                        var strokePath = Path()
                        for (offset, item) in points.enumerated() {
                            if offset == 0 {
                                strokePath.move(to: item.1)
                            } else {
                                strokePath.addLine(to: item.1)
                            }
                        }

                        if filled && points.count >= 2 {
                            var areaPath = strokePath
                            if let last = points.last?.1, let first = points.first?.1 {
                                areaPath.addLine(to: CGPoint(x: last.x, y: topInset + plotHeight))
                                areaPath.addLine(to: CGPoint(x: first.x, y: topInset + plotHeight))
                                areaPath.closeSubpath()
                            }
                            context.fill(areaPath, with: .color(strokeColor.opacity(0.18)))
                        }

                        context.stroke(
                            strokePath,
                            with: .color(strokeColor),
                            style: StrokeStyle(lineWidth: 2.2, lineCap: .round, lineJoin: .round)
                        )

                        let showAllDots = points.count <= 32
                        for (idx, point) in points {
                            let isSelected = selectedIndex == idx
                            guard showAllDots || isSelected else { continue }
                            let radius: CGFloat = isSelected ? 5 : 3
                            let dotRect = CGRect(x: point.x - radius, y: point.y - radius, width: radius * 2, height: radius * 2)
                            context.fill(Path(ellipseIn: dotRect), with: .color(strokeColor))
                            context.stroke(Path(ellipseIn: dotRect), with: .color(palette.card.color), lineWidth: 1.5)
                        }
                    }
                }

                // Y-axis tick labels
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

                // X-axis tick labels
                let strideStep = max(1, Int(ceil(CGFloat(count) / max(1, plotWidth / 44))))
                ForEach(0..<count, id: \.self) { idx in
                    if idx % strideStep == 0 || idx == count - 1 {
                        let centerX = yAxisWidth + (count > 1 ? CGFloat(idx) * stepX : plotWidth / 2)
                        Text(spec.labels[idx])
                            .font(.system(size: 12, weight: selectedIndex == idx ? .semibold : .regular))
                            .foregroundStyle(selectedIndex == idx ? palette.foreground.color : palette.foregroundMuted.color)
                            .lineLimit(1)
                            .frame(width: 44)
                            .position(x: min(yAxisWidth + plotWidth - 14, max(yAxisWidth + 14, centerX)), y: topInset + plotHeight + 14)
                    }
                }
            }
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { value in
                        guard count > 0 else { return }
                        let localX = max(0, min(plotWidth, value.location.x - yAxisWidth))
                        if count == 1 {
                            selectedIndex = 0
                        } else {
                            let idx = Int((localX / stepX).rounded())
                            selectedIndex = min(count - 1, max(0, idx))
                        }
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

    // MARK: - Donut & Pie Chart (44pt Touch Targets on Legend Rows)

    private func radialPlot(for spec: GoatChartSpec, isDonut: Bool) -> some View {
        let values = spec.series.first?.values.map { max(0, $0 ?? 0) } ?? []
        let total = values.reduce(0, +)
        let slices = radialSlices(values: values, total: total)

        return HStack(alignment: .center, spacing: 16) {
            GeometryReader { geo in
                let side = min(geo.size.width, geo.size.height)
                let center = CGPoint(x: geo.size.width / 2, y: geo.size.height / 2)
                let outerRadius = side * 0.46
                let innerRadius = isDonut ? outerRadius * 0.58 : 0

                ZStack {
                    Canvas { context, _ in
                        for slice in slices {
                            let isSelected = selectedIndex == slice.index
                            let fillColor = GoatChartSeriesPalette.color(
                                for: slice.index,
                                explicitHex: nil,
                                colorScheme: colorScheme
                            ).opacity(selectedIndex == nil || isSelected ? 0.96 : 0.42)

                            var path = Path()
                            path.addArc(
                                center: center,
                                radius: outerRadius,
                                startAngle: .radians(slice.startAngle),
                                endAngle: .radians(slice.endAngle),
                                clockwise: false
                            )
                            if innerRadius > 0 {
                                path.addArc(
                                    center: center,
                                    radius: innerRadius,
                                    startAngle: .radians(slice.endAngle),
                                    endAngle: .radians(slice.startAngle),
                                    clockwise: true
                                )
                            } else {
                                path.addLine(to: center)
                            }
                            path.closeSubpath()

                            context.fill(path, with: .color(fillColor))
                            context.stroke(path, with: .color(palette.card.color), lineWidth: isSelected ? 2.5 : 1.5)
                        }
                    }

                    if isDonut {
                        VStack(spacing: 1) {
                            let focusValue = selectedIndex.flatMap { idx in
                                idx < values.count ? values[idx] : nil
                            } ?? total
                            Text(GoatChartValueFormatter.format(focusValue, unit: spec.unit, format: spec.format))
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundStyle(palette.foreground.color)
                                .goatTabularDigits()
                                .lineLimit(1)
                            Text(selectedIndex.flatMap { idx in idx < spec.labels.count ? spec.labels[idx] : nil } ?? "Total")
                                .font(.system(size: 12, weight: .regular))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                        }
                        .frame(maxWidth: innerRadius * 1.75)
                    }
                }
                .contentShape(Circle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onEnded { value in
                            let dx = value.location.x - center.x
                            let dy = value.location.y - center.y
                            let distance = hypot(dx, dy)
                            guard distance >= innerRadius * 0.85 && distance <= outerRadius * 1.1 else {
                                selectedIndex = nil
                                return
                            }
                            var angle = atan2(dy, dx)
                            if angle < -Double.pi / 2 {
                                angle += Double.pi * 2
                            }
                            if let hit = slices.first(where: { angle >= $0.startAngle && angle <= $0.endAngle }) {
                                selectedIndex = (selectedIndex == hit.index) ? nil : hit.index
                            }
                        }
                )
            }
            .frame(width: 156, height: 156)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(plotAccessibilityValue(for: spec))
            .accessibilityAdjustableAction { direction in
                adjustSelectedIndex(direction: direction, count: slices.count)
            }

            VStack(alignment: .leading, spacing: 0) {
                ForEach(slices) { slice in
                    let label = slice.index < spec.labels.count ? spec.labels[slice.index] : "#\(slice.index + 1)"
                    let isSelected = selectedIndex == slice.index
                    Button {
                        selectedIndex = isSelected ? nil : slice.index
                    } label: {
                        HStack(spacing: 8) {
                            Circle()
                                .fill(GoatChartSeriesPalette.color(for: slice.index, explicitHex: nil, colorScheme: colorScheme))
                                .frame(width: 9, height: 9)
                            Text(label)
                                .font(.system(size: 13, weight: isSelected ? .semibold : .regular))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            Spacer(minLength: 6)
                            Text(String(format: "%.0f%%", slice.percentage))
                                .font(.system(size: 12, weight: .medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .goatTabularDigits()
                        }
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxWidth: .infinity)
    }

    // MARK: - KPI Metrics Grid (Single-Layer Card with Hairline Separators, Zero Box-in-Box)

    private func kpiGridPlot(for spec: GoatChartSpec) -> some View {
        let columnCount = spec.kpiItems.count == 1 ? 1 : (spec.kpiItems.count == 2 ? 2 : 3)
        let columns = Array(repeating: GridItem(.flexible(), spacing: 0), count: columnCount)

        return LazyVGrid(columns: columns, alignment: .leading, spacing: 12) {
            ForEach(Array(spec.kpiItems.enumerated()), id: \.element.id) { idx, item in
                HStack(spacing: 0) {
                    if idx % columnCount != 0 {
                        Rectangle()
                            .fill(palette.hairlineColor)
                            .frame(width: GoatTokens.Layout.hairlineWidth)
                            .padding(.vertical, 4)
                            .padding(.trailing, 10)
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Text(item.label)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)

                        Text(item.formattedValue)
                            .font(.system(size: 20, weight: .semibold))
                            .foregroundStyle(palette.foreground.color)
                            .goatTabularDigits()
                            .lineLimit(1)
                            .minimumScaleFactor(0.75)

                        if let delta = item.delta {
                            Text(delta)
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundStyle(kpiTrendColor(item.trend))
                                .goatTabularDigits()
                                .lineLimit(1)
                        } else if let sub = item.subtitle {
                            Text(sub)
                                .font(.system(size: 12, weight: .regular))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                        }
                    }
                    .padding(.vertical, 4)
                    .padding(.trailing, idx % columnCount == columnCount - 1 ? 0 : 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
    }

    private func kpiTrendColor(_ trend: GoatKPITrend) -> Color {
        switch trend {
        case .up:
            return palette.statusOnline.color
        case .down:
            return palette.danger.color
        case .neutral:
            return palette.foregroundMuted.color
        }
    }

    // MARK: - Table Plot

    private func tablePlot(for spec: GoatChartSpec) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 12) {
                    ForEach(Array(spec.tableColumns.enumerated()), id: \.offset) { colIdx, col in
                        Text(col)
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .frame(minWidth: colIdx == 0 ? 104 : 68, alignment: colIdx == 0 ? .leading : .trailing)
                            .lineLimit(1)
                    }
                }
                .padding(.vertical, 6)
                .padding(.horizontal, 8)
                .background(subSurfaceColor)
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))

                ForEach(Array(spec.tableRows.enumerated()), id: \.offset) { rowIdx, row in
                    if rowIdx > 0 {
                        Rectangle()
                            .fill(palette.hairlineColor)
                            .frame(height: GoatTokens.Layout.hairlineWidth)
                    }
                    HStack(spacing: 12) {
                        ForEach(Array(row.enumerated()), id: \.offset) { colIdx, cell in
                            Text(cell)
                                .font(.system(size: 13, weight: .regular))
                                .foregroundStyle(palette.foreground.color)
                                .goatTabularDigits()
                                .frame(minWidth: colIdx == 0 ? 104 : 68, alignment: colIdx == 0 ? .leading : .trailing)
                                .lineLimit(1)
                        }
                    }
                    .padding(.vertical, 7)
                    .padding(.horizontal, 8)
                }
            }
        }
    }

    // MARK: - Interactive Legend

    private struct LegendEntry: Identifiable {
        let id: Int
        let name: String
        let colorIndex: Int
        let hexColor: String?
    }

    private func legendEntries(for spec: GoatChartSpec) -> [LegendEntry] {
        guard spec.kind != .donut && spec.kind != .pie && spec.kind != .kpi && spec.kind != .table else {
            return []
        }
        return spec.series.enumerated().map { idx, entry in
            LegendEntry(id: idx, name: entry.name, colorIndex: entry.colorIndex, hexColor: entry.hexColor)
        }
    }

    private func legendView(for spec: GoatChartSpec) -> some View {
        ChartLegendFlowLayout(horizontalSpacing: 8, verticalSpacing: 6) {
            ForEach(legendEntries(for: spec)) { entry in
                let isHidden = hiddenSeriesIndices.contains(entry.id)
                let swatchColor = GoatChartSeriesPalette.color(
                    for: entry.colorIndex,
                    explicitHex: entry.hexColor,
                    colorScheme: colorScheme
                )
                Button {
                    if isHidden {
                        hiddenSeriesIndices.remove(entry.id)
                    } else {
                        hiddenSeriesIndices.insert(entry.id)
                    }
                    selectedIndex = nil
                } label: {
                    HStack(spacing: 6) {
                        Circle()
                            .fill(swatchColor.opacity(isHidden ? 0.3 : 1.0))
                            .frame(width: 9, height: 9)
                        Text(entry.name)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(isHidden ? palette.foregroundMuted.color : palette.foreground.color)
                            .strikethrough(isHidden)
                            .lineLimit(1)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .background(subSurfaceColor)
                    .clipShape(Capsule())
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Toggle \(entry.name)")
                .accessibilityAddTraits(isHidden ? [] : .isSelected)
            }
        }
    }

    // MARK: - Streaming Skeleton & Malformed Fallback

    private var streamingSkeletonCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(fallbackTitle ?? "Chart")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Spacer()
                Text("Streaming...")
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(subSurfaceColor)
                .frame(height: 196)
                .overlay(
                    Text("Preparing chart...")
                        .font(.system(size: 12, weight: .regular))
                        .foregroundStyle(palette.foregroundMuted.color)
                )
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Loading \(fallbackTitle ?? "chart")")
    }

    private func malformedFallbackCard(raw: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(fallbackTitle ?? "Chart JSON")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer()
                Button {
                    copyToClipboard(raw)
                    didCopyFallback = true
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: didCopyFallback ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 12, weight: .medium))
                        Text(didCopyFallback ? "Copied" : "Copy")
                            .font(.system(size: 12, weight: .medium))
                    }
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 8)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Copy chart JSON")
            }

            ScrollView(.horizontal, showsIndicators: false) {
                Text(raw.isEmpty ? "{}" : raw)
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .padding(10)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(subSurfaceColor)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Chart JSON code fallback")
    }

    // MARK: - Math & Accessibility Helpers

    private struct RadialSlice: Identifiable {
        let id: Int
        var index: Int { id }
        let startAngle: Double
        let endAngle: Double
        let percentage: Double
    }

    private func radialSlices(values: [Double], total: Double) -> [RadialSlice] {
        guard total > 0 else { return [] }
        var current = -Double.pi / 2
        var result: [RadialSlice] = []
        for (idx, value) in values.enumerated() where value > 0 {
            let fraction = value / total
            let delta = fraction * Double.pi * 2
            result.append(
                RadialSlice(
                    id: idx,
                    startAngle: current,
                    endAngle: current + delta,
                    percentage: fraction * 100
                )
            )
            current += delta
        }
        return result
    }

    private func visibleSeries(in spec: GoatChartSpec) -> [GoatChartSeries] {
        spec.series.enumerated().compactMap { idx, entry in
            hiddenSeriesIndices.contains(idx) ? nil : entry
        }
    }

    private func cartesianRange(for spec: GoatChartSpec, activeSeries: [GoatChartSeries]) -> (min: Double, max: Double) {
        guard !activeSeries.isEmpty else { return (0, 1) }
        if spec.kind == .stackedBar {
            var maxPositive: Double = 0
            var minNegative: Double = 0
            for idx in 0..<spec.labels.count {
                var posSum: Double = 0
                var negSum: Double = 0
                for entry in activeSeries {
                    guard idx < entry.values.count, let v = entry.values[idx], v.isFinite else { continue }
                    if v >= 0 {
                        posSum += v
                    } else {
                        negSum += v
                    }
                }
                if posSum.isFinite { maxPositive = max(maxPositive, posSum) }
                if negSum.isFinite { minNegative = min(minNegative, negSum) }
            }
            if minNegative == 0 && maxPositive == 0 { return (0, 1) }
            return (minNegative, max(maxPositive, minNegative == 0 ? 1 : 0))
        }
        let allValues = activeSeries.flatMap { $0.values.compactMap { $0 } }
        guard let minVal = allValues.min(), let maxVal = allValues.max() else {
            return (0, 1)
        }
        let floorMin = (spec.kind == .bar || spec.kind == .groupedBar || spec.kind == .area) ? min(0, minVal) : minVal
        let ceilMax = max(floorMin == maxVal ? floorMin + 1 : maxVal, 0)
        return (floorMin, ceilMax)
    }

    private func adjustSelectedIndex(direction: AccessibilityAdjustmentDirection, count: Int) {
        guard count > 0 else { return }
        switch direction {
        case .increment:
            if let current = selectedIndex {
                selectedIndex = min(count - 1, current + 1)
            } else {
                selectedIndex = 0
            }
        case .decrement:
            if let current = selectedIndex {
                selectedIndex = max(0, current - 1)
            } else {
                selectedIndex = count - 1
            }
        @unknown default:
            break
        }
    }

    private func plotAccessibilityValue(for spec: GoatChartSpec) -> String {
        guard let idx = selectedIndex, idx >= 0, idx < spec.labels.count else {
            return voiceOverSummary(for: spec)
        }
        let label = spec.labels[idx]
        let activeSeries = visibleSeries(in: spec)
        let values = activeSeries.compactMap { entry -> String? in
            guard idx < entry.values.count, let v = entry.values[idx] else { return nil }
            let formatted = GoatChartValueFormatter.format(v, unit: spec.unit, format: spec.format)
            return activeSeries.count > 1 ? "\(entry.name) \(formatted)" : formatted
        }.joined(separator: ", ")
        return "\(label): \(values)"
    }

    private func voiceOverSummary(for spec: GoatChartSpec) -> String {
        let titlePart = spec.title ?? fallbackTitle ?? spec.kind.displayName
        switch spec.kind {
        case .kpi:
            let itemsSummary = spec.kpiItems.map { "\($0.label) \($0.formattedValue)" }.joined(separator: ", ")
            return "\(titlePart), \(itemsSummary)"
        case .table:
            return "\(titlePart), table with \(spec.tableRows.count) rows and \(spec.tableColumns.count) columns"
        case .donut, .pie:
            let values = spec.series.first?.values.compactMap { $0 } ?? []
            let total = values.reduce(0, +)
            return "\(titlePart), \(spec.kind.displayName), \(spec.labels.count) slices, total \(GoatChartValueFormatter.format(total, unit: spec.unit, format: spec.format))"
        default:
            let allVals = spec.series.flatMap { $0.values.compactMap { $0 } }
            if let minV = allVals.min(), let maxV = allVals.max() {
                let minText = GoatChartValueFormatter.format(minV, unit: spec.unit, format: spec.format)
                let maxText = GoatChartValueFormatter.format(maxV, unit: spec.unit, format: spec.format)
                return "\(titlePart), \(spec.kind.displayName), \(spec.labels.count) data points from \(minText) to \(maxText)"
            }
            return "\(titlePart), \(spec.kind.displayName)"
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

/// Wrapping flow layout for interactive series legend items (avoids ScrollView clipping in snapshots & feeds).
private struct ChartLegendFlowLayout: Layout {
    let horizontalSpacing: CGFloat
    let verticalSpacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxWidth = proposal.width ?? .infinity
        var currentX: CGFloat = 0
        var currentY: CGFloat = 0
        var rowHeight: CGFloat = 0
        var maxUsedWidth: CGFloat = 0

        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if currentX > 0 && currentX + size.width > maxWidth {
                currentX = 0
                currentY += rowHeight + verticalSpacing
                rowHeight = 0
            }
            maxUsedWidth = max(maxUsedWidth, currentX + size.width)
            currentX += size.width + horizontalSpacing
            rowHeight = max(rowHeight, size.height)
        }
        return CGSize(width: maxUsedWidth, height: currentY + rowHeight)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var currentX = bounds.minX
        var currentY = bounds.minY
        var rowHeight: CGFloat = 0

        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if currentX > bounds.minX && currentX + size.width > bounds.maxX {
                currentX = bounds.minX
                currentY += rowHeight + verticalSpacing
                rowHeight = 0
            }
            subview.place(at: CGPoint(x: currentX, y: currentY), proposal: ProposedViewSize(size))
            currentX += size.width + horizontalSpacing
            rowHeight = max(rowHeight, size.height)
        }
    }
}
