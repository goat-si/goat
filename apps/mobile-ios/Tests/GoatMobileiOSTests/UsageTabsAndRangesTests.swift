import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite
struct UsageTabsAndRangesTests {
    private func env(_ enabled: Bool, _ connected: Bool, _ hubEnabled: Bool = false) -> FleetTabEnvironment {
        FleetTabEnvironment(enabled: enabled, connected: connected, hubEnabled: hubEnabled)
    }

    @Test func fleetTabShowsOnlyWhenMoreThanOneServerIsReachedOrAHubIsConnected() {
        #expect(showsFleetTab([env(true, true)]) == false)
        #expect(showsFleetTab([env(true, true), env(true, false)]) == true)
        #expect(showsFleetTab([env(true, true), env(true, true), env(true, true)]) == true)
        #expect(showsFleetTab([env(true, true), env(false, false)]) == false)
        #expect(showsFleetTab([env(true, true, true)]) == true)
        #expect(showsFleetTab([env(true, false, true)]) == false)
    }

    @Test func tabOptionsPutFleetFirstAndKeepRemainingBeforeTokens() {
        #expect(usageTabOptions(fleetVisible: true).map(\.value) == [.fleet, .limits, .usage])
        #expect(usageTabOptions(fleetVisible: true).map(\.label) == ["Fleet", "Remaining", "Tokens & cost"])
        #expect(usageTabOptions(fleetVisible: false).map(\.value) == [.limits, .usage])
        #expect(usageTabOptions(fleetVisible: false).map(\.label) == ["Remaining", "Tokens & cost"])
    }

    @Test func resolveUsageTabFollowsTheLinkThenTheFleetFallback() {
        #expect(resolveUsageTab(choice: nil, param: nil, fleetVisible: true) == .fleet)
        #expect(resolveUsageTab(choice: nil, param: nil, fleetVisible: false) == .limits)
        #expect(resolveUsageTab(choice: nil, param: "usage", fleetVisible: true) == .usage)
        #expect(resolveUsageTab(choice: nil, param: "limits", fleetVisible: true) == .limits)
        #expect(resolveUsageTab(choice: nil, param: "fleet", fleetVisible: true) == .fleet)
        #expect(resolveUsageTab(choice: nil, param: "usage", fleetVisible: false) == .usage)
        #expect(resolveUsageTab(choice: nil, param: "limits", fleetVisible: false) == .limits)
        #expect(resolveUsageTab(choice: nil, param: "fleet", fleetVisible: false) == .limits)
        #expect(resolveUsageTab(choice: nil, param: "unknown", fleetVisible: true) == .fleet)
        #expect(resolveUsageTab(choice: nil, param: "unknown", fleetVisible: false) == .limits)
        #expect(resolveUsageTab(choice: .usage, param: "fleet", fleetVisible: true) == .usage)
        #expect(resolveUsageTab(choice: .fleet, param: nil, fleetVisible: false) == .limits)
        #expect(resolveUsageTab(choice: .fleet, param: nil, fleetVisible: true) == .fleet)
    }

    @Test func rangeLabelsMatchTheReactNativeControl() {
        #expect(UsageRange.oneDay.shortLabel == "1D")
        #expect(UsageRange.sevenDays.shortLabel == "7D")
        #expect(UsageRange.thirtyDays.shortLabel == "30D")
        #expect(UsageRange.all.shortLabel == "All")
        #expect(UsageRange.oneDay.accessibilityLabel == "Today, by hour")
        #expect(UsageRange.sevenDays.accessibilityLabel == "Past 7 days")
        #expect(UsageRange.thirtyDays.accessibilityLabel == "Past 30 days")
        #expect(UsageRange.all.accessibilityLabel == "All time")
    }

    @Test func rangeWindowsMatchMakeWindowForAFixedInstant() {
        let zone = TimeZone(secondsFromGMT: 0)!
        let now = Date(timeIntervalSince1970: 1_797_694_440) // 2026-12-19 15:34:00 UTC
        let week = usageRangeWindow(.sevenDays, now: now, timeZone: zone)
        #expect(week.sinceDay == "2026-12-13")
        #expect(week.untilDay == "2026-12-19")
        #expect(week.resolution == "day")
        #expect(week.sinceTime == nil)

        let month = usageRangeWindow(.thirtyDays, now: now, timeZone: zone)
        #expect(month.sinceDay == "2026-11-20")
        #expect(month.untilDay == "2026-12-19")

        let all = usageRangeWindow(.all, now: now, timeZone: zone)
        #expect(all.sinceDay == "2000-01-01")
        #expect(all.untilDay == "2026-12-19")
        #expect(all.resolution == "day")

        let day = usageRangeWindow(.oneDay, now: now, timeZone: zone)
        #expect(day.sinceDay == "2026-12-19")
        #expect(day.untilDay == "2026-12-19")
        #expect(day.resolution == "hour")
        #expect(day.sinceTime == "2026-12-19T00:00:00.000Z")
        #expect(day.untilTime == "2026-12-19T15:34:00.000Z")

        let seoul = TimeZone(identifier: "Asia/Seoul")!
        let seoulWeek = usageRangeWindow(.sevenDays, now: now, timeZone: seoul)
        #expect(seoulWeek.untilDay == "2026-12-20")
        #expect(seoulWeek.sinceDay == "2026-12-14")

        let justAfterMidnight = Date(timeIntervalSince1970: 1_797_638_430) // 2026-12-19 00:00:30 UTC
        let early = usageRangeWindow(.oneDay, now: justAfterMidnight, timeZone: zone)
        #expect(early.sinceTime == "2026-12-19T00:00:00.000Z")
        #expect(early.untilTime == "2026-12-19T00:01:00.000Z")
    }

    @Test func heatmapIsOfferedOnlyForLongRanges() {
        #expect(heatmapRangeOf(.oneDay) == nil)
        #expect(heatmapRangeOf(.sevenDays) == nil)
        #expect(heatmapRangeOf(.thirtyDays) == .thirtyDays)
        #expect(heatmapRangeOf(.all) == .all)
        #expect(chartKindOptions(for: .oneDay) == [.line, .bar])
        #expect(chartKindOptions(for: .sevenDays) == [.line, .bar])
        #expect(chartKindOptions(for: .thirtyDays) == [.heatmap, .line, .bar])
        #expect(chartKindOptions(for: .all) == [.heatmap, .line, .bar])
    }

    @Test func environmentToggleReturnsToAllWhenEveryCurrentEnvironmentIsSelected() {
        let environments = ["a", "b", "c"]
        let excluded = toggleUsageEnvironment(selected: nil, environments: environments, toggledId: "b")
        #expect(excluded == Set(["a", "c"]))
        #expect(toggleUsageEnvironment(selected: excluded, environments: environments, toggledId: "b") == nil)
        #expect(toggleUsageEnvironment(selected: Set(["a", "removed"]), environments: environments, toggledId: "b") == Set(["a", "b"]))
        #expect(toggleUsageEnvironment(selected: Set(["a", "c", "removed"]), environments: environments, toggledId: "b") == nil)
        let expanded = environments + ["removed"]
        #expect(toggleUsageEnvironment(selected: nil, environments: expanded, toggledId: "a") == Set(["b", "c", "removed"]))
        #expect(toggleUsageEnvironment(selected: Set(["a", "b", "c"]), environments: expanded, toggledId: "a") == Set(["b", "c"]))
    }
}
