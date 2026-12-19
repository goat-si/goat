import Testing
@testable import GoatMobileiOSCore

/// Route names, titles, links and presentations copied from RN Stack.tsx and goat-settings-screens.ts.
@Suite("Settings route catalog")
struct SettingsRouteCatalogTests {
    @Test func namesAreTheRNRouteNames() {
        #expect(SettingsRouteName.settings.rawValue == "Settings")
        #expect(SettingsRouteName.settingsEnvironments.rawValue == "SettingsEnvironments")
        #expect(SettingsRouteName.settingsHubNodes.rawValue == "SettingsHubNodes")
        #expect(SettingsRouteName.settingsScheduledTaskModel.rawValue == "SettingsScheduledTaskModel")
        #expect(SettingsRouteName.settingsOpenSourceLicense.rawValue == "SettingsOpenSourceLicense")
        #expect(SettingsRouteName.settingsUsage.rawValue == "SettingsUsage")
    }

    @Test func titlesAndLinksMatchRN() {
        #expect(SettingsRouteName.settings.title == "Settings")
        #expect(SettingsRouteName.settingsEnvironments.title == "Machines")
        #expect(SettingsRouteName.settingsThreads.title == "Thread behavior")
        #expect(SettingsRouteName.settingsThreads.linkingPath == "settings/thread-preferences")
        #expect(SettingsRouteName.settingsAccountDelete.linkingPath == "settings/account/delete")
        #expect(SettingsRouteName.settingsEnvironmentDetail.linkingPath == "settings/environments/:environmentId")
        #expect(SettingsRouteName.settingsUsageAccount.linkingPath == nil)
    }

    @Test func presentationsMatchRN() {
        #expect(SettingsRouteName.settingsLegal.presentation == .fullScreenModal)
        #expect(SettingsRouteName.settingsScheduledTaskModel.presentation == .formSheet(detents: [1], grabberVisible: true))
        #expect(SettingsRouteName.settingsAbout.presentation == .card)
    }

    @Test func ownersSeparateThisLaneFromOtherLanesAndGoat2HiddenPages() {
        #expect(SettingsRouteName.settings.owner == .hub)
        #expect(SettingsRouteName.settingsArchive.owner == .page)
        #expect(SettingsRouteName.settingsDecisionInbox.owner == .external)
        #expect(SettingsRouteName.settingsEnvironmentNew.owner == .external)
        #expect(SettingsRouteName.settingsUsage.owner == .usage)
        for hidden: SettingsRouteName in [.settingsHubNodes, .settingsScheduledTasks, .settingsProviderAccounts, .settingsEnvironmentMaintenance] {
            #expect(hidden.owner == .unreachableOnGoat2)
        }
    }
}
