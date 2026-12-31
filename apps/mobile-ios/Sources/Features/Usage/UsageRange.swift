import Foundation

/// Tokens & cost ranges. React Native `ledger/usageRange.ts:5-17`.
public enum UsageRange: String, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case oneDay = "1d"
    case sevenDays = "7d"
    case thirtyDays = "30d"
    case all = "all"

    public var id: String { rawValue }

    /// `UsageRouteScreen.tsx:351-356`.
    public var shortLabel: String {
        switch self {
        case .oneDay: return GoatL10n.sourceText("\(1)D")
        case .sevenDays: return GoatL10n.sourceText("\(7)D")
        case .thirtyDays: return GoatL10n.sourceText("\(30)D")
        case .all: return GoatL10n.sourceText("All")
        }
    }

    /// The range beside a model's name.
    var periodLabel: String {
        switch self {
        case .oneDay: return GoatL10n.sourceText("\(1)d")
        case .sevenDays: return GoatL10n.sourceText("\(7)d")
        case .thirtyDays: return GoatL10n.sourceText("\(30)d")
        case .all: return GoatL10n.sourceText("All")
        }
    }

    /// `UsageRouteScreen.tsx:351-356` accessibility labels.
    public var accessibilityLabel: String {
        switch self {
        case .oneDay: return GoatL10n.sourceText("Today, by hour")
        case .sevenDays: return GoatL10n.sourceText("Past 7 days")
        case .thirtyDays: return GoatL10n.sourceText("Past 30 days")
        case .all: return GoatL10n.sourceText("All time")
        }
    }
}

/// `usageChartData.ts:7`.
public enum UsageChartMetric: String, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case tokens
    case cost

    public var id: String { rawValue }

    /// `UsageRouteScreen.tsx:358-361`.
    public var label: String {
        switch self {
        case .tokens: return GoatL10n.sourceText("Tokens")
        case .cost: return GoatL10n.sourceText("Cost")
        }
    }
}

/// Bar and line are `UsageDailyChart`; heatmap is the long-range calendar.
public enum UsageChartKind: String, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case heatmap
    case line
    case bar

    public var id: String { rawValue }

    /// `UsageRouteScreen.tsx:316-320`.
    public var label: String {
        switch self {
        case .heatmap: return GoatL10n.sourceText("Heatmap")
        case .line: return GoatL10n.sourceText("Line")
        case .bar: return GoatL10n.sourceText("Bar")
        }
    }

    public static func options(for range: UsageRange) -> [UsageChartKind] {
        if heatmapRangeOf(range) != nil {
            return [.heatmap, .line, .bar]
        }
        return [.line, .bar]
    }
}

/// Whether a long range is showing the calendar or the bar/line chart. `UsageRouteScreen.tsx:114`.
public enum UsageLongRangeView: String, Sendable, Equatable, Hashable {
    case heatmap
    case chart
}

/// `ledger/usageRange.ts:15-17`.
public func heatmapRangeOf(_ range: UsageRange) -> UsageRange? {
    switch range {
    case .thirtyDays, .all:
        return range
    case .oneDay, .sevenDays:
        return nil
    }
}

/// `UsageRouteScreen.tsx:314-321`.
public func chartKindOptions(for range: UsageRange) -> [UsageChartKind] {
    UsageChartKind.options(for: range)
}

/// Summary window. `ledger/usageRange.ts:23-36` and `packages/shared/src/usageFormat.ts` `makeWindow`.
public struct UsageWindow: Sendable, Equatable {
    public var sinceDay: String
    public var untilDay: String
    public var timeZone: String
    public var resolution: String

    public init(
        sinceDay: String,
        untilDay: String,
        timeZone: String,
        resolution: String
    ) {
        self.sinceDay = sinceDay
        self.untilDay = untilDay
        self.timeZone = timeZone
        self.resolution = resolution
    }
}

/// The days of a range, ending with today in this time zone. Only today without the shared core.
public func usageRangeWindow(_ range: UsageRange, now: Date = Date(), timeZone: TimeZone = .current) -> UsageWindow {
    let today = usageDayKey(now, timeZone: timeZone)
    let days = UsageRustBridge.days(of: range, today: today)
    return UsageWindow(
        sinceDay: days?.since ?? today,
        untilDay: days?.until ?? today,
        timeZone: timeZone.identifier,
        resolution: range == .oneDay ? "hour" : "day"
    )
}

func usageDayKey(_ date: Date, timeZone: TimeZone) -> String {
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = timeZone
    let parts = calendar.dateComponents([.year, .month, .day], from: date)
    return String(format: "%04d-%02d-%02d", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0)
}

/// `usageEnvironmentSelection.ts:4-16`. Null means every current environment, including ones connected later.
public func toggleUsageEnvironment(
    selected: Set<String>?,
    environments: [String],
    toggledId: String
) -> Set<String>? {
    var next = Set(environments.filter { selected == nil || selected?.contains($0) == true })
    if environments.contains(toggledId) {
        if next.contains(toggledId) {
            next.remove(toggledId)
        } else {
            next.insert(toggledId)
        }
    }
    return environments.allSatisfy { next.contains($0) } ? nil : next
}
