import Testing
@testable import GoatMobileiOSCore

/// Home routing preconditions (CodexHomeRouteStatus.tsx:120-150, origin/goat2).
@Suite("Provider Home route preconditions")
struct SettingsProviderHomeRouteTests {
    @Test func refusesWhenHostCannotEnforcePreconditions() {
        let opened: [String: SettingsProviderJSONValue] = ["modelRoute": .string("default")]
        #expect(SettingsProviderHomeRoutePlan.canConfirm(opened: opened, latest: opened, supportsPreconditions: false) == .updateRequired)
    }
    @Test func refusesWhenRouteChangedWhileConfirmationWasOpen() {
        let opened: [String: SettingsProviderJSONValue] = ["modelRoute": .string("default")]
        let latest: [String: SettingsProviderJSONValue] = ["modelRoute": .string("opencodex")]
        #expect(SettingsProviderHomeRoutePlan.canConfirm(opened: opened, latest: latest, supportsPreconditions: true) == .changed)
    }
    @Test func ignoresUnrelatedSettingsChanges() {
        let opened: [String: SettingsProviderJSONValue] = ["modelRoute": .string("default"), "extensionOption": .number(1)]
        let latest: [String: SettingsProviderJSONValue] = ["modelRoute": .string("default"), "extensionOption": .number(2)]
        #expect(SettingsProviderHomeRoutePlan.canConfirm(opened: opened, latest: latest, supportsPreconditions: true) == .allowed)
    }
    @Test func refusesMissingInstance() {
        #expect(SettingsProviderHomeRoutePlan.canConfirm(opened: nil, latest: [:], supportsPreconditions: true) == .changed)
        #expect(SettingsProviderHomeRoutePlan.canConfirm(opened: [:], latest: nil, supportsPreconditions: true) == .changed)
    }

    @Test func updateKeepsUnrelatedConfiguration() {
        let current: [String: SettingsProviderJSONValue] = ["modelRoute": .string("opencodex"), "extensionOption": .number(42)]
        let changed = SettingsProviderHomeRoutePlan.applying(["modelRoute": .string("default")], to: current)
        #expect(changed["modelRoute"] == .string("default"))
        #expect(changed["extensionOption"] == .number(42))
        #expect(current["modelRoute"] == .string("opencodex"))
    }

    @Test func hubControlIsHiddenWhenDestinationIsUnavailable() {
        #expect(!SettingsProviderHomeRoutePlan.showHubDevices(usesHome: true, needsSetup: true, canOpen: false))
        #expect(SettingsProviderHomeRoutePlan.showHubDevices(usesHome: true, needsSetup: true, canOpen: true))
        #expect(!SettingsProviderHomeRoutePlan.showHubDevices(usesHome: false, needsSetup: true, canOpen: true))
    }

}
