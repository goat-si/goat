import SwiftUI

/// Flattened scatter coordinate datum with its owning series styling for Canvas drawing & hit-testing.
public struct GoatScatterDatum: Identifiable, Sendable, Equatable {
    public let id: String
    public let flatIndex: Int
    public let seriesName: String
    public let colorIndex: Int
    public let hexColor: String?
    public let valuePrefix: String?
    public let valueSuffix: String?
    public let point: GoatChartPoint

    public init(
        id: String,
        flatIndex: Int,
        seriesName: String,
        colorIndex: Int,
        hexColor: String?,
        valuePrefix: String?,
        valueSuffix: String?,
        point: GoatChartPoint
    ) {
        self.id = id
        self.flatIndex = flatIndex
        self.seriesName = seriesName
        self.colorIndex = colorIndex
        self.hexColor = hexColor
        self.valuePrefix = valuePrefix
        self.valueSuffix = valueSuffix
        self.point = point
    }
}

/// Pure, deterministic coordinate projection and nearest-point hit-testing for `GoatChartKind.scatter`.
public enum GoatScatterPlotMath {
    public struct Bounds: Sendable, Equatable {
        public let xTicks: [Double]
        public let yTicks: [Double]
        public let xMin: Double
        public let xMax: Double
        public let yMin: Double
        public let yMax: Double
    }

    public static func flattenedData(from series: [GoatChartSeries]) -> [GoatScatterDatum] {
        var result: [GoatScatterDatum] = []
        for entry in series {
            let pts: [GoatChartPoint] = if !entry.points.isEmpty {
                entry.points
            } else {
                entry.values.enumerated().compactMap { idx, val in
                    guard let val, val.isFinite else { return nil }
                    return GoatChartPoint(id: "\(entry.id)-pt-\(idx)", x: Double(idx), y: val, label: nil)
                }
            }
            for pt in pts where pt.x.isFinite && pt.y.isFinite {
                let flatIndex = result.count
                result.append(
                    GoatScatterDatum(
                        id: "\(entry.id)#\(pt.id)#\(flatIndex)",
                        flatIndex: flatIndex,
                        seriesName: entry.name,
                        colorIndex: entry.colorIndex,
                        hexColor: entry.hexColor,
                        valuePrefix: entry.valuePrefix,
                        valueSuffix: entry.valueSuffix,
                        point: pt
                    )
                )
            }
        }
        return result
    }

    public static func bounds(for data: [GoatScatterDatum]) -> Bounds {
        let xs = data.map(\.point.x)
        let ys = data.map(\.point.y)
        let rawXMin = xs.min() ?? 0
        let rawXMax = xs.max() ?? 1
        let rawYMin = ys.min() ?? 0
        let rawYMax = ys.max() ?? 1
        let xTicks = GoatChartScaleMath.niceTicks(minValue: rawXMin, maxValue: rawXMax, targetCount: 4)
        let yTicks = GoatChartScaleMath.niceTicks(minValue: rawYMin, maxValue: rawYMax, targetCount: 4)
        let xMin = xTicks.first ?? rawXMin
        let xMax = xTicks.last ?? max(rawXMax, xMin + 1)
        let yMin = yTicks.first ?? rawYMin
        let yMax = yTicks.last ?? max(rawYMax, yMin + 1)
        return Bounds(
            xTicks: xTicks,
            yTicks: yTicks,
            xMin: xMin,
            xMax: xMax == xMin ? xMin + 1 : xMax,
            yMin: yMin,
            yMax: yMax == yMin ? yMin + 1 : yMax
        )
    }

    public static func screenPosition(
        for point: GoatChartPoint,
        bounds: Bounds,
        plotRect: CGRect
    ) -> CGPoint {
        let rawXSpan = bounds.xMax - bounds.xMin
        let rawYSpan = bounds.yMax - bounds.yMin
        let xSpan = (rawXSpan.isFinite && rawXSpan > 0) ? rawXSpan : 1
        let ySpan = (rawYSpan.isFinite && rawYSpan > 0) ? rawYSpan : 1
        let xRatio = CGFloat((point.x - bounds.xMin) / xSpan)
        let yRatio = CGFloat((point.y - bounds.yMin) / ySpan)
        return CGPoint(
            x: plotRect.minX + plotRect.width * xRatio,
            y: plotRect.minY + plotRect.height * (1 - yRatio)
        )
    }

    public static func nearestDatumIndex(
        to location: CGPoint,
        data: [GoatScatterDatum],
        bounds: Bounds,
        plotRect: CGRect,
        maxDistance: CGFloat = 44
    ) -> Int? {
        guard !data.isEmpty, plotRect.width > 0, plotRect.height > 0 else { return nil }
        var bestIndex: Int?
        var bestDist = maxDistance
        for datum in data {
            let pt = screenPosition(for: datum.point, bounds: bounds, plotRect: plotRect)
            let dist = hypot(pt.x - location.x, pt.y - location.y)
            if dist <= bestDist {
                bestDist = dist
                bestIndex = datum.flatIndex
            }
        }
        return bestIndex
    }
}

extension NativeChartCardView {
    // MARK: - Scatter Plot (Matches Android `NativeChartCanvas.kt:419-433`)

    func scatterPlot(for spec: GoatChartSpec) -> some View {
        let activeSeries = visibleSeries(in: spec)
        let data = GoatScatterPlotMath.flattenedData(from: activeSeries)
        let bounds = GoatScatterPlotMath.bounds(for: data)
        let rawXSpan = bounds.xMax - bounds.xMin
        let rawYSpan = bounds.yMax - bounds.yMin
        let xSpan = (rawXSpan.isFinite && rawXSpan > 0) ? rawXSpan : 1
        let ySpan = (rawYSpan.isFinite && rawYSpan > 0) ? rawYSpan : 1

        return GeometryReader { geo in
            let yAxisWidth: CGFloat = 46
            let topInset: CGFloat = 10
            let rightInset: CGFloat = 10
            let plotWidth = max(40, geo.size.width - yAxisWidth - rightInset)
            let plotHeight = max(80, geo.size.height - 26 - topInset)
            let plotRect = CGRect(x: yAxisWidth, y: topInset, width: plotWidth, height: plotHeight)

            ZStack(alignment: .topLeading) {
                Canvas { context, _ in
                    // Horizontal Y-axis hairlines
                    for tick in bounds.yTicks {
                        let ratio = CGFloat((tick - bounds.yMin) / ySpan)
                        let y = plotRect.minY + plotRect.height * (1 - ratio)
                        var gridPath = Path()
                        gridPath.move(to: CGPoint(x: plotRect.minX, y: y))
                        gridPath.addLine(to: CGPoint(x: plotRect.maxX, y: y))
                        context.stroke(
                            gridPath,
                            with: .color(palette.hairlineColor),
                            lineWidth: GoatTokens.Layout.hairlineWidth
                        )
                    }

                    // Vertical X-axis hairlines
                    for tick in bounds.xTicks {
                        let ratio = CGFloat((tick - bounds.xMin) / xSpan)
                        let x = plotRect.minX + plotRect.width * ratio
                        var gridPath = Path()
                        gridPath.move(to: CGPoint(x: x, y: plotRect.minY))
                        gridPath.addLine(to: CGPoint(x: x, y: plotRect.maxY))
                        context.stroke(
                            gridPath,
                            with: .color(palette.hairlineColor),
                            lineWidth: GoatTokens.Layout.hairlineWidth
                        )
                    }

                    // Crosshair guide for selected point
                    if let selectedIndex, data.indices.contains(selectedIndex) {
                        let center = GoatScatterPlotMath.screenPosition(
                            for: data[selectedIndex].point,
                            bounds: bounds,
                            plotRect: plotRect
                        )
                        var guide = Path()
                        guide.move(to: CGPoint(x: center.x, y: plotRect.minY))
                        guide.addLine(to: CGPoint(x: center.x, y: plotRect.maxY))
                        guide.move(to: CGPoint(x: plotRect.minX, y: center.y))
                        guide.addLine(to: CGPoint(x: plotRect.maxX, y: center.y))
                        context.stroke(
                            guide,
                            with: .color(palette.foregroundMuted.color.opacity(0.45)),
                            style: StrokeStyle(lineWidth: 1, dash: [3, 3])
                        )
                    }

                    // Scatter dots (unselected first, selected last on top)
                    for datum in data where datum.flatIndex != selectedIndex {
                        drawScatterDot(context: &context, datum: datum, bounds: bounds, plotRect: plotRect, isSelected: false)
                    }
                    if let selectedIndex, data.indices.contains(selectedIndex) {
                        drawScatterDot(context: &context, datum: data[selectedIndex], bounds: bounds, plotRect: plotRect, isSelected: true)
                    }
                }

                // Y-axis tick labels (>= 12pt, tabular digits)
                ForEach(Array(bounds.yTicks.enumerated()), id: \.offset) { _, tick in
                    let ratio = CGFloat((tick - bounds.yMin) / ySpan)
                    let y = plotRect.minY + plotRect.height * (1 - ratio)
                    Text(GoatChartValueFormatter.format(tick, unit: spec.unit, format: spec.format))
                        .font(.system(size: 12, weight: .regular))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                        .frame(width: yAxisWidth - 6, alignment: .trailing)
                        .position(x: (yAxisWidth - 6) / 2, y: y)
                }

                // X-axis numeric tick labels (>= 12pt, tabular digits, stride-decimated & edge-clamped)
                let xStride = max(1, Int(ceil(CGFloat(bounds.xTicks.count) / max(1, plotWidth / 52))))
                ForEach(Array(bounds.xTicks.enumerated()), id: \.offset) { idx, tick in
                    if idx % xStride == 0 || idx == bounds.xTicks.count - 1 {
                        let ratio = CGFloat((tick - bounds.xMin) / xSpan)
                        let x = plotRect.minX + plotRect.width * ratio
                        let clampedCenterX = plotRect.width >= 48
                            ? min(plotRect.maxX - 24, max(plotRect.minX + 24, x))
                            : plotRect.midX
                        Text(GoatChartValueFormatter.format(tick))
                            .font(.system(size: 12, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                            .lineLimit(1)
                            .frame(width: 48)
                            .position(x: clampedCenterX, y: plotRect.maxY + 14)
                    }
                }
            }
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { value in
                        selectedIndex = GoatScatterPlotMath.nearestDatumIndex(
                            to: value.location,
                            data: data,
                            bounds: bounds,
                            plotRect: plotRect
                        )
                    }
            )
        }
        .frame(height: 196)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(plotAccessibilityValue(for: spec))
        .accessibilityAdjustableAction { direction in
            adjustSelectedIndex(direction: direction, count: data.count)
        }
    }

    private func drawScatterDot(
        context: inout GraphicsContext,
        datum: GoatScatterDatum,
        bounds: BoundsAlias,
        plotRect: CGRect,
        isSelected: Bool
    ) {
        let center = GoatScatterPlotMath.screenPosition(for: datum.point, bounds: bounds, plotRect: plotRect)
        let fill = GoatChartSeriesPalette.color(
            for: datum.colorIndex,
            explicitHex: datum.hexColor,
            colorScheme: colorScheme
        )
        let alpha: Double = (selectedIndex == nil || isSelected) ? 0.90 : 0.36
        let radius: CGFloat = isSelected ? 7.0 : 4.5
        let dotRect = CGRect(x: center.x - radius, y: center.y - radius, width: radius * 2, height: radius * 2)
        context.fill(Path(ellipseIn: dotRect), with: .color(fill.opacity(alpha)))
        context.stroke(Path(ellipseIn: dotRect), with: .color(palette.card.color), lineWidth: 1.5)
    }

    private typealias BoundsAlias = GoatScatterPlotMath.Bounds

    @ViewBuilder
    func scatterReadoutContent(for spec: GoatChartSpec, activeSeries: [GoatChartSeries]) -> some View {
        let data = GoatScatterPlotMath.flattenedData(from: activeSeries)
        if let idx = selectedIndex, data.indices.contains(idx) {
            let datum = data[idx]
            let xText = GoatChartValueFormatter.format(datum.point.x)
            let yText = GoatChartValueFormatter.format(
                datum.point.y,
                unit: spec.unit,
                format: spec.format,
                prefix: datum.valuePrefix,
                suffix: datum.valueSuffix
            )
            Circle()
                .fill(GoatChartSeriesPalette.color(for: datum.colorIndex, explicitHex: datum.hexColor, colorScheme: colorScheme))
                .frame(width: 8, height: 8)
            if let label = datum.point.label, !label.isEmpty {
                Text(label)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
            } else if activeSeries.count > 1 {
                Text(datum.seriesName)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
            }
            Text("(\(xText), \(yText))")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
                .lineLimit(1)
        } else {
            Text(defaultReadoutHint(for: spec, activeCount: activeSeries.count))
                .font(.system(size: 12, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
        }
    }

    func scatterAccessibilityValue(for spec: GoatChartSpec) -> String {
        let activeSeries = visibleSeries(in: spec)
        let data = GoatScatterPlotMath.flattenedData(from: activeSeries)
        guard let idx = selectedIndex, data.indices.contains(idx) else {
            return voiceOverSummary(for: spec)
        }
        let datum = data[idx]
        let xText = GoatChartValueFormatter.format(datum.point.x)
        let yText = GoatChartValueFormatter.format(
            datum.point.y,
            unit: spec.unit,
            format: spec.format,
            prefix: datum.valuePrefix,
            suffix: datum.valueSuffix
        )
        let prefix = datum.point.label ?? (activeSeries.count > 1 ? datum.seriesName : GoatL10n.sourceText("Point \(idx + 1)", locale: effectiveLocale))
        return "\(prefix): X \(xText), Y \(yText)"
    }
}
