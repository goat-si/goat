import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory route")
@MainActor
struct SettingsMemoryRouteTests {
    let online = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "One", status: .online)
    let offline = SettingsMachineRecord(id: "two", label: "Two", status: .offline)

    private func makeGoat2Client() throws -> PreviewGoatCoreClient {
        let client = PreviewGoatCoreClient()
        try client.setPreviewLegacyMemoryAccess(
            environmentID: online.id,
            snapshot: .init(authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true)
        )
        return client
    }

    @Test func noTargetShowsChooser() {
        let model = SettingsMemoryRouteViewModel(params: [:], machines: [online, offline], client: PreviewGoatCoreClient())
        #expect(model.state == .chooser)
    }

    @Test func chooserOnlyOffersReachableEnvironments() async {
        let fixture = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "Test hub", status: .online)
        let unreachable = SettingsMachineRecord(id: "one", label: "One", status: .online)
        let model = SettingsMemoryRouteViewModel(params: [:], machines: [fixture, unreachable], client: PreviewGoatCoreClient())
        await model.load()
        #expect(model.chooserMachines.map(\.id) == [fixture.id])
    }

    @Test func crossEnvironmentLinkIsInvalid() {
        let model = SettingsMemoryRouteViewModel(params: ["environmentId": "one", "projectKey": "p", "projectEnvironmentId": "two"], machines: [online], client: PreviewGoatCoreClient())
        #expect(model.state == .invalidLink)
    }

    @Test func connectedRouteRetainsDeepLinkParameters() {
        let params = ["environmentId": "one", "memorySpaceId": "00000000-0000-4000-8000-000000000001",
                      "memoryId": "00000000-0000-4000-8000-000000000002", "projectKey": "p", "projectEnvironmentId": "one"]
        let model = SettingsMemoryRouteViewModel(params: params, machines: [online], client: PreviewGoatCoreClient())
        #expect(model.params == params)
    }

    @Test func offlineTargetShowsConnectionHelp() async {
        let model = SettingsMemoryRouteViewModel(params: ["environmentId": "two"], machines: [offline], client: PreviewGoatCoreClient())
        await model.load()
        #expect(model.state == .offline)
    }

    @Test func connectedTargetLoadsSnapshotAndOffersThreeTabs() async throws {
        let client = try makeGoat2Client()
        let model = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client)
        await model.load()
        defer { model.stop() }
        #expect(model.state == .connected)
        #expect(model.snapshot?.files.first?.path == "USER.md")
        #expect(model.liveStatus?.enabled == true)
        #expect(SettingsMemoryRouteViewModel.Tab.allCases.map(\.rawValue) == ["Overview", "History", "Configure"])
    }

    @Test func loadFailureIsVisibleAndRetryable() async throws {
        let client = try makeGoat2Client()
        client.forcedError = .rpcFailure(message: "test failure")
        let model = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client)
        await model.load()
        #expect(model.state == .failure)
        #expect(model.errorMessage != nil)
        client.forcedError = nil
        await model.load()
        defer { model.stop() }
        #expect(model.state == .connected)
    }

    @Test func connectedRouteRefreshesWhenTheHostSignalsAChange() async throws {
        let client = try makeGoat2Client()
        let model = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client)
        await model.load()
        let original = try await client.readMemoryFile(environmentID: online.id, path: "USER.md", includeHistory: false)
        _ = try await client.removeMemoryFile(environmentID: online.id, path: original.path, baseRevision: original.revision)
        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .seconds(5))
        // discipline-allow: test-fixed-sleep Bounded polling of an in-process stream; no child process is started.
        while model.snapshot?.files.isEmpty != true && clock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(model.snapshot?.files.isEmpty == true)
        model.stop()
    }

    @Test func streamFailureHidesMemoryUntilRetry() async throws {
        let client = try makeGoat2Client()
        let model = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client)
        await model.load()
        #expect(model.showsTabs)
        client.forcedError = .rpcFailure(message: "test failure")
        client.memorySettings.notifyFileChange(environmentID: online.id)
        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .seconds(5))
        // discipline-allow: test-fixed-sleep Bounded polling of an in-process stream; no child process is started.
        while model.errorMessage == nil && clock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(model.errorMessage != nil && !model.showsTabs)
        client.forcedError = nil
        model.stop()
        await model.load()
        #expect(model.showsTabs)
        model.stop()
    }
}
