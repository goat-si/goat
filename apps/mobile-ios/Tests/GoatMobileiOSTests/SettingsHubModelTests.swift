import Testing
@testable import GoatMobileiOSCore

/// Hub rows against RN SettingsRouteScreen.tsx:139-383 under the GOAT 2 visibility of SettingsRouteScreen.logic.ts:56-91.
@Suite("Settings hub rows")
struct SettingsHubModelTests {
    private func machine(_ id: String, _ label: String, online: Bool = true) -> SettingsHubMachine {
        SettingsHubMachine(id: id, label: label, hostAddress: "\(id).local", isOnline: online, hasConnectionError: false)
    }

    private func titles(_ sections: [SettingsHubSection]) -> [[String]] {
        sections.map { [$0.title ?? ""] + $0.rows.map(\.title) }
    }

    @Test func searchMatchesVisibleScopedRowsAndClearsWithoutChangingDestinations() {
        let sections = SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: .notExposed))
        #expect(SettingsHubModel.filtered(sections, query: "  ") == sections)
        #expect(titles(SettingsHubModel.filtered(sections, query: "connections MACHINES")) == [["Connections", "Paired hosts"]])
        #expect(titles(SettingsHubModel.filtered(sections, query: "dark mode")) == [["Interface", "Appearance"]])
        #expect(SettingsHubModel.filtered(sections, query: "sign out").isEmpty)
        #expect(SettingsHubModel.filtered(sections, query: "Alerts").first?.rows.first?.request == SettingsRouteRequest(.settingsNotifications))
    }

    @Test func goat2ClientWithNothingExposedShowsTheRNList() {
        let sections = SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: .notExposed))
        #expect(titles(sections) == [
            ["Connections", "Paired hosts", "Notifications"],
            ["Interface", "Appearance", "Language", "Keyboard", "Microphone"],
            ["Automations", "Decision inbox"],
            ["Projects & threads", "Project grouping", "Thread behavior", "Follow-ups", "Archived threads"],
            ["App", "About GOAT 2"],
        ])
    }

    @Test func goat2HidesLegacySurfacesAndSearch() {
        var capabilities = SettingsHostCapabilities.notExposed
        capabilities.account = true
        capabilities.goatBotHomeSupported = true
        let all = SettingsHubModel.sections(SettingsHubInput(machines: [machine("m1", "Studio")], capabilities: capabilities))
            .flatMap { [$0.title ?? ""] + $0.rows.map(\.title) }
        for hidden in ["Hub devices", "Server settings", "Scheduled tasks", "Provider accounts", "Search settings", "Navigation tabs"] {
            #expect(!all.contains(hidden), "\(hidden) must not show for a GOAT 2 host")
        }
    }

    @Test func accountRowOnlyWhenTheClientExposesAccount() {
        var capabilities = SettingsHostCapabilities.notExposed
        #expect(SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: capabilities))[0].rows.first?.title == "Paired hosts")
        capabilities.account = false
        #expect(SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: capabilities))[0].rows.first?.title == "Paired hosts")
        capabilities.account = true
        let connections = SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: capabilities))[0]
        #expect(connections.rows.map(\.title) == ["Account", "Paired hosts", "Notifications"])
        #expect(connections.rows[0].request == SettingsRouteRequest(.settingsAccount))
    }

    @Test func goatBotChannelsConnectorsOnlyWhenHomeIsSupported() {
        var capabilities = SettingsHostCapabilities.notExposed
        capabilities.goatBotHomeSupported = false
        #expect(SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: capabilities))[2].rows.map(\.title) == ["Decision inbox"])
        capabilities.goatBotHomeSupported = true
        #expect(SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: capabilities))[2].rows.map(\.title)
            == ["GOAT Bot", "Channels", "Connectors", "Decision inbox"])
    }

    @Test func overviewLeadsProjectsOnlyWhenAProjectIsSelected() {
        var capabilities = SettingsHostCapabilities.notExposed
        capabilities.projectGroups = [SettingsProjectGroup(key: "p1", label: "goat2", archived: false)]
        var scope = SettingsScopeSelection()
        scope.selectProject("p1")
        let projects = SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: capabilities, scope: scope))[3]
        #expect(projects.rows.first?.title == "Overview")
        #expect(projects.rows.first?.value == "goat2")
        scope.selectProject("gone")
        let missing = SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: capabilities, scope: scope))[3]
        #expect(missing.rows.first?.value == "Unavailable project")
    }

    @Test func memoryRowPerReachableMachineAfterArchivedThreads() {
        var capabilities = SettingsHostCapabilities.notExposed
        let machines = [machine("m1", "Studio"), machine("m2", "Mini")]
        #expect(!SettingsHubModel.sections(SettingsHubInput(machines: machines, capabilities: capabilities))[3].rows.contains { $0.title.hasPrefix("Memory") })
        capabilities.memoryReachableMachineIDs = ["m1"]
        let rows = SettingsHubModel.sections(SettingsHubInput(machines: machines, capabilities: capabilities))[3].rows
        #expect(rows.map(\.title).suffix(2) == ["Archived threads", "Memory · Studio"])
        #expect(rows.last?.request == SettingsRouteRequest(.settingsMemory, params: ["environmentId": "m1"]))
    }

    @Test func memoryRowsSkipOfflineMachinesLikeRNSelectedTargets() {
        var capabilities = SettingsHostCapabilities.notExposed
        capabilities.memoryReachableMachineIDs = ["m1", "m2"]
        let machines = [machine("m1", "Studio"), machine("m2", "Mini", online: false)]
        let rows = SettingsHubModel.sections(SettingsHubInput(machines: machines, capabilities: capabilities))[3].rows
        #expect(rows.filter { $0.title.hasPrefix("Memory") }.map(\.title) == ["Memory · Studio"])
    }

    @Test func languageValueFollowsTheStoredPreference() {
        func value(_ language: String?) -> String? {
            var document = SettingsPreferenceDocument()
            document.language = language
            return SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: .notExposed, preferences: document))[1]
                .rows.first { $0.title == "Language" }?.value
        }
        #expect(value(nil) == "English")
        #expect(value("ko") == "한국어")
        #expect(value("pt-BR") == "Português (Brasil)")
        #expect(value("zh") == "中文（简体）")
        #expect(value("system") == "System default")
        #expect(value("xx") == "System default")
    }

    @Test func pairedHostsValueUsesRNWording() {
        func value(_ machines: [SettingsHubMachine], fleet: Int?) -> String? {
            var capabilities = SettingsHostCapabilities.notExposed
            capabilities.fleetMachineCount = fleet
            return SettingsHubModel.sections(SettingsHubInput(machines: machines, capabilities: capabilities))[0]
                .rows.first { $0.title == "Paired hosts" }?.value
        }
        let two = [machine("m1", "Studio"), machine("m2", "Mini")]
        #expect(value([], fleet: nil) == "None")
        #expect(value(two, fleet: nil) == "2")
        #expect(value(two, fleet: 2) == "2")
        #expect(value(two, fleet: 5) == "2 · 5 in fleet")
    }

    @Test func navigationTabsRowOnlyAboveFourSections() {
        let five = SettingsHubModel.sections(SettingsHubInput(machines: [], capabilities: .notExposed, navigationTabCount: 5))[1]
        #expect(five.rows.map(\.title) == ["Appearance", "Language", "Navigation tabs", "Keyboard", "Microphone"])
    }

    @Test func everyRowOpensASettingsRouteThisLaneOrAnotherLaneServes() {
        var capabilities = SettingsHostCapabilities.notExposed
        capabilities.account = true
        capabilities.goatBotHomeSupported = true
        capabilities.memoryReachableMachineIDs = ["m1"]
        for row in SettingsHubModel.sections(SettingsHubInput(machines: [machine("m1", "Studio")], capabilities: capabilities)).flatMap(\.rows) {
            #expect(row.request.name.owner != .unreachableOnGoat2, "\(row.title) opens an unreachable route")
            #expect(row.request.name.owner != .hub)
        }
    }
}
