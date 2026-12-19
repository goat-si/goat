import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings page registry")
struct SettingsPageRegistryTests {
    private func live() -> SettingsPageDestinations {
        .live(SettingsPageContext(
            client: PreviewGoatCoreClient(),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview,
            machines: { [] },
            onOpenFleet: {}
        ))
    }

    @Test func everyPageTheGoat2HubOpensHasADestination() {
        let destinations = live()
        let machines = [SettingsHubMachine(id: "m1", label: "Studio", hostAddress: "", isOnline: true, hasConnectionError: false)]
        let rows = SettingsHubModel.sections(SettingsHubInput(machines: machines, capabilities: .notExposed)).flatMap(\.rows)
        for row in rows where row.request.name.owner == .page {
            #if os(iOS)
            #expect(destinations.canOpen(row.request.name), "\(row.title) has no page")
            #else
            // Notifications and Microphone use iOS-only frameworks; the macOS test build has no page for them.
            if ![.settingsNotifications, .settingsMicrophone].contains(row.request.name) {
                #expect(destinations.canOpen(row.request.name), "\(row.title) has no page")
            }
            #endif
        }
    }

    @Test func aboutAndMachinesSubpagesHaveDestinations() {
        let destinations = live()
        for name: SettingsRouteName in [.settingsClientStorage, .settingsDiagnostics, .settingsOpenSourceLicenses,
                                        .settingsOpenSourceLicense, .settingsLegal, .settingsEnvironmentDetail] {
            #expect(destinations.canOpen(name), "\(name.rawValue) has no page")
        }
    }

    @Test func accountStaysClosedWhileTheClientHasNoAccountCall() {
        #expect(!live().canOpen(.settingsAccount))
        #expect(!live().canOpen(.settingsAccountDelete))
    }

    @Test func legalOpensFullScreenAndPagesPush() {
        let router = SettingsRouter(destinations: live(), onExternalRoute: { _ in })
        router.open(SettingsRouteRequest(.settingsLegal))
        #expect(router.fullScreen == SettingsRouteRequest(.settingsLegal))
        #expect(router.path.isEmpty)
        router.open(SettingsRouteRequest(.settingsAbout))
        #expect(router.path == [SettingsRouteRequest(.settingsAbout)])
    }
}
