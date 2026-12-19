import Testing
@testable import GoatMobileiOSCore

@Suite struct UsageResetCreditVisibilityTests {
    @Test func actionRequiresCreditsAndIsDisabledWithoutPermissionOrWhileBusy() {
        let empty = UsageResetCredits(availableCount: 0, canManage: true)
        let denied = UsageResetCredits(availableCount: 1, canManage: false)
        let available = UsageResetCredits(availableCount: 2, canManage: true)
        #expect(!empty.showsAction)
        #expect(denied.showsAction)
        #expect(denied.actionDisabled(busy: false))
        #expect(available.showsAction)
        #expect(!available.actionDisabled(busy: false))
        #expect(available.actionDisabled(busy: true))
    }
}
