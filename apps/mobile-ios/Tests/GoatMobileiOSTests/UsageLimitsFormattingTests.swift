import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite
struct UsageLimitsFormattingTests {
    @Test func evenPaceRequiresAValidResetAndDuration() {
        let now = Date(timeIntervalSince1970: 1_000)
        let window = UsageLimitWindow(id: "week", label: "Weekly", usedPercent: 30,
                                      resetsAt: now.addingTimeInterval(240), windowDurationMins: 10)
        #expect(window.evenPaceRemaining(now: now) == 40)
        #expect(window.evenPaceRemaining(now: now.addingTimeInterval(500)) == 0)
        #expect(window.evenPaceRemaining(now: now.addingTimeInterval(-500)) == 100)
        #expect(UsageLimitWindow(id: "x", label: "X", usedPercent: 0).evenPaceRemaining(now: now) == nil)
        #expect(UsageLimitWindow(id: "x", label: "X", usedPercent: 0, resetsAt: now,
                                 windowDurationMins: 0).evenPaceRemaining(now: now) == nil)
    }
    @Test func remainingPercentAndQuotaCopy() {
        #expect(UsageFormatting.percentLeft(usedPercent: 37) == 63)
        #expect(UsageFormatting.percentLeft(usedPercent: -4) == 100)
        #expect(UsageFormatting.percentLeft(usedPercent: 140) == 0)
        #expect(UsageFormatting.percentLeftLabel(63) == "63% left")
        #expect(UsageFormatting.quotaResetSuffix(delayMs: 0) == "↻ 0m")
        #expect(UsageFormatting.quotaResetSuffix(delayMs: 30_000) == "↻ <1m")
        #expect(UsageFormatting.quotaResetSuffix(delayMs: 90 * 60_000) == "↻ 1h 30m")
        #expect(UsageFormatting.quotaResetSuffix(delayMs: .nan) == nil)
    }

    @Test func resetCreditOutcomesUseTheReactNativeSentences() {
        #expect(UsageFormatting.resetCreditOutcome(.reset) == "Reset applied. Your windows have cleared.")
        #expect(UsageFormatting.resetCreditOutcome(.nothingToReset) == "Nothing to reset right now.")
        #expect(UsageFormatting.resetCreditOutcome(.noCredit) == "No reset credit left.")
        #expect(UsageFormatting.resetCreditOutcome(.alreadyRedeemed) == "That credit was already redeemed.")
    }

    @Test func maskedAccountKeepsTheFirstCharacter() {
        #expect(UsageFormatting.maskedAccount("ada@example.com") == "a•••@example.com")
        #expect(UsageFormatting.maskedAccount("not-an-email") == "••••••@••••••")
    }

    @Test func blockedRowSaysWhenItFrees() {
        #expect(UsageFormatting.freesIn(releaseAt: nil) == "Release time unknown")
        #expect(UsageFormatting.freesIn(durationMs: 2 * 3_600_000) == "Frees in 2h 0m")
        #expect(UsageFormatting.freesIn(releaseAt: Date().addingTimeInterval(2 * 3_600 + 30)) == "Frees in 2h 0m")
    }

    @Test func resetCreditChoiceCopy() {
        let choice = UsageResetCreditChoice.banked(count: 2, expiresIn: "3d 0h")
        #expect(choice.summary == "2 reset credits banked · next expires in 3d 0h")
        #expect(choice.actionLabel == "Use reset")
        #expect(choice.confirmTitle == "Use a reset credit?")
        #expect(choice.confirmDescription == "This redeems one credit on your account and clears the current rate-limit windows. It cannot be undone.")
        let none = UsageResetCreditChoice.banked(count: 0, expiresIn: nil)
        #expect(none.summary == "No reset credits banked")
    }
}
