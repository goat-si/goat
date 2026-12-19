import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite
struct UsageChartSelectionTests {
    @Test func lineBandsStackEachProviderWithinEachColumn() {
        let columns = [
            UsageChartColumn(key: "a", label: "A", total: 5, segments: [.init(provider: .codex, value: 2), .init(provider: .claude, value: 3)]),
            UsageChartColumn(key: "b", label: "B", total: 4, segments: [.init(provider: .claude, value: 4)]),
        ]
        let bands = usageProviderBands(columns)
        #expect(bands.map(\.provider) == [.codex, .claude])
        #expect(bands[1].points.map(\.bottom) == [2, 0])
        #expect(bands[1].points.map(\.top) == [5, 4])
    }
    @Test func allColumnsAreGroupedFromTheNewestEnd() {
        let columns = (0..<241).map { index in
            UsageChartColumn(key: String(index), label: String(index), total: 1,
                segments: [.init(provider: .codex, value: 1)])
        }
        let grouped = groupUsageChartColumns(columns)
        #expect(grouped.count == 81)
        #expect(grouped.first?.key == "0..0")
        #expect(grouped.last?.key == "238..240")
        #expect(grouped.last?.total == 3)
        #expect(grouped.last?.segments.first?.value == 3)
    }

    @Test func hoursStartAtLocalMidnight() {
        let zone = TimeZone(secondsFromGMT: 9 * 3600)!
        let now = Date(timeIntervalSince1970: 1_797_694_440 + 15 * 3600) // 15:34 local
        let hours = usageDayHours(now: now, timeZone: zone)
        #expect(hours.count == 16)
        #expect(formatUsageHour(hours[0], timeZone: zone) == "12 AM")
        #expect(formatUsageHour(hours[13], timeZone: zone) == "1 PM")
    }

    @Test func anHourStartingNowIsNotYetAColumn() {
        let zone = TimeZone(secondsFromGMT: 9 * 3600)!
        let midnight = Date(timeIntervalSince1970: 1_797_694_440 - 34 * 60)
        #expect(usageDayHours(now: midnight.addingTimeInterval(9 * 3600), timeZone: zone).count == 9)
        #expect(usageDayHours(now: midnight, timeZone: zone).count == 1)
    }
    @Test func selectedColumnDrivesInspectionAndDimmedPeers() {
        let columns = [
            UsageChartColumn(key: "a", label: "First", total: 10, segments: [.init(provider: .codex, value: 10)]),
            UsageChartColumn(key: "b", label: "Second", total: 20, segments: [.init(provider: .claude, value: 20)]),
        ]
        let selection = usageChartSelection(columns: columns, selectedKey: "b")
        #expect(selection.inspected == columns[1])
        #expect(selection.opacity(for: columns[0]) == 0.45)
        #expect(selection.opacity(for: columns[1]) == 1)
        #expect(usageChartSelection(columns: columns, selectedKey: nil).opacity(for: columns[0]) == 1)
    }
    @Test func heatmapLayoutUsesLargeCellsUntilTenWeeks() {
        let short = heatmapLayout(weeks: 10)
        #expect(short.cell == 22)
        #expect(short.gap == 4)
        #expect(short.scrolls == false)
        #expect(short.width == 10 * 26 - 4)
        let long = heatmapLayout(weeks: 11)
        #expect(long.cell == 11)
        #expect(long.gap == 3)
        #expect(long.scrolls == true)
        #expect(long.step == 14)
        #expect(heatmapInitialScrollWeek(weeks: 10) == nil)
        #expect(heatmapInitialScrollWeek(weeks: 11) == 10)
    }

    @Test func heatmapGradesFollowQuartilesOfActiveDays() {
        let grades = heatmapGrades([0, 1, 2, 3, 4])
        #expect(grades == [0, 1, 2, 3, 4])
        #expect(heatmapGrades([0, 0]) == [0, 0])
    }

    @Test func oneHeavyDayDoesNotFlattenTheOthers() {
        // Quartile grades: three equal lighter days sit at the 75th percentile, not the lightest shade.
        #expect(heatmapGrades([10, 10, 10, 10_000]) == [3, 3, 3, 4])
    }

    @Test func formattersMatchTheSharedUsageCopy() {
        #expect(UsageFormatting.formatTokens(999) == "999")
        #expect(UsageFormatting.formatTokens(1_000) == "1K")
        #expect(UsageFormatting.formatTokens(1_500) == "1.50K")
        #expect(UsageFormatting.formatTokens(10_400) == "10.4K")
        #expect(UsageFormatting.formatTokens(100_000) == "100K")
        #expect(UsageFormatting.formatTokens(999_999) == "1M")
        #expect(UsageFormatting.formatUsd(1.2) == "$1.20")
        #expect(UsageFormatting.formatPercent(0) == "0.0%")
        #expect(UsageFormatting.formatPercent(0.5) == "50.0%")
        #expect(UsageFormatting.formatPercent(1) == "100.0%")
        #expect(UsageFormatting.formatPercent(0.00001) == "<0.1%")
        #expect(UsageFormatting.formatPercent(0.9996) == ">99.9%")
        #expect(UsageFormatting.formatCount(1200) == "1,200")
        #expect(UsageFormatting.formatDayShort("2026-12-19") == "Dec 19")
        #expect(UsageFormatting.formatDayLong("2026-12-19") == "Sat, Dec 19, 2026")
        #expect(UsageFormatting.formatDuration(90 * 60_000) == "1h 30m")
        #expect(UsageFormatting.formatDuration(2 * 86_400_000 + 3 * 3_600_000) == "2d 3h")
        #expect(UsageFormatting.formatDuration(5 * 60_000) == "5m")
    }
}
