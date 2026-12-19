import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite @MainActor
struct UsageFreshnessTests {
    @Test func dropsStaleAndPassedResetButKeepsExhausted() throws {
        let now = Date(timeIntervalSince1970: 10_000)
        let old = now.addingTimeInterval(-301)
        let account = UsageLimitAccount(id: "a", provider: .codex, name: "A", status: .ready, windows: [
            .init(id: "stale", label: "Stale", usedPercent: 20),
            .init(id: "exhausted", label: "Exhausted", usedPercent: 100),
            .init(id: "explicit", label: "Explicit", usedPercent: 20, exhausted: true),
            .init(id: "not-exhausted", label: "Not exhausted", usedPercent: 100, exhausted: false),
            .init(id: "reset", label: "Reset", usedPercent: 100, resetsAt: now),
            .init(id: "fresh", label: "Fresh", usedPercent: 20, observedAt: now),
        ], checkedAt: old)
        let result = pooledUsageAccounts([.init(id: "e", label: "E", enabled: true, connected: true, limits: [account])], now: now)
        #expect(try #require(result.first).windows.map(\.id) == ["exhausted", "explicit", "fresh"])
        #expect(result.first?.status == .blocked)
    }

    @Test func newestDuplicateWinsAcrossEnvironments() throws {
        let now = Date(timeIntervalSince1970: 10_000)
        let older = UsageLimitAccount(id: "a", provider: .codex, name: "Older", windows: [
            .init(id: "week", label: "Week", usedPercent: 10),
        ], checkedAt: now.addingTimeInterval(-60))
        let newer = UsageLimitAccount(id: "a", provider: .codex, name: "Newer", windows: [
            .init(id: "week", label: "Week", usedPercent: 70),
        ], checkedAt: now)
        let result = pooledUsageAccounts([
            .init(id: "one", label: "One", enabled: true, connected: true, limits: [older]),
            .init(id: "two", label: "Two", enabled: true, connected: true, limits: [newer]),
        ], now: now)
        #expect(result.count == 1)
        #expect(try #require(result.first).windows.first?.usedPercent == 70)
    }

    @Test func accountPageDoesNotResolveExpiredWindow() {
        let now = Date()
        let account = UsageLimitAccount(id: "a", provider: .codex, name: "A", windows: [
            .init(id: "week", label: "Week", usedPercent: 20, kind: "rolling", observedAt: now.addingTimeInterval(-301)),
        ], checkedAt: now)
        let model = UsageAccountViewModel(request: .init(.settingsUsageAccount, params: [
            "accountKey": "a", "windowId": "week", "windowKind": "rolling",
        ]), initialSnapshot: .init(environments: [.init(id: "e", label: "E", enabled: true, connected: true, limits: [account])]))
        #expect(model.account?.windows.isEmpty == true)
        #expect(model.window == nil)
    }

    @Test func freshnessBoundaryAndWindowObservationOverrideAccountTime() {
        let now = Date(timeIntervalSince1970: 10_000)
        let account = UsageLimitAccount(id: "a", provider: .codex, name: "A", status: .blocked, windows: [
            .init(id: "boundary", label: "Boundary", usedPercent: 10, observedAt: now.addingTimeInterval(-300)),
            .init(id: "old", label: "Old", usedPercent: 10, observedAt: now.addingTimeInterval(-301)),
        ], checkedAt: now)
        let result = freshUsageAccount(account, now: now)
        #expect(result.windows.map(\.id) == ["boundary"])
        #expect(result.status == .ready)
        #expect(result.releaseAt == nil)
    }
}
