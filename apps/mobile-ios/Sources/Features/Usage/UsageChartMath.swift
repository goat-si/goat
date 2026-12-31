import Foundation

/// `usageHeatmapLayout.ts:2-18`.
public struct HeatmapLayout: Sendable, Equatable {
    public var cell: Int
    public var gap: Int
    public var step: Int
    public var width: Int
    public var scrolls: Bool
}

public let heatmapLabelWidth = 28

public func heatmapLayout(weeks: Int) -> HeatmapLayout {
    let short = weeks <= 10
    let cell = short ? 22 : 11
    let gap = short ? 4 : 3
    let step = cell + gap
    return HeatmapLayout(
        cell: cell,
        gap: gap,
        step: step,
        width: max(0, weeks * step - gap),
        scrolls: weeks > 10
    )
}

func heatmapInitialScrollWeek(weeks: Int) -> Int? {
    heatmapLayout(weeks: weeks).scrolls ? weeks - 1 : nil
}

/// A row of the shared core with its part of the total in the chosen metric.
@dynamicMemberLookup
public struct UsageShare<Row: Decodable & Sendable & Equatable>: Decodable, Sendable, Equatable {
    public var row: Row
    public var share: Double

    private enum CodingKeys: String, CodingKey { case share }

    public init(from decoder: any Decoder) throws {
        row = try Row(from: decoder)
        share = try decoder.container(keyedBy: CodingKeys.self).decode(Double.self, forKey: .share)
    }

    public subscript<Value>(dynamicMember member: KeyPath<Row, Value>) -> Value { row[keyPath: member] }
}

extension UsageShare: Identifiable where Row: Identifiable {
    public var id: Row.ID { row.id }
}

public struct UsageChartSegment: Decodable, Identifiable, Sendable, Equatable {
    public var provider: UsageProviderKind
    public var value: Double
    public var id: String { provider.rawValue }
}

/// One hour, one day, or several days of a long history.
public struct UsageChartColumn: Decodable, Identifiable, Sendable, Equatable {
    public var key: String
    /// A day, or the hour "00" to "23".
    public var startKey: String
    public var endKey: String?
    public var total: Double
    public var segments: [UsageChartSegment]
    public var id: String { key }
    /// The part of providers without a segment.
    var unnamed: Double {
        let rest = total - segments.reduce(0) { $0 + $1.value }
        return rest > total * 1e-6 ? rest : 0
    }

    public var label: String {
        if let hour = Int(startKey) {
            return GoatDateFormatters.shortHour(Date(timeIntervalSince1970: Double(hour) * 3600), timeZone: .gmt)
        }
        let first = UsageFormatting.formatDayShort(startKey)
        return endKey.map { "\(first) – \(UsageFormatting.formatDayShort($0))" } ?? first
    }
}

/// One provider stacked on the ones before it, as the bottom and the top of each column.
public struct UsageChartBand: Decodable, Identifiable, Sendable, Equatable {
    public var provider: UsageProviderKind
    public var points: [[Double]]
    public var id: UsageProviderKind { provider }
}

struct UsageChartSelection {
    let inspected: UsageChartColumn?

    func opacity(for column: UsageChartColumn) -> Double {
        inspected == nil || inspected?.key == column.key ? 1 : 0.45
    }
}

func usageChartSelection(columns: [UsageChartColumn], selectedKey: String?) -> UsageChartSelection {
    UsageChartSelection(inspected: columns.first { $0.key == selectedKey })
}

public struct UsageHeatmapDay: Decodable, Identifiable, Sendable, Equatable {
    public var date: String
    public var totalTokens: Int
    public var costUsd: Double
    public var sessions: Int
    public var grade: Int
    public var inRange: Bool
    public var id: String { date }
}

public struct UsageHeatmapMonth: Decodable, Identifiable, Sendable, Equatable {
    /// 1 to 12.
    public var month: Int
    public var year: Int
    public var week: Int
    public var id: String { "\(year)-\(month)" }
}

/// Whole weeks from Sunday to Saturday.
public struct UsageHeatmap: Decodable, Sendable, Equatable {
    public var days: [UsageHeatmapDay]
    public var weeks: Int
    public var months: [UsageHeatmapMonth]
    public var activeDays: Int

    func days(in week: Int) -> ArraySlice<UsageHeatmapDay> { days.dropFirst(week * 7).prefix(7) }
}
