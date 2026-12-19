import Foundation
import Testing
@testable import GoatMobileiOSCore

/// RN refetches usage for the selected range window (UsageRouteScreen.tsx:133-136, 373) and the 1D axis runs from
/// local midnight to the current hour (ledger/usageRange.ts:27-35, packages/shared/src/usageFormat.ts:159-167).
private actor RecordingUsageService: UsageServiceProtocol {
    private(set) var windows: [UsageWindow] = []

    func loadUsage(window: UsageWindow) async throws -> UsageSnapshot {
        windows.append(window)
        return UsageSnapshot(environments: [
            UsageEnvironmentRecord(id: window.sinceDay, label: window.sinceDay, enabled: true, connected: true),
        ])
    }

    func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome { .reset }
}

@MainActor
private final class UsageTestClock {
    var now: Date
    init(_ now: Date) { self.now = now }
}

@MainActor
@Suite("Usage range windows")
struct UsageRangeReloadTests {
    private let zone = TimeZone(identifier: "Asia/Seoul")!
    private var now: Date { ISO8601DateFormatter().date(from: "2026-12-19T00:30:00Z")! } // 09:30 in Seoul

    @Test func changingTheRangeReloadsForThatWindow() async {
        let service = RecordingUsageService()
        let model = UsageViewModel(service: service, now: now, timeZone: zone)
        await model.loadIfNeeded()
        await model.selectRange(.thirtyDays)?.value
        let windows = await service.windows
        #expect(windows.map(\.sinceDay) == [usageRangeWindow(.sevenDays, now: now, timeZone: zone).sinceDay,
                                            usageRangeWindow(.thirtyDays, now: now, timeZone: zone).sinceDay])
        #expect(model.snapshot.environments.first?.id == usageRangeWindow(.thirtyDays, now: now, timeZone: zone).sinceDay)
    }

    @Test func aRangeChangeOrRefreshAfterMidnightAsksForTheNewDay() async {
        let service = RecordingUsageService()
        let clock = UsageTestClock(now)
        let model = UsageViewModel(service: service, timeZone: zone, clock: { clock.now })
        clock.now = clock.now.addingTimeInterval(24 * 3600)
        await model.selectRange(.oneDay)?.value
        await model.refresh()
        let windows = await service.windows
        let tomorrow = usageRangeWindow(.oneDay, now: clock.now, timeZone: zone).sinceDay
        #expect(windows.map(\.sinceDay) == [tomorrow, tomorrow])
        #expect(tomorrow != usageRangeWindow(.oneDay, now: now, timeZone: zone).sinceDay)
    }

    @Test func oneDayHoursRunFromLocalMidnightToTheCurrentHour() {
        let hours = usageDayHours(now: now, timeZone: zone)
        #expect(hours.count == 10)
        #expect(hours.map { formatUsageHour($0, timeZone: zone) }.first == "12 AM")
        #expect(hours.map { formatUsageHour($0, timeZone: zone) }.last == "9 AM")
    }

    @Test func oneDayHoursSkipTheMissingSpringForwardHour() {
        let pacific = TimeZone(identifier: "America/Los_Angeles")!
        let morning = ISO8601DateFormatter().date(from: "2026-03-08T13:30:00Z")! // 06:30 PDT, after 2:00 was skipped
        let labels = usageDayHours(now: morning, timeZone: pacific).map { formatUsageHour($0, timeZone: pacific) }
        #expect(labels == ["12 AM", "1 AM", "3 AM", "4 AM", "5 AM", "6 AM"])
    }
}
