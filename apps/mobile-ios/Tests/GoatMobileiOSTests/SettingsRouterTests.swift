import SwiftUI
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings tab router")
struct SettingsRouterTests {
    @Test func aBuiltPagePushesOntoTheSettingsStack() {
        let destinations = SettingsPageDestinations(builders: [.settingsAppearance: { _, _ in AnyView(Text("Appearance")) }])
        let router = SettingsRouter(destinations: destinations, onExternalRoute: { _ in Issue.record("must not leave Settings") })
        router.open(SettingsRouteRequest(.settingsAppearance))
        #expect(router.path == [SettingsRouteRequest(.settingsAppearance)])
    }

    @Test func anotherLanesRouteGoesToTheShell() {
        var handed: [SettingsRouteRequest] = []
        let router = SettingsRouter(destinations: SettingsPageDestinations(), onExternalRoute: { handed.append($0) })
        router.open(SettingsRouteRequest(.settingsDecisionInbox))
        router.open(SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "hub"]))
        #expect(handed.map(\.name) == [.settingsDecisionInbox, .settingsEnvironmentNew])
        #expect(router.path.isEmpty)
    }

    @Test func aPageThatIsNotBuiltYetNeitherPushesNorLeaves() {
        var handed: [SettingsRouteRequest] = []
        let router = SettingsRouter(destinations: SettingsPageDestinations(), onExternalRoute: { handed.append($0) })
        router.open(SettingsRouteRequest(.settingsAbout))
        #expect(router.path.isEmpty)
        #expect(handed.isEmpty)
    }
}
