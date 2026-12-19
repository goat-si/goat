import SwiftUI

/// Dynamic Type-safe typography scale enforcing the `>=12pt` readability floor (`DESIGN.md`).
enum UsageTypography {
    static let sectionTitle = Font.subheadline.weight(.semibold)
    static let metricLabel = Font.footnote.weight(.medium)
    static let metricValue = Font.title3.weight(.semibold)
    static let rowTitle = Font.callout.weight(.medium)
    static let rowValue = Font.callout.weight(.semibold)
    static let caption = Font.footnote
    static let footnote = Font.footnote
    static let controlLabel = Font.footnote.weight(.semibold)
}

/// Compact range (`7d` / `30d` / `All`) + metric (`Tokens` / `Cost`) bar sharing one tactile monochrome grammar (`PHIL-03`, `PHIL-05`).
public struct UsageRangeSelectorBar: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    public let selectedRange: UsageRange
    public let selectedMetric: UsageChartMetric
    public let onSelectRange: (UsageRange) -> Void
    public let onSelectMetric: (UsageChartMetric) -> Void

    public init(
        selectedRange: UsageRange,
        selectedMetric: UsageChartMetric,
        onSelectRange: @escaping (UsageRange) -> Void,
        onSelectMetric: @escaping (UsageChartMetric) -> Void
    ) {
        self.selectedRange = selectedRange
        self.selectedMetric = selectedMetric
        self.onSelectRange = onSelectRange
        self.onSelectMetric = onSelectMetric
    }

    public var body: some View {
        if dynamicTypeSize.isAccessibilitySize {
            VStack(alignment: .leading, spacing: 10) {
                rangeControl
                metricControl
            }
        } else {
            HStack(spacing: 10) {
                rangeControl
                metricControl
            }
        }
    }

    private var rangeControl: some View {
        HStack(spacing: 2) {
            ForEach(UsageRange.allCases) { range in
                let isSelected = range == selectedRange
                Button {
                    onSelectRange(range)
                } label: {
                    Text(range.shortLabel)
                        .font(UsageTypography.controlLabel)
                        .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foregroundMuted.color)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, maxWidth: .infinity)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(
                            Capsule()
                                .fill(isSelected ? palette.primary.color : Color.clear)
                                .padding(3)
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(range.accessibilityLabel)
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .background(Capsule().fill(palette.recessedTray.color))
    }

    private var metricControl: some View {
        HStack(spacing: 2) {
            ForEach(UsageChartMetric.allCases) { metric in
                let isSelected = metric == selectedMetric
                Button {
                    onSelectMetric(metric)
                } label: {
                    Text(metric.label)
                        .font(UsageTypography.controlLabel)
                        .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foregroundMuted.color)
                        .padding(.horizontal, 12)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(
                            Capsule()
                                .fill(isSelected ? palette.primary.color : Color.clear)
                                .padding(3)
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Show \(metric.label.lowercased())")
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .background(Capsule().fill(palette.recessedTray.color))
        .fixedSize(horizontal: !dynamicTypeSize.isAccessibilitySize, vertical: false)
    }
}

/// Single-line fleet status bar placed above numbers (including on empty ledgers, matching RN #6339).
public struct UsageFleetStatusBar: View {
    @Environment(\.goatPalette) private var palette

    public let status: UsageFleetLedgerStatus
    public let onRetry: (() -> Void)?

    public init(
        status: UsageFleetLedgerStatus,
        onRetry: (() -> Void)? = nil
    ) {
        self.status = status
        self.onRetry = onRetry
    }

    public var body: some View {
        if let text = status.statusText {
            HStack(spacing: 8) {
                leadingIndicator
                Text(text)
                    .font(UsageTypography.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 4)
                if status.isRetryable, let onRetry {
                    Button(action: onRetry) {
                        Text("Retry")
                            .font(UsageTypography.controlLabel)
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 10)
                            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Retry reading fleet usage")
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, status.isRetryable ? 2 : 10)
            .background(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(palette.groupedCard.color)
            )
            .accessibilityIdentifier(status.accessibilityIdentifier)
        }
    }

    @ViewBuilder
    private var leadingIndicator: some View {
        switch status {
        case .silent:
            EmptyView()
        case .reading:
            ProgressView()
                .controlSize(.small)
                .tint(palette.primary.color)
                .accessibilityHidden(true)
        case .unsupported:
            Image(systemName: "info.circle")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
        case .failed:
            Image(systemName: "exclamationmark.triangle")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(palette.warning.color)
                .accessibilityHidden(true)
        }
    }
}

/// 4-tile overview metrics card with zero nested bordered boxes (`PHIL-01`), tabular numerals, and Dynamic Type support.
public struct UsageOverviewGrid: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    public let overview: UsageOverviewSummary
    public let isRefreshing: Bool

    public init(overview: UsageOverviewSummary, isRefreshing: Bool = false) {
        self.overview = overview
        self.isRefreshing = isRefreshing
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if dynamicTypeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: 14) {
                    tile(label: "Total tokens", value: UsageFormatting.formatTokens(overview.safeTotalTokens))
                    tile(label: "Estimated cost", value: UsageFormatting.formatUsd(overview.safeEstimatedCostUsd))
                    tile(label: "Cache hit ratio", value: UsageFormatting.formatPercent(overview.cacheHitRatio))
                    tile(label: "Active sessions", value: UsageFormatting.formatCount(overview.safeActiveSessions))
                }
            } else {
                VStack(spacing: 16) {
                    HStack(alignment: .top, spacing: 16) {
                        tile(label: "Total tokens", value: UsageFormatting.formatTokens(overview.safeTotalTokens))
                        tile(label: "Estimated cost", value: UsageFormatting.formatUsd(overview.safeEstimatedCostUsd))
                    }
                    HStack(alignment: .top, spacing: 16) {
                        tile(label: "Cache hit ratio", value: UsageFormatting.formatPercent(overview.cacheHitRatio))
                        tile(label: "Active sessions", value: UsageFormatting.formatCount(overview.safeActiveSessions))
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding + 2)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
        .opacity(isRefreshing ? 0.65 : 1.0)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(UsageSectionKind.overview.accessibilityLabel)
    }

    private func tile(label: String, value: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label)
                .font(UsageTypography.metricLabel)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(2)
            Text(value)
                .font(UsageTypography.metricValue)
                .foregroundStyle(palette.foreground.color)
                .goatTabularDigits()
                .lineLimit(1)
                .minimumScaleFactor(0.8)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(label), \(value)")
    }
}

/// Interactive monochrome daily bar chart with tactile drag scrubbing, haptic tick, and invariant-height readout (`PHIL-03`, `PHIL-04`).
public struct UsageDailyBarChartCard: View {
    @Environment(\.goatPalette) private var palette

    public let daily: [UsageDailyPoint]
    public let ratios: [Double]
    public let metric: UsageChartMetric
    public let selectedIndex: Int?
    public let onSelectIndex: (Int?) -> Void

    private static let chartHeight: CGFloat = 152

    public init(
        daily: [UsageDailyPoint],
        ratios: [Double],
        metric: UsageChartMetric,
        selectedIndex: Int?,
        onSelectIndex: @escaping (Int?) -> Void
    ) {
        self.daily = daily
        self.ratios = ratios
        self.metric = metric
        self.selectedIndex = selectedIndex
        self.onSelectIndex = onSelectIndex
    }

    private var selectedPoint: UsageDailyPoint? {
        guard let selectedIndex, daily.indices.contains(selectedIndex) else { return nil }
        return daily[selectedIndex]
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            headerReadout
            barsPlot
            axisFooter
        }
        .padding(GoatTokens.Layout.cardPadding + 2)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(UsageSectionKind.dailyChart.accessibilityLabel)
    }

    private var headerReadout: some View {
        HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 3) {
                if let point = selectedPoint {
                    Text("\(point.shortLabel) · \(sessionSummary(for: point))")
                        .font(UsageTypography.metricLabel)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                    Text(primaryReadout(for: point))
                        .font(UsageTypography.rowValue)
                        .foregroundStyle(palette.foreground.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                        .minimumScaleFactor(0.85)
                } else {
                    Text(metric == .tokens ? "Daily tokens" : "Daily cost")
                        .font(UsageTypography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Text("Drag or tap a bar to inspect")
                        .font(UsageTypography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 4)
            Button {
                onSelectIndex(nil)
            } label: {
                Text("Clear")
                    .font(UsageTypography.controlLabel)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 8)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .opacity(selectedPoint == nil ? 0 : 1)
            .disabled(selectedPoint == nil)
            .accessibilityHidden(selectedPoint == nil)
            .accessibilityLabel("Clear selected day")
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .center)
    }

    private var barsPlot: some View {
        GeometryReader { proxy in
            let width = max(proxy.size.width, 1)
            let count = daily.count
            let spacing = resolvedBarSpacing(count: count, availableWidth: width)
            let barRadius: CGFloat = spacing >= 3 ? 4 : (spacing >= 1 ? 2 : 0)

            HStack(alignment: .bottom, spacing: spacing) {
                ForEach(Array(daily.enumerated()), id: \.element.id) { index, point in
                    let ratio = index < ratios.count ? ratios[index] : 0.0
                    let isSelected = selectedIndex == index
                    let barHeight = barPixelHeight(ratio: ratio, maxHeight: Self.chartHeight)

                    VStack(spacing: 0) {
                        Spacer(minLength: 0)
                        RoundedRectangle(cornerRadius: barRadius, style: .continuous)
                            .fill(barColor(ratio: ratio, isSelected: isSelected))
                            .frame(height: barHeight)
                    }
                    .frame(maxWidth: .infinity, maxHeight: Self.chartHeight)
                    .contentShape(Rectangle())
                    .accessibilityHidden(true)
                    .id(point.id)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: Self.chartHeight)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { value in
                        guard count > 0 else { return }
                        let clampedX = min(max(0, value.location.x), width - 0.001)
                        let idx = min(count - 1, max(0, Int((clampedX / width) * CGFloat(count))))
                        onSelectIndex(idx)
                    }
            )
        }
        .frame(height: Self.chartHeight)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(metric == .tokens ? "Daily tokens bar chart" : "Daily cost bar chart")
        .accessibilityValue(chartAccessibilityValue)
        .accessibilityHint("Swipe up or down to inspect individual days")
        .accessibilityAdjustableAction { direction in
            guard !daily.isEmpty else { return }
            switch direction {
            case .increment:
                let next = min(daily.count - 1, (selectedIndex ?? -1) + 1)
                onSelectIndex(next)
            case .decrement:
                let prev = max(0, (selectedIndex ?? daily.count) - 1)
                onSelectIndex(prev)
            @unknown default:
                break
            }
        }
    }

    private var axisFooter: some View {
        HStack {
            Text(daily.first?.shortLabel ?? "")
                .font(UsageTypography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
                .lineLimit(1)
            Spacer(minLength: 8)
            Text(daily.last?.shortLabel ?? "")
                .font(UsageTypography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
                .lineLimit(1)
        }
    }

    private func resolvedBarSpacing(count: Int, availableWidth: CGFloat) -> CGFloat {
        guard count > 1 else { return 0 }
        let ideal: CGFloat = count > 18 ? 3 : 6
        let minBarWidth: CGFloat = 2
        let gaps = CGFloat(count - 1)
        let maxSpacing = (availableWidth - (CGFloat(count) * minBarWidth)) / gaps
        return max(0, min(ideal, floor(maxSpacing)))
    }

    private func barPixelHeight(ratio: Double, maxHeight: CGFloat) -> CGFloat {
        guard ratio.isFinite, ratio > 0 else { return 4 }
        return max(8, CGFloat(ratio) * maxHeight)
    }

    private func barColor(ratio: Double, isSelected: Bool) -> Color {
        guard ratio > 0 else {
            return isSelected ? palette.primary.color : palette.recessedTray.color
        }
        if selectedIndex != nil {
            return isSelected ? palette.primary.color : palette.iconMuted.color
        }
        return palette.primary.color
    }

    private func primaryReadout(for point: UsageDailyPoint) -> String {
        let tokens = UsageFormatting.formatTokens(point.safeTotalTokens)
        let cost = UsageFormatting.formatUsd(point.safeEstimatedCostUsd)
        return metric == .tokens ? "\(tokens) tokens · \(cost)" : "\(cost) · \(tokens) tokens"
    }

    private func sessionSummary(for point: UsageDailyPoint) -> String {
        let count = point.safeActiveSessions
        return count == 1 ? "1 session" : "\(UsageFormatting.formatCount(count)) sessions"
    }

    private var chartAccessibilityValue: String {
        if let point = selectedPoint {
            return "\(point.shortLabel): \(primaryReadout(for: point)), \(sessionSummary(for: point))"
        }
        return "\(daily.count) days"
    }
}

/// Model breakdown summary with clean flat rows and zero per-row divider clutter (`PHIL-01`).
public struct UsageModelBreakdownSection: View {
    @Environment(\.goatPalette) private var palette

    public let models: [UsageModelBreakdownItem]
    public let metric: UsageChartMetric
    public let shareForModel: (UsageModelBreakdownItem) -> Double

    public init(
        models: [UsageModelBreakdownItem],
        metric: UsageChartMetric,
        shareForModel: @escaping (UsageModelBreakdownItem) -> Double
    ) {
        self.models = models
        self.metric = metric
        self.shareForModel = shareForModel
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("By model")
                .font(UsageTypography.sectionTitle)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 2)

            VStack(alignment: .leading, spacing: 14) {
                ForEach(models) { item in
                    modelRow(item)
                }
            }
            .padding(GoatTokens.Layout.cardPadding + 2)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(UsageSectionKind.models.accessibilityLabel)
    }

    private func modelRow(_ item: UsageModelBreakdownItem) -> some View {
        let share = shareForModel(item)
        let costLabel = item.safeEstimatedCostUsd.map(UsageFormatting.formatUsd) ?? "Unpriced"
        let tokenLabel = UsageFormatting.formatTokens(item.safeTotalTokens)

        return VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                providerInitialDisc(providerLabel: item.providerLabel, fallbackName: item.modelName)
                VStack(alignment: .leading, spacing: 2) {
                    Text(item.modelName)
                        .font(UsageTypography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Text("\(item.providerLabel) · \(sessionText(item.safeSessionCount))")
                        .font(UsageTypography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
                VStack(alignment: .trailing, spacing: 2) {
                    Text(metric == .tokens ? tokenLabel : costLabel)
                        .font(UsageTypography.rowValue)
                        .foregroundStyle(palette.foreground.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                    Text(metric == .tokens ? costLabel : "\(tokenLabel) tokens")
                        .font(UsageTypography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                }
            }

            GeometryReader { proxy in
                let fullWidth = max(proxy.size.width, 1)
                let fillWidth = share > 0 ? max(4, fullWidth * CGFloat(min(1.0, max(0.0, share)))) : 0
                ZStack(alignment: .leading) {
                    Capsule()
                        .fill(palette.recessedTray.color)
                    if fillWidth > 0 {
                        Capsule()
                            .fill(palette.primary.color)
                            .frame(width: fillWidth)
                    }
                }
            }
            .frame(height: 4)
            .accessibilityHidden(true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(
            "\(item.modelName), \(item.providerLabel), \(tokenLabel) tokens, \(costLabel), \(sessionText(item.safeSessionCount))"
        )
    }

    private func providerInitialDisc(providerLabel: String, fallbackName: String) -> some View {
        let trimmedProvider = providerLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedFallback = fallbackName.trimmingCharacters(in: .whitespacesAndNewlines)
        let source = trimmedProvider.isEmpty ? trimmedFallback : trimmedProvider
        let initial = source.first.map { String($0).uppercased() } ?? "·"
        return Text(initial)
            .font(.system(size: 12, weight: .bold, design: .rounded))
            .foregroundStyle(palette.primaryForeground.color)
            .frame(width: 24, height: 24)
            .background(Circle().fill(palette.primary.color))
            .accessibilityHidden(true)
    }

    private func sessionText(_ count: Int) -> String {
        count == 1 ? "1 session" : "\(UsageFormatting.formatCount(count)) sessions"
    }
}

/// Fleet `By machine` breakdown rendered strictly at the bottom of the screen (`PHIL-07`).
public struct UsageMachinesBreakdownSection: View {
    @Environment(\.goatPalette) private var palette

    public let machines: [UsageMachineBreakdownItem]
    public let omittedMachineCount: Int
    public let metric: UsageChartMetric
    public let selectedMachineID: String?
    public let onSelectMachine: (UsageMachineBreakdownItem) -> Void

    public init(
        machines: [UsageMachineBreakdownItem],
        omittedMachineCount: Int,
        metric: UsageChartMetric,
        selectedMachineID: String?,
        onSelectMachine: @escaping (UsageMachineBreakdownItem) -> Void
    ) {
        self.machines = machines
        self.omittedMachineCount = omittedMachineCount
        self.metric = metric
        self.selectedMachineID = selectedMachineID
        self.onSelectMachine = onSelectMachine
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline) {
                Text("By machine")
                    .font(UsageTypography.sectionTitle)
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer()
                if !machines.isEmpty {
                    Text(UsageFormatting.formatCount(machines.count))
                        .font(UsageTypography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
            }
            .padding(.horizontal, 2)

            if !machines.isEmpty {
                VStack(spacing: 4) {
                    ForEach(machines) { machine in
                        machineRow(machine)
                    }
                }
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .goatCardStyle(palette)
            }

            if omittedMachineCount > 0 {
                Text("Machines not asked: \(UsageFormatting.formatCount(omittedMachineCount))")
                    .font(UsageTypography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .padding(.horizontal, 4)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(UsageSectionKind.byMachine.accessibilityLabel)
    }

    private func machineRow(_ machine: UsageMachineBreakdownItem) -> some View {
        let isSelected = selectedMachineID == machine.id
        let tokens = UsageFormatting.formatTokens(machine.safeTotalTokens)
        let cost = UsageFormatting.formatUsd(machine.safeEstimatedCostUsd)

        return Button {
            onSelectMachine(machine)
        } label: {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(machine.name)
                        .font(UsageTypography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    if let subtitle = machine.statusSubtitle {
                        Text(subtitle)
                            .font(UsageTypography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                    } else {
                        Text(metric == .tokens ? cost : "\(tokens) tokens")
                            .font(UsageTypography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                if machine.status == .reporting {
                    Text(metric == .tokens ? tokens : cost)
                        .font(UsageTypography.rowValue)
                        .foregroundStyle(palette.foreground.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                } else {
                    Image(systemName: machine.status == .unreachable ? "wifi.slash" : "clock.arrow.circlepath")
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(machine.status == .unreachable ? palette.warning.color : palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(isSelected ? palette.rowSelected.color : Color.clear)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(machineAccessibilityLabel(machine, tokens: tokens, cost: cost))
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private func machineAccessibilityLabel(
        _ machine: UsageMachineBreakdownItem,
        tokens: String,
        cost: String
    ) -> String {
        if let subtitle = machine.statusSubtitle {
            return "\(machine.name), \(subtitle)"
        }
        return "\(machine.name), \(tokens) tokens, \(cost)"
    }
}

/// Honest empty-ledger guidance shown below the zeroed overview (`UX-STATE-01`).
public struct UsageEmptyGuidanceCard: View {
    @Environment(\.goatPalette) private var palette

    public let range: UsageRange
    public let onSelectAllRange: (() -> Void)?

    public init(range: UsageRange, onSelectAllRange: (() -> Void)? = nil) {
        self.range = range
        self.onSelectAllRange = onSelectAllRange
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("No usage recorded for \(range.accessibilityLabel.lowercased())")
                .font(UsageTypography.rowTitle)
                .foregroundStyle(palette.foreground.color)
            Text("Run a session on a connected host or widen the date range to inspect earlier token and cost totals.")
                .font(UsageTypography.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
            if range != .all, let onSelectAllRange {
                GoatPrimaryButton("Show all time", action: onSelectAllRange)
                    .padding(.top, 2)
            }
        }
        .padding(GoatTokens.Layout.cardPadding + 2)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
        .accessibilityElement(children: .contain)
    }
}
