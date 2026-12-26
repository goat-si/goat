import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

extension NativeChartCardView {
    // MARK: - Line / Area Chart

    func lineAreaPlot(for spec: GoatChartSpec, filled: Bool) -> some View {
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

    func radialPlot(for spec: GoatChartSpec, isDonut: Bool) -> some View {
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
                            Text(selectedIndex.flatMap { idx in idx < spec.labels.count ? spec.labels[idx] : nil } ?? GoatL10n.sourceText("Total", locale: effectiveLocale))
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

    func kpiGridPlot(for spec: GoatChartSpec) -> some View {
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

    func tablePlot(for spec: GoatChartSpec) -> some View {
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

    struct LegendEntry: Identifiable {
        let id: Int
        let name: String
        let colorIndex: Int
        let hexColor: String?
    }

    func legendEntries(for spec: GoatChartSpec) -> [LegendEntry] {
        guard spec.kind != .donut && spec.kind != .pie && spec.kind != .kpi && spec.kind != .table else {
            return []
        }
        return spec.series.enumerated().map { idx, entry in
            LegendEntry(id: idx, name: entry.name, colorIndex: entry.colorIndex, hexColor: entry.hexColor)
        }
    }

    func legendView(for spec: GoatChartSpec) -> some View {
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
                .accessibilityLabel(GoatL10n.sourceText("Toggle \(entry.name)", locale: effectiveLocale))
                .accessibilityAddTraits(isHidden ? [] : .isSelected)
            }
        }
    }

    // MARK: - Streaming Skeleton & Malformed Fallback

    var streamingSkeletonCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(fallbackTitle ?? GoatL10n.sourceText("Chart", locale: effectiveLocale))
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Spacer()
                Text(GoatL10n.sourceText("Streaming...", locale: effectiveLocale))
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(subSurfaceColor)
                .frame(height: 196)
                .overlay(
                    Text(GoatL10n.sourceText("Preparing chart...", locale: effectiveLocale))
                        .font(.system(size: 12, weight: .regular))
                        .foregroundStyle(palette.foregroundMuted.color)
                )
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(
            fallbackTitle.map { GoatL10n.sourceText("Loading \($0)", locale: effectiveLocale) }
                ?? GoatL10n.sourceText("Loading chart", locale: effectiveLocale)
        )
    }

    func malformedFallbackCard(raw: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(fallbackTitle ?? GoatL10n.sourceText("Chart JSON", locale: effectiveLocale))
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
                        Text(didCopyFallback ? GoatL10n.sourceText("Copied", locale: effectiveLocale) : GoatL10n.sourceText("Copy", locale: effectiveLocale))
                            .font(.system(size: 12, weight: .medium))
                    }
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 8)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Copy chart JSON", locale: effectiveLocale))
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
        .accessibilityLabel(GoatL10n.sourceText("Chart JSON code fallback", locale: effectiveLocale))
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

    func visibleSeries(in spec: GoatChartSpec) -> [GoatChartSeries] {
        spec.series.enumerated().compactMap { idx, entry in
            hiddenSeriesIndices.contains(idx) ? nil : entry
        }
    }

    func cartesianRange(for spec: GoatChartSpec, activeSeries: [GoatChartSeries]) -> (min: Double, max: Double) {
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

    func adjustSelectedIndex(direction: AccessibilityAdjustmentDirection, count: Int) {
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

    func plotAccessibilityValue(for spec: GoatChartSpec) -> String {
        if spec.kind == .scatter {
            return scatterAccessibilityValue(for: spec)
        }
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

    func voiceOverSummary(for spec: GoatChartSpec) -> String {
        let locale = effectiveLocale
        let kind = spec.kind.localizedName(locale: locale)
        let titlePart = spec.title ?? fallbackTitle ?? kind
        switch spec.kind {
        case .kpi:
            let itemsSummary = spec.kpiItems.map { "\($0.label) \($0.formattedValue)" }.joined(separator: ", ")
            return "\(titlePart), \(itemsSummary)"
        case .table:
            return GoatL10n.sourceText("\(titlePart), table with \(spec.tableRows.count) rows and \(spec.tableColumns.count) columns", locale: locale)
        case .donut, .pie:
            let values = spec.series.first?.values.compactMap { $0 } ?? []
            let total = values.reduce(0, +)
            let totalText = GoatChartValueFormatter.format(total, unit: spec.unit, format: spec.format)
            return GoatL10n.sourceText("\(titlePart), \(kind), \(spec.labels.count) slices, total \(totalText)", locale: locale)
        case .scatter:
            let points = GoatScatterPlotMath.flattenedData(from: spec.series).map(\.point)
            if let xMin = points.map(\.x).min(), let xMax = points.map(\.x).max(),
               let yMin = points.map(\.y).min(), let yMax = points.map(\.y).max() {
                let xLo = GoatChartValueFormatter.format(xMin)
                let xHi = GoatChartValueFormatter.format(xMax)
                let yLo = GoatChartValueFormatter.format(yMin, unit: spec.unit, format: spec.format)
                let yHi = GoatChartValueFormatter.format(yMax, unit: spec.unit, format: spec.format)
                return GoatL10n.sourceText("\(titlePart), \(kind), \(points.count) points, X \(xLo) to \(xHi), Y \(yLo) to \(yHi)", locale: locale)
            }
            return "\(titlePart), \(kind)"
        default:
            let allVals = spec.series.flatMap { $0.values.compactMap { $0 } }
            if let minV = allVals.min(), let maxV = allVals.max() {
                let minText = GoatChartValueFormatter.format(minV, unit: spec.unit, format: spec.format)
                let maxText = GoatChartValueFormatter.format(maxV, unit: spec.unit, format: spec.format)
                return GoatL10n.sourceText("\(titlePart), \(kind), \(spec.labels.count) data points from \(minText) to \(maxText)", locale: locale)
            }
            return "\(titlePart), \(kind)"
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
