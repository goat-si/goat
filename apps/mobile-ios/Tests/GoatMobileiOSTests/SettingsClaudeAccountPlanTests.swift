import Testing
@testable import GoatMobileiOSCore

/// Add-account validation and IDs (claude-account-plan.ts:13-38, origin/goat2).
@Suite("Claude account planning")
struct SettingsClaudeAccountPlanTests {
    @Test func requiresNameAndDirectory() {
        #expect(SettingsClaudeAccountPlan.create(name: " ", directory: "/work", existingIDs: []) == .failure(.nameRequired))
        #expect(SettingsClaudeAccountPlan.create(name: "Work", directory: " ", existingIDs: []) == .failure(.directoryRequired))
    }
    @Test func createsUniqueIDAndTrimsInput() {
        #expect(SettingsClaudeAccountPlan.create(name: " Work ", directory: " /home/work ", existingIDs: ["claudeAgent_work"]) == .success(instanceID: "claudeAgent_work_2", name: "Work", directory: "/home/work"))
    }
    @Test func defaultAccountCannotBeRemoved() {
        #expect(!SettingsClaudeAccountPlan.canRemove(instanceID: "claudeAgent"))
        #expect(SettingsClaudeAccountPlan.canRemove(instanceID: "claudeAgent_work"))
    }
}
