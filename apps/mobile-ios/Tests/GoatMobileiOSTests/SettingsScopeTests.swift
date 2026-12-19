import Testing
@testable import GoatMobileiOSCore

/// Scope menu per SettingsEnvironmentFilterHeader.tsx, settings-environment-filter.tsx:123-130 and
/// settings-environment-filter.logic.ts:7-19 (+ its test "keeps offline environments selected from All").
@Suite("Settings scope menu")
struct SettingsScopeTests {
    private let connected = ["m1", "m2", "m3"]
    private let known = ["m1", "m2", "m3"]

    @Test func startsOnAllEnvironmentsAndAllProjects() {
        let scope = SettingsScopeSelection()
        #expect(scope.environmentSummary(connected: connected) == "All environments")
        #expect(scope.projectLabel(groups: []) == "All projects")
        #expect(scope.menuSymbol == "line.3.horizontal.decrease")
        #expect(SettingsScopeSelection.menuTitle == "Settings scope")
        #expect(SettingsScopeSelection.accessibilityLabel == "Filter settings environments and projects")
        #expect(SettingsScopeSelection.allEnvironmentsActionTitle == "All connected environments")
    }

    @Test func togglingFromAllSelectsEveryOtherEnvironment() {
        var scope = SettingsScopeSelection()
        scope.toggleEnvironment("m2", connected: connected, known: known)
        #expect(scope.selectedIDs == ["m1", "m3"])
        #expect(scope.environmentSummary(connected: connected) == "2 environments")
        #expect(scope.menuSymbol == "line.3.horizontal.decrease.circle.fill")
        scope.toggleEnvironment("m3", connected: connected, known: known)
        #expect(scope.environmentSummary(connected: connected) == "1 environment")
    }

    @Test func selectingTheLastMissingEnvironmentReturnsToAll() {
        var scope = SettingsScopeSelection()
        scope.toggleEnvironment("m2", connected: connected, known: known)
        scope.toggleEnvironment("m2", connected: connected, known: known)
        #expect(scope.selectedIDs == nil)
        #expect(scope.menuSymbol == "line.3.horizontal.decrease")
    }

    @Test func offlineEnvironmentsStaySelectedFromAllAndCannotBeToggled() {
        var scope = SettingsScopeSelection()
        let online = ["studio"]
        let all = ["studio", "mini"]
        scope.toggleEnvironment("mini", connected: online, known: all)
        #expect(scope.selectedIDs == nil, "an offline machine is not in the menu, so it cannot be toggled")
        scope.toggleEnvironment("studio", connected: online, known: all)
        #expect(scope.selectedIDs == ["mini"], "offline machines keep their selection for when they reconnect")
        #expect(scope.environmentSummary(connected: online) == "0 environments")
        scope.toggleEnvironment("studio", connected: online, known: all)
        #expect(scope.selectedIDs == nil)
    }

    @Test func summaryCountsOnlySelectedConnectedEnvironments() {
        var scope = SettingsScopeSelection()
        let online = ["studio", "laptop"]
        let all = ["studio", "laptop", "mini"]
        scope.toggleEnvironment("laptop", connected: online, known: all)
        #expect(scope.selectedIDs == ["studio", "mini"])
        #expect(scope.environmentSummary(connected: online) == "1 environment")
    }

    @Test func unknownEnvironmentIsIgnored() {
        var scope = SettingsScopeSelection()
        scope.toggleEnvironment("ghost", connected: connected, known: known)
        #expect(scope.selectedIDs == nil)
    }

    @Test func projectLabelsIncludingArchivedAndVanished() {
        let groups = [SettingsProjectGroup(key: "a", label: "goat2", archived: false), SettingsProjectGroup(key: "b", label: "old", archived: true)]
        var scope = SettingsScopeSelection()
        #expect(SettingsScopeSelection.projectMenuLabel(groups[1]) == "old · Archived")
        #expect(SettingsScopeSelection.projectMenuLabel(groups[0]) == "goat2")
        scope.selectProject("a")
        #expect(scope.projectLabel(groups: groups) == "goat2")
        #expect(scope.menuSymbol == "line.3.horizontal.decrease.circle.fill")
        scope.selectProject("gone")
        #expect(scope.projectLabel(groups: groups) == "Unavailable project")
    }

    @Test func closingSettingsResetsBothSelections() {
        var scope = SettingsScopeSelection()
        scope.toggleEnvironment("m1", connected: connected, known: known)
        scope.selectProject("a")
        scope.reset()
        #expect(scope == SettingsScopeSelection())
    }

    @Test func scopedMachinesFollowTheSelection() {
        var scope = SettingsScopeSelection()
        #expect(scope.includes("m1"))
        scope.toggleEnvironment("m1", connected: connected, known: known)
        #expect(!scope.includes("m1"))
        #expect(scope.includes("m2"))
    }
}
