import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory owner policy selection")
struct SettingsMemoryOwnerSelectionTests {
    @Test func togglingUnrelatedRequesterPreservesPendingReenrollment() {
        let result = SettingsMemoryOwnerSelection.toggle(active: ["active-requester"], pending: ["pending-requester"], id: "new-requester")
        #expect(result == ["active-requester", "pending-requester", "new-requester"])
    }
    @Test func togglingPendingRequesterRemovesItWithoutDuplicates() {
        let result = SettingsMemoryOwnerSelection.toggle(active: ["active-requester", "active-requester"], pending: ["pending-requester"], id: "pending-requester")
        #expect(result == ["active-requester"])
    }
}
