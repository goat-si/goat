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

/// `packages/usage-model/src/ledgerTimeline.ts:144-163`.
public func heatmapGrades(_ values: [Double]) -> [Int] {
    let active = values.filter { $0 > 0 }.sorted()
    let count = active.count
    return values.map { value in
        guard value > 0, count > 0 else { return 0 }
        var low = 0
        var high = count
        while low < high {
            let mid = (low + high) >> 1
            if (active[mid]) <= value {
                low = mid + 1
            } else {
                high = mid
            }
        }
        let share = Double(low) / Double(count)
        if share <= 0.25 { return 1 }
        if share <= 0.5 { return 2 }
        if share <= 0.75 { return 3 }
        return 4
    }
}

public struct UsageChartSegment: Identifiable, Sendable, Equatable {
    public var provider: UsageProviderKind
    public var value: Double
    public var id: String { provider.rawValue }
}

public struct UsageChartColumn: Identifiable, Sendable, Equatable {
    public var key: String
    public var label: String
    public var total: Double
    public var segments: [UsageChartSegment]
    public var id: String { key }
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

func groupUsageChartColumns(_ columns: [UsageChartColumn], maxColumns: Int = 120) -> [UsageChartColumn] {
    guard maxColumns > 0, columns.count > maxColumns else { return columns }
    let size = (columns.count + maxColumns - 1) / maxColumns
    var result: [UsageChartColumn] = []
    var end = columns.count
    while end > 0 {
        let start = max(0, end - size)
        let slice = columns[start..<end]
        var values: [UsageProviderKind: Double] = [:]
        for column in slice {
            for segment in column.segments { values[segment.provider, default: 0] += segment.value }
        }
        let first = columns[start]
        let last = columns[end - 1]
        result.append(UsageChartColumn(
            key: "\(first.key)..\(last.key)", label: "\(first.label) – \(last.label)",
            total: slice.reduce(0) { $0 + $1.total },
            segments: UsageProviderKind.displayOrder.compactMap { provider in
                guard let value = values[provider] else { return nil }
                return UsageChartSegment(provider: provider, value: value)
            }
        ))
        end = start
    }
    return result.reversed()
}

/// Hour starts from local midnight up to the window end, as RN enumerateHourStarts (usageFormat.ts:159-167) over
/// the 1D window, whose end is now floored to the minute and at least midnight plus one minute (usageRange.ts:27-35).
/// Absolute hour steps keep DST days right: a skipped hour never appears and a repeated one appears twice.
func usageDayHours(now: Date, timeZone: TimeZone) -> [Date] {
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = timeZone
    let midnight = calendar.startOfDay(for: now)
    let flooredNow = Date(timeIntervalSince1970: (now.timeIntervalSince1970 / 60).rounded(.down) * 60)
    let end = max(flooredNow, midnight.addingTimeInterval(60))
    var hour = midnight
    var hours: [Date] = []
    while hour < end {
        hours.append(hour)
        hour = hour.addingTimeInterval(3600)
    }
    return hours
}

func formatUsageHour(_ date: Date, timeZone: TimeZone) -> String {
    let formatter = DateFormatter()
    formatter.locale = Locale(identifier: "en_US_POSIX")
    formatter.timeZone = timeZone
    formatter.dateFormat = "h a"
    return formatter.string(from: date)
}

/// `usageChartData.ts:15-34` plus `formatChartColumn`.
public func buildChartColumns(
    keys: [String],
    buckets: [UsageBucket],
    metric: UsageChartMetric
) -> [UsageChartColumn] {
    let byKey = Dictionary(uniqueKeysWithValues: buckets.map { ($0.key, $0) })
    return keys.map { key in
        let bucket = byKey[key]
        let segments = UsageProviderKind.displayOrder.compactMap { provider -> UsageChartSegment? in
            let amount = bucket?.byProvider.first { $0.provider == provider }
            let value = amount.map { metric == .cost ? $0.costUsd : Double($0.totalTokens) } ?? 0
            guard value > 0 else { return nil }
            return UsageChartSegment(provider: provider, value: value)
        }
        let total = segments.reduce(0) { $0 + $1.value }
        return UsageChartColumn(key: key, label: formatChartColumn(key), total: total, segments: segments)
    }
}

/// `usageChartData.ts:158-162`.
public func formatChartColumn(_ key: String) -> String {
    // Grouped keys are "first..last". A single day has no "..".
    if let range = key.range(of: "..") {
        let first = String(key[..<range.lowerBound])
        let last = String(key[range.upperBound...])
        guard !first.isEmpty else { return "" }
        return "\(UsageFormatting.formatDayShort(first)) – \(UsageFormatting.formatDayShort(last))"
    }
    if key.isEmpty { return "" }
    if key.contains("T") { return String(key.prefix(13)).suffix(2) + ":00" }
    return UsageFormatting.formatDayShort(key)
}

/// `usageChartData.ts:145-155`.
public func hourlyCoversDays(hourly: [UsageBucket], daily: [UsageBucket]) -> Bool {
    if hourly.isEmpty { return false }
    let hourTokens = hourly.reduce(0) { $0 + $1.totalTokens }
    let hourCost = hourly.reduce(0.0) { $0 + $1.costUsd }
    let dayTokens = daily.reduce(0) { $0 + $1.totalTokens }
    let dayCost = daily.reduce(0.0) { $0 + $1.costUsd }
    return hourTokens >= dayTokens && hourCost + 1e-9 >= dayCost
}

public struct UsageHeatmapDay: Identifiable, Sendable, Equatable {
    public var date: String
    public var totalTokens: Int
    public var costUsd: Double
    public var sessions: Int
    public var grade: Int
    public var inRange: Bool
    public var week: Int
    public var weekday: Int
    public var id: String { date }
}

public struct UsageHeatmapMonth: Identifiable, Sendable, Equatable {
    public var month: Int
    public var year: Int
    public var week: Int
    public var id: String { "\(year)-\(month)-\(week)" }
}

public struct UsageHeatmap: Sendable, Equatable {
    public var days: [UsageHeatmapDay]
    public var weeks: Int
    public var months: [UsageHeatmapMonth]
    public var activeDays: Int
    public var totalTokens: Int
    public var costUsd: Double
}

public let heatmapMinAllWeeks = 53
public let heatmapMaxWeeks = 106
private let heatmapDayMs: Double = 86_400_000

/// `ledgerTimeline.ts:168-249`, fed by per-day totals the way `buildDayTotalsHeatmap` does.
public func buildUsageHeatmap(
    range: UsageRange,
    metric: UsageChartMetric,
    daily: [UsageBucket],
    now: Date,
    timeZone: TimeZone
) -> UsageHeatmap? {
    guard range == .thirtyDays || range == .all else { return nil }
    var totals: [Double: UsageBucket] = [:]
    for bucket in daily {
        guard let ms = parseDayMs(bucket.key) else { continue }
        var entry = totals[ms] ?? UsageBucket(key: bucket.key, totalTokens: 0, costUsd: 0, sessions: 0, byProvider: [])
        entry.totalTokens += max(0, bucket.totalTokens)
        entry.costUsd += max(0, bucket.costUsd)
        entry.sessions += max(0, bucket.sessions)
        totals[ms] = entry
    }
    let observed = totals.keys.sorted()
    let todayMs = parseDayMs(usageDayKey(now, timeZone: timeZone)) ?? 0
    let endMs = max(observed.last ?? todayMs, todayMs)
    let startMs: Double
    if range == .thirtyDays {
        startMs = endMs - 29 * heatmapDayMs
    } else {
        let first = observed.first ?? endMs
        let minStart = endMs - Double(heatmapMinAllWeeks * 7 - 1) * heatmapDayMs
        let maxStart = endMs - Double(heatmapMaxWeeks * 7 - 7) * heatmapDayMs
        startMs = max(min(first, minStart), maxStart)
    }
    let gridStart = startMs - Double(utcWeekday(startMs)) * heatmapDayMs
    let gridEnd = endMs + Double(6 - utcWeekday(endMs)) * heatmapDayMs
    let gridDays = Int(((gridEnd - gridStart) / heatmapDayMs).rounded()) + 1
    var inRangeValues: [Double] = []
    var cursor = startMs
    while cursor <= endMs + 0.5 {
        let entry = totals[cursor]
        let value = entry == nil ? 0 : (metric == .cost ? entry!.costUsd : Double(entry!.totalTokens))
        inRangeValues.append(value)
        cursor += heatmapDayMs
    }
    let grades = heatmapGrades(inRangeValues)
    var days: [UsageHeatmapDay] = []
    var activeDays = 0
    var totalTokens = 0
    var costUsd = 0.0
    for offset in 0..<gridDays {
        let ms = gridStart + Double(offset) * heatmapDayMs
        let inRange = ms >= startMs - 0.5 && ms <= endMs + 0.5
        let entry = inRange ? totals[ms] : nil
        let gradeIndex = Int(((ms - startMs) / heatmapDayMs).rounded())
        let grade = inRange && grades.indices.contains(gradeIndex) ? grades[gradeIndex] : 0
        if let entry, entry.totalTokens > 0 || entry.costUsd > 0 {
            activeDays += 1
            totalTokens += entry.totalTokens
            costUsd += entry.costUsd
        }
        days.append(UsageHeatmapDay(
            date: dayKeyMs(ms),
            totalTokens: entry?.totalTokens ?? 0,
            costUsd: entry?.costUsd ?? 0,
            sessions: entry?.sessions ?? 0,
            grade: grade,
            inRange: inRange,
            week: offset / 7,
            weekday: offset % 7
        ))
    }
    var months: [UsageHeatmapMonth] = []
    cursor = startMs
    while cursor <= endMs + 0.5 {
        let date = Date(timeIntervalSince1970: cursor / 1000)
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = TimeZone(secondsFromGMT: 0) ?? .gmt
        let parts = utc.dateComponents([.year, .month, .day], from: date)
        let isFirst = abs(cursor - startMs) < 0.5 || parts.day == 1
        if isFirst {
            let marker = UsageHeatmapMonth(
                month: (parts.month ?? 1) - 1,
                year: parts.year ?? 0,
                week: Int(((cursor - gridStart) / heatmapDayMs / 7).rounded(.down))
            )
            if let previous = months.last, marker.week - previous.week < 3 {
                if months.count == 1 && previous.week == 0 {
                    months[0] = marker
                }
            } else {
                months.append(marker)
            }
        }
        cursor += heatmapDayMs
    }
    return UsageHeatmap(
        days: days,
        weeks: Int((Double(gridDays) / 7).rounded(.up)),
        months: months,
        activeDays: activeDays,
        totalTokens: totalTokens,
        costUsd: costUsd
    )
}

private func parseDayMs(_ day: String) -> Double? {
    let parts = day.split(separator: "-").compactMap { Int($0) }
    guard parts.count == 3 else { return nil }
    var utc = Calendar(identifier: .gregorian)
    utc.timeZone = TimeZone(secondsFromGMT: 0) ?? .gmt
    guard let date = utc.date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2])) else { return nil }
    let check = utc.dateComponents([.year, .month, .day], from: date)
    guard check.year == parts[0], check.month == parts[1], check.day == parts[2] else { return nil }
    return date.timeIntervalSince1970 * 1000
}

private func dayKeyMs(_ ms: Double) -> String {
    usageDayKey(Date(timeIntervalSince1970: ms / 1000), timeZone: TimeZone(secondsFromGMT: 0) ?? .gmt)
}

private func utcWeekday(_ ms: Double) -> Int {
    var utc = Calendar(identifier: .gregorian)
    utc.timeZone = TimeZone(secondsFromGMT: 0) ?? .gmt
    let weekday = utc.component(.weekday, from: Date(timeIntervalSince1970: ms / 1000))
    return (weekday + 6) % 7 == 0 && weekday == 1 ? 0 : weekday - 1
}

/// Days from `sinceDay` through `untilDay`, inclusive. `usageFormat.ts` `enumerateDays`.
public func enumerateUsageDays(sinceDay: String, untilDay: String) -> [String] {
    // `!(end < start)`, not `end >= start`: see the Date note in ThreadsViewModel+Actions.swift (snooze).
    guard let start = parseUsageDay(sinceDay), let end = parseUsageDay(untilDay), !(end < start) else { return [] }
    var utc = Calendar(identifier: .gregorian)
    utc.timeZone = TimeZone(secondsFromGMT: 0) ?? .gmt
    var days: [String] = []
    var cursor = start
    while !(end < cursor) {
        days.append(usageDayKey(cursor, timeZone: utc.timeZone))
        guard let next = utc.date(byAdding: .day, value: 1, to: cursor) else { break }
        cursor = next
        if days.count > 20_000 { break }
    }
    return days
}

/// `usageChartData.ts:88-99`. All drops leading idle days but keeps at least 30 columns.
public func trimLeadingIdleDays(_ days: [String], daily: [UsageBucket], trim: Bool) -> [String] {
    guard trim else { return days }
    let active = Set(daily.filter { $0.totalTokens > 0 || $0.costUsd > 0 }.map(\.key))
    let first = days.firstIndex { active.contains($0) } ?? -1
    let latestStart = max(0, days.count - 30)
    let start = first < 0 ? latestStart : min(first, latestStart)
    return Array(days.dropFirst(start))
}

private func parseUsageDay(_ day: String) -> Date? {
    let parts = day.split(separator: "-").compactMap { Int($0) }
    guard parts.count == 3 else { return nil }
    var utc = Calendar(identifier: .gregorian)
    utc.timeZone = TimeZone(secondsFromGMT: 0) ?? .gmt
    return utc.date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2]))
}
