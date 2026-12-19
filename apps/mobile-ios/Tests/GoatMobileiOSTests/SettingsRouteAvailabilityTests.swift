import SwiftUI
import Testing
@testable import GoatMobileiOSCore

private struct UndeterminedPermission: SettingsNotificationPermissionReading {
    func currentPermission() async -> SettingsNotificationPermission { .undetermined }
}

/// Pass 4 (P4-LEAD-02): a Settings row whose page is not registered must not be visible, so no row is ever inert;
/// the app navigator registers every page this lane builds and opens it with RN's presentation (Stack.tsx).
@MainActor
@Suite("Settings route availability")
struct SettingsRouteAvailabilityTests {
    private func hub(canOpen: @escaping @MainActor (SettingsRouteName) -> Bool) -> SettingsHubViewModel {
        SettingsHubViewModel(
            loadMachines: { [] },
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permissionReader: UndeterminedPermission(),
            canOpen: canOpen,
            onOpen: { _ in }
        )
    }

    @Test func hubDrawsOnlyRowsWhoseRouteCanOpen() {
        let model = hub { $0 == .settingsEnvironments || $0 == .settingsAppearance }
        #expect(model.sections.map { $0.rows.map(\.title) } == [["Paired hosts"], ["Appearance"]])
    }

    @Test func decisionInboxAppearsOnceItsScreenIsRegistered() {
        let without = hub { $0 != .settingsDecisionInbox }
        #expect(!without.sections.flatMap(\.rows).contains { $0.request.name == .settingsDecisionInbox })
        let with = hub { _ in true }
        #expect(with.sections.flatMap(\.rows).contains { $0.request.name == .settingsDecisionInbox })
    }

    @Test func hostedRouterHandsEveryRequestToTheNavigator() {
        var handed: [SettingsRouteRequest] = []
        let pages = SettingsPageDestinations(builders: [.settingsAppearance: { _, _ in AnyView(EmptyView()) }])
        let router = SettingsRouter(destinations: pages, ownsStack: false, onRoute: { handed.append($0) })
        router.open(SettingsRouteRequest(.settingsAppearance))
        router.open(SettingsRouteRequest(.settingsDecisionInbox))
        #expect(handed.map(\.name) == [.settingsAppearance, .settingsDecisionInbox])
        #expect(router.path.isEmpty)
    }

    @Test func settingsRequestsMapToNavigatorRoutesAndBack() throws {
        let detail = SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": "m1"])
        let route = try #require(GoatRoute(settings: detail))
        #expect(route == .settingsEnvironmentDetail(environmentId: "m1"))
        #expect(SettingsRouteRequest(route: route) == detail)
        #expect(GoatRoute(settings: SettingsRouteRequest(.settingsLegal)) == .settingsLegal)
        let notice = SettingsRouteRequest(.settingsOpenSourceLicense, params: ["entryKey": "swift-markdown"])
        #expect(GoatRoute(settings: notice) == .settingsOpenSourceLicense(entryKey: "swift-markdown"))
        #expect(GoatRoute(settings: SettingsRouteRequest(.settingsAppearance)) == .settingsPage(.settingsAppearance, .none))
    }

    @Test func appRegistersEverySettingsPageWithTheNavigator() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        let navigator = workspace.navigator
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        for name in [GoatRouteName.settingsEnvironments, .settingsEnvironmentDetail, .settingsAppearance, .settingsLanguage,
                     .settingsKeyboard, .settingsThreads, .settingsFollowUp, .settingsArchive, .settingsAbout,
                     .settingsDiagnostics, .settingsOpenSourceLicenses, .settingsOpenSourceLicense, .settingsLegal,
                     .settingsClientStorage, .settingsProjectGrouping] {
            #expect(navigator.canOpen(name), "\(name.rawValue) must be registered")
        }
        // No account client call yet: the page stays unregistered and the hub hides its row.
        #expect(!navigator.canOpen(.settingsAccount))
    }

    @Test func aHubRowOpensItsPageThroughTheNavigatorWithRNPresentation() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        let navigator = workspace.navigator
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        navigator.selectSettingsTab()
        GoatAppDestinations.openSettingsRoute(SettingsRouteRequest(.settingsAppearance), in: navigator)
        #expect(navigator.path.last == .settingsPage(.settingsAppearance, .none))
        GoatAppDestinations.openSettingsRoute(SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": "m1"]), in: navigator)
        #expect(navigator.path.last == .settingsEnvironmentDetail(environmentId: "m1"))
        // Legal is a full-screen modal (Stack.tsx:249-254), not a push.
        GoatAppDestinations.openSettingsRoute(SettingsRouteRequest(.settingsLegal), in: navigator)
        #expect(navigator.presentations.last?.root == .settingsLegal)
    }
}
