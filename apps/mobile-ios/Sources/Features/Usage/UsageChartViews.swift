import Charts
import SwiftUI

struct UsageChartCard: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: UsageViewModel

    var body: some View {
        let series = chartSeries
        let selection = usageChartSelection(columns: series.columns, selectedKey: viewModel.selectedDayKey)
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(viewModel.metric == .cost ? GoatL10n.sourceText("Raw token cost") : GoatL10n.sourceText("Processed tokens"))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(headline)
                        .font(.system(size: 34, weight: .bold))
                        .foregroundStyle(palette.foreground.color)
                        .monospacedDigit()
                    Text(subhead)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Spacer()
                if viewModel.periodOnlyModel == nil {
                Picker(GoatL10n.sourceText("Chart"), selection: Binding(
                    get: { viewModel.displayedChartKind },
                    set: { viewModel.selectChartKind($0) }
                )) {
                    ForEach(viewModel.chartKindOptions) { kind in
                        Text(kind.label).tag(kind)
                    }
                }
                .pickerStyle(.segmented)
                .frame(maxWidth: viewModel.chartKindOptions.count > 2 ? 210 : 140)
                .accessibilityLabel(GoatL10n.sourceText("Chart"))
                }
            }

            if let model = viewModel.periodOnlyModel {
                VStack(alignment: .leading, spacing: 8) {
                    Text("\(model.model), \(viewModel.range.periodLabel)")
                    Text(GoatL10n.sourceText("\(UsageFormatting.formatTokens(viewModel.mergedTokens)) tokens · \(model.costUsd == nil ? GoatL10n.sourceText("Unpriced") : UsageFormatting.formatUsd(viewModel.mergedCostUsd))"))
                        .font(GoatTokens.Typography.sectionTitle)
                    Text(GoatL10n.sourceText("Daily usage by model isn't available yet. This shows the total for the period."))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            } else if viewModel.displayedChartKind == .heatmap, let heatmap = series.heatmap {
                UsageHeatmapGrid(heatmap: heatmap, metric: viewModel.metric, selectedDayKey: viewModel.selectedDayKey) { key in
                    viewModel.tapDay(key)
                }
            } else if series.columns.contains(where: { $0.total > 0 }) {
                if let inspected = selection.inspected {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text(inspected.label)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                            Spacer()
                            Text(viewModel.metric == .cost ? UsageFormatting.formatUsd(inspected.total) : UsageFormatting.formatTokens(inspected.total))
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                                .monospacedDigit()
                        }
                        ForEach(inspected.segments) { segment in
                            HStack(spacing: 6) {
                                Circle().fill(usageProviderInk(segment.provider, palette: palette)).frame(width: 6, height: 6)
                                Text("\(segment.provider.label): \(viewModel.metric == .cost ? UsageFormatting.formatUsd(segment.value) : UsageFormatting.formatTokens(segment.value))")
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                    }
                    .font(GoatTokens.Typography.caption)
                    .padding(10)
                    .background(palette.screen.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                }
                UsageColumnChart(
                    columns: series.columns,
                    kind: viewModel.displayedChartKind == .line ? .line : .bar,
                    metric: viewModel.metric,
                    selectedDayKey: viewModel.selectedDayKey,
                    onTap: { viewModel.tapDay($0) }
                )
                HStack {
                    Text(series.columns.first?.label ?? "")
                    Spacer()
                    Text(series.columns.last?.label ?? "")
                }
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                SettingsWrapFlowLayout(spacing: 12, lineSpacing: 6) {
                    ForEach(usageProviderBands(series.columns)) { band in
                        HStack(spacing: 4) {
                            Circle().fill(usageProviderInk(band.provider, palette: palette)).frame(width: 8, height: 8)
                            Text(band.provider.label)
                        }
                    }
                }
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            } else {
                Text(GoatL10n.sourceText("No activity in this window."))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, minHeight: 180)
            }
        }
        .padding(16)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
    }

    private var headline: String {
        if viewModel.metric == .cost {
            return UsageFormatting.formatUsd(viewModel.merged.totals.costUsd) + "*"
        }
        return UsageFormatting.formatTokens(viewModel.merged.totals.totalTokens)
    }

    private var subhead: String {
        if viewModel.metric == .cost {
            return GoatL10n.sourceText("* if billed at full API rate")
        }
        let count = viewModel.merged.totals.sessions
        return count == 1 ? GoatL10n.sourceText("Across 1 session") : GoatL10n.sourceText("Across \(UsageFormatting.formatCount(count)) sessions")
    }

    private var chartSeries: (columns: [UsageChartColumn], heatmap: UsageHeatmap?) {
        let merged = viewModel.merged
        let window = viewModel.window
        let useHourly = viewModel.range == .oneDay && (hourlyCoversDays(hourly: merged.hourly, daily: merged.daily) || merged.daily.isEmpty)
        let columns: [UsageChartColumn]
        if useHourly {
            let formatter = ISO8601DateFormatter()
            formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            let buckets = merged.hourly.map { bucket in
                var bucket = bucket
                let date = formatter.date(from: bucket.key) ?? ISO8601DateFormatter().date(from: bucket.key)
                if let date { bucket.key = usageISO8601(date) }
                return bucket
            }
            let hours = usageDayHours(now: viewModel.now, timeZone: viewModel.timeZone)
            columns = zip(hours, buildChartColumns(keys: hours.map(usageISO8601), buckets: buckets, metric: viewModel.metric)).map { date, column in
                var column = column
                column.label = formatUsageHour(date, timeZone: viewModel.timeZone)
                return column
            }
        } else {
            let days = trimLeadingIdleDays(
                enumerateUsageDays(sinceDay: window.sinceDay, untilDay: window.untilDay),
                daily: merged.daily,
                trim: viewModel.range == .all
            )
            columns = groupUsageChartColumns(buildChartColumns(keys: days, buckets: merged.daily, metric: viewModel.metric))
        }
        let heatmap = viewModel.displayedChartKind == .heatmap
            ? buildUsageHeatmap(range: viewModel.range, metric: viewModel.metric, daily: merged.daily, now: viewModel.now, timeZone: viewModel.timeZone)
            : nil
        return (columns, heatmap)
    }
}

struct UsageColumnChart: View {
    @Environment(\.goatPalette) private var palette
    var columns: [UsageChartColumn]
    var kind: UsageChartKind
    var metric: UsageChartMetric
    var selectedDayKey: String?
    var onTap: (String) -> Void

    var body: some View {
        let selection = usageChartSelection(columns: columns, selectedKey: selectedDayKey)
        // VoiceOver reads these names with each value.
        let when = GoatL10n.sourceTextInContext("chart", "When")
        let bottom = GoatL10n.sourceTextInContext("chart", "Bottom")
        let top = GoatL10n.sourceTextInContext("chart", "Top")
        let provider = GoatL10n.sourceText("Provider")
        Chart {
            if kind == .line {
                ForEach(usageProviderBands(columns)) { band in
                    ForEach(band.points) { point in
                        AreaMark(x: .value(when, point.key), yStart: .value(bottom, point.bottom),
                                 yEnd: .value(top, point.top), series: .value(provider, band.provider.rawValue))
                            .foregroundStyle(usageProviderInk(band.provider, palette: palette).opacity(0.3))
                        LineMark(x: .value(when, point.key), y: .value(metric.label, point.top),
                                 series: .value(provider, band.provider.rawValue))
                            .foregroundStyle(usageProviderInk(band.provider, palette: palette))
                    }
                }
                if let column = selection.inspected {
                    RuleMark(x: .value(when, column.key))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineStyle(StrokeStyle(lineWidth: 1))
                    PointMark(x: .value(when, column.key), y: .value(metric.label, column.total))
                        .foregroundStyle(palette.foreground.color)
                }
            } else {
                ForEach(columns) { column in
                ForEach(column.segments) { segment in
                    BarMark(
                        x: .value(when, column.key),
                        y: .value(metric.label, segment.value)
                    )
                    .foregroundStyle(usageProviderInk(segment.provider, palette: palette).opacity(selection.opacity(for: column)))
                }
                }
            }
        }
        // Every column keeps its slot, idle hours and days included (RN draws one column per key,
        // UsageDailyChart.tsx); without the domain Swift Charts only lays out keys that have a mark.
        .chartXScale(domain: columns.map(\.key))
        .chartXAxis(.hidden)
        .chartOverlay { proxy in
            GeometryReader { geometry in
                Rectangle()
                    .fill(Color.clear)
                    .contentShape(Rectangle())
                    .onTapGesture { location in
                        guard let frame = proxy.plotFrame else { return }
                        let plot = geometry[frame]
                        guard plot.width > 0, !columns.isEmpty else { return }
                        let relative = min(max(0, (location.x - plot.minX) / plot.width), 0.999)
                        let index = Int(relative * CGFloat(columns.count))
                        guard columns.indices.contains(index) else { return }
                        onTap(columns[index].key)
                    }
            }
        }
        .frame(height: 180)
        .opacity(1)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(metric == .cost ? GoatL10n.sourceText("Raw token cost") : GoatL10n.sourceText("Processed tokens"))
    }

}

func usageProviderInk(_ provider: UsageProviderKind, palette: GoatColorPalette) -> Color {
        let index = UsageProviderKind.displayOrder.firstIndex(of: provider) ?? 0
        let inks = [
            palette.foreground.color,
            palette.attention.color,
            palette.foregroundMuted.color,
            palette.iconMuted.color,
            palette.focus.color,
            palette.prMerged.color,
            palette.statusOnline.color,
            palette.warning.color,
            palette.prOpen.color,
        ]
        return inks[index % inks.count]
}

struct UsageHeatmapGrid: View {
    @Environment(\.goatPalette) private var palette
    var heatmap: UsageHeatmap
    var metric: UsageChartMetric
    var selectedDayKey: String?
    var onTap: (String) -> Void

    private var layout: HeatmapLayout { heatmapLayout(weeks: heatmap.weeks) }
    private let gradeOpacity: [Double] = [0.07, 0.25, 0.45, 0.7, 1]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 4) {
                VStack(spacing: 0) {
                    Color.clear.frame(width: CGFloat(heatmapLabelWidth), height: 14)
                    ForEach(0..<7, id: \.self) { row in
                        Text(row % 2 == 1 ? weekday(row) : "")
                            .goatFont(.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .frame(width: CGFloat(heatmapLabelWidth), height: CGFloat(layout.step), alignment: .leading)
                    }
                }
                if layout.scrolls {
                    // RN scrolls only a grid wider than the card and opens on the latest week (UsageTokenHeatmap.tsx:124-130).
                    ScrollViewReader { reader in
                        ScrollView(.horizontal, showsIndicators: false) { weeksGrid }
                            .onAppear {
                                if let week = heatmapInitialScrollWeek(weeks: heatmap.weeks) {
                                    reader.scrollTo(week, anchor: .trailing)
                                }
                            }
                    }
                } else {
                    weeksGrid
                }
                Spacer(minLength: 0)
            }
            if let picked = heatmap.days.first(where: { $0.date == selectedDayKey && $0.inRange }) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(UsageFormatting.formatDayLong(picked.date))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(GoatL10n.sourceText("\(UsageFormatting.formatTokens(picked.totalTokens)) tokens · \(UsageFormatting.formatUsd(picked.costUsd)) · \(sessionCount(picked.sessions))"))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.screen.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
            }
            HStack {
                Text(heatmap.activeDays == 1 ? GoatL10n.sourceText("1 active day") : GoatL10n.sourceText("\(heatmap.activeDays) active days"))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer()
                Text(GoatL10n.sourceText("Less"))
                    .goatFont(.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                ForEach(0..<5, id: \.self) { grade in
                    RoundedRectangle(cornerRadius: 3, style: .continuous)
                        .fill(palette.foreground.color.opacity(gradeOpacity[grade]))
                        .frame(width: 11, height: 11)
                }
                Text(GoatL10n.string(forKey: "usage_heatmap_more", defaultValue: "More"))
                    .goatFont(.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("usage-token-heatmap")
    }

    private var weeksGrid: some View {
        VStack(alignment: .leading, spacing: 0) {
            ZStack(alignment: .topLeading) {
                // Fixed like RN's month row (height 14, width gridWidth); a bare clear spacer takes the whole card.
                Color.clear.frame(width: CGFloat(layout.width), height: 14)
                ForEach(heatmap.months) { month in
                    Text(monthName(month))
                        .goatFont(.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .offset(x: CGFloat(month.week) * CGFloat(layout.step))
                }
            }
            HStack(alignment: .top, spacing: CGFloat(layout.gap)) {
                ForEach(0..<heatmap.weeks, id: \.self) { week in
                    VStack(spacing: CGFloat(layout.gap)) {
                        ForEach(days(in: week)) { day in
                            Button {
                                guard day.inRange else { return }
                                onTap(day.date)
                            } label: {
                                RoundedRectangle(cornerRadius: 3, style: .continuous)
                                    .fill(day.inRange ? palette.foreground.color.opacity(gradeOpacity[min(day.grade, 4)]) : Color.clear)
                                    .frame(width: CGFloat(layout.cell), height: CGFloat(layout.cell))
                                    .overlay {
                                        if selectedDayKey == day.date {
                                            RoundedRectangle(cornerRadius: 3, style: .continuous)
                                                .stroke(palette.foreground.color, lineWidth: 1)
                                        }
                                    }
                            }
                            .buttonStyle(.plain)
                            .disabled(!day.inRange)
                            .accessibilityLabel(day.inRange ? "\(UsageFormatting.formatDayLong(day.date)): \(value(day))" : "")
                        }
                    }
                    .id(week)
                }
            }
        }
    }

    private func days(in week: Int) -> [UsageHeatmapDay] {
        heatmap.days.filter { $0.week == week }.sorted { $0.weekday < $1.weekday }
    }

    private func weekday(_ row: Int) -> String {
        let symbols = GoatDateFormatters.shortWeekdaySymbols()
        guard symbols.indices.contains(row) else { return "" }
        return symbols[row]
    }

    private func monthName(_ month: UsageHeatmapMonth) -> String {
        let names = GoatDateFormatters.shortMonthSymbols()
        guard names.indices.contains(month.month) else { return "" }
        return names[month.month]
    }

    private func value(_ day: UsageHeatmapDay) -> String {
        metric == .cost ? UsageFormatting.formatUsd(day.costUsd) : GoatL10n.sourceText("\(UsageFormatting.formatTokens(day.totalTokens)) tokens")
    }

    private func sessionCount(_ count: Int) -> String {
        count == 1 ? GoatL10n.sourceText("1 session") : GoatL10n.sourceText("\(count) sessions")
    }
}
