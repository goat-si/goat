import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Usage pass-6 review round 2. RN picks the shown reset-credit balance from the newest report that carries one
/// (usageLimits.ts:170-218, usageCreditSource.ts:23-34), and advances the limits clock every minute while the
/// Remaining tab is open (UsageLimitsSection.tsx:323, useNowMinuteMs).
@Suite @MainActor
struct UsageCreditsAndClockTests {
    private func environment(_ id: String, _ account: UsageLimitAccount) -> UsageEnvironmentRecord {
        UsageEnvironmentRecord(id: id, label: id, enabled: true, connected: true, limits: [account])
    }

    @Test func aNewerZeroBalanceReplacesAnOlderCredit() throws {
        let now = Date(timeIntervalSince1970: 10_000)
        let older = UsageLimitAccount(id: "a", provider: .codex, name: "A",
                                      resetCredits: UsageResetCredits(availableCount: 2, canManage: true),
                                      checkedAt: now.addingTimeInterval(-60))
        let newer = UsageLimitAccount(id: "a", provider: .codex, name: "A",
                                      resetCredits: UsageResetCredits(availableCount: 0, canManage: true), checkedAt: now)
        let pooled = pooledUsageAccounts([environment("one", older), environment("two", newer)], now: now)
        #expect(try #require(pooled.first).resetCredits?.availableCount == 0)
    }

    @Test func aCreditOnlyALaterEnvironmentReportsIsShown() throws {
        let now = Date(timeIntervalSince1970: 10_000)
        let first = UsageLimitAccount(id: "a", provider: .codex, name: "A", checkedAt: now)
        let later = UsageLimitAccount(id: "a", provider: .codex, name: "A",
                                      resetCredits: UsageResetCredits(availableCount: 1, canManage: true),
                                      checkedAt: now.addingTimeInterval(-30))
        let pooled = pooledUsageAccounts([environment("one", first), environment("two", later)], now: now)
        #expect(try #require(pooled.first).resetCredits?.availableCount == 1)
    }

    @Test func remainingDropsAReadingOnceItGoesStaleWithoutARefresh() {
        final class Clock { var now = Date(timeIntervalSince1970: 10_000) }
        let clock = Clock()
        let reading = UsageLimitAccount(id: "a", provider: .codex, name: "A", windows: [
            .init(id: "week", label: "Week", usedPercent: 20, observedAt: clock.now),
        ], checkedAt: clock.now)
        let model = UsageViewModel(initialSnapshot: UsageSnapshot(environments: [environment("one", reading)]),
                                   clock: { clock.now })
        #expect(model.limitAccounts.first?.windows.count == 1)
        clock.now = clock.now.addingTimeInterval(301)
        #expect(model.limitAccounts.first?.windows.isEmpty == true)
    }
}
