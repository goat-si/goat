import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Parity pass 9. RN keeps the redeem source (manage rights) from the report that can redeem and the count from
/// the newest balance (usageLimits.ts:170-196, usageCreditSource.ts:8-34); the newest dated report's plan and
/// zero spend cap win (usageLimits.ts:197-204, 249, 254-257).
@Suite @MainActor
struct UsagePoolingPassNineTests {
    private func environment(_ id: String, _ account: UsageLimitAccount) -> UsageEnvironmentRecord {
        UsageEnvironmentRecord(id: id, label: id, enabled: true, connected: true, limits: [account])
    }

    @Test func aNewerBalanceKeepsManageRightsFromTheReportThatCanRedeem() throws {
        let now = Date(timeIntervalSince1970: 10_000)
        let managed = UsageLimitAccount(id: "a", provider: .codex, name: "A",
                                        resetCredits: UsageResetCredits(availableCount: 2, canManage: true),
                                        checkedAt: now.addingTimeInterval(-60))
        let newer = UsageLimitAccount(id: "a", provider: .codex, name: "A",
                                      resetCredits: UsageResetCredits(availableCount: 1, expiresIn: "1d", canManage: false),
                                      checkedAt: now)
        let credits = try #require(pooledUsageAccounts([environment("one", managed), environment("two", newer)], now: now).first?.resetCredits)
        #expect(credits.availableCount == 1)
        #expect(credits.expiresIn == "1d")
        #expect(credits.canManage)
    }

    @Test func theNewestReportsPlanAndSpendCapWin() throws {
        let now = Date(timeIntervalSince1970: 10_000)
        let older = UsageLimitAccount(id: "a", provider: .codex, name: "A", plan: "Plus",
                                      zeroSpendCap: false, checkedAt: now.addingTimeInterval(-60))
        let newer = UsageLimitAccount(id: "a", provider: .codex, name: "A", plan: "Pro", zeroSpendCap: true, checkedAt: now)
        let pooled = try #require(pooledUsageAccounts([environment("one", older), environment("two", newer)], now: now).first)
        #expect(pooled.plan == "Pro")
        #expect(pooled.zeroSpendCap == true)
    }

    @Test func aNewerReportWithoutAPlanKeepsTheKnownPlan() throws {
        let now = Date(timeIntervalSince1970: 10_000)
        let older = UsageLimitAccount(id: "a", provider: .codex, name: "A", plan: "Plus", checkedAt: now.addingTimeInterval(-60))
        let newer = UsageLimitAccount(id: "a", provider: .codex, name: "A", checkedAt: now)
        let pooled = try #require(pooledUsageAccounts([environment("one", older), environment("two", newer)], now: now).first)
        #expect(pooled.plan == "Plus")
        // An empty plan names nothing (usageLimits.ts:197-203).
        let blank = UsageLimitAccount(id: "a", provider: .codex, name: "A", plan: "", checkedAt: now.addingTimeInterval(30))
        let kept = try #require(pooledUsageAccounts([environment("one", older), environment("two", blank)], now: now).first)
        #expect(kept.plan == "Plus")
    }
}
