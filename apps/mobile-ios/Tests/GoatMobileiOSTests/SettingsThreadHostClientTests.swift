import Testing
@testable import GoatMobileiOSCore

/// P17B-11 (P1). Settings > Threads reads and writes the computers' thread settings through the client. RN takes the
/// selected connected environments, uses the first as the reference, lists the others whose auto-settle values differ,
/// and writes every change to all of them (SettingsThreadsRouteScreen.tsx:67-141, autoSettleSettingsSync.ts).
/// P17B-10 (P2). The Usage limits and Auto-settle controls are disabled while a write runs or when any target cannot
/// write (RN disabled at :140-141).
@MainActor
@Suite("Settings thread host settings through the client")
struct SettingsThreadHostClientTests {
    private let machines = [
        SettingsMachineRecord(id: "studio", label: "Studio", status: .online),
        SettingsMachineRecord(id: "mini", label: "Mini", status: .online),
        SettingsMachineRecord(id: "pi", label: "Pi", status: .offline),
    ]

    @Test func theFirstConnectedMachineIsTheReferenceAndOthersThatDifferAreListed() async throws {
        let client = PreviewGoatCoreClient()
        try await client.updateThreadServerSettings(environmentID: "mini", patch: SettingsThreadServerSettingsPatch(autoSettleAfterDays: .some(30)))
        let host = ClientThreadHostSettings(client: client, machines: { machines }, scope: { SettingsScopeSelection() })
        let snapshot = try #require(await host.load())
        #expect(snapshot.inactiveDays == 7)
        #expect(snapshot.mismatchLabels == ["Mini"])
        #expect(snapshot.canWrite)
    }

    @Test func aChangeIsWrittenToEverySelectedComputerAndApplyAlignsThem() async throws {
        let client = PreviewGoatCoreClient()
        try await client.updateThreadServerSettings(environmentID: "mini", patch: SettingsThreadServerSettingsPatch(autoSettleOnMerge: false))
        let host = ClientThreadHostSettings(client: client, machines: { machines }, scope: { SettingsScopeSelection() })
        var snapshot = try #require(await host.load())
        snapshot.autoResumeLimitedThreads = true
        await host.update(snapshot)
        #expect(try await client.loadThreadServerSettings(environmentID: "studio").autoResumeLimitedThreads)
        #expect(try await client.loadThreadServerSettings(environmentID: "mini").autoResumeLimitedThreads)
        #expect(try await client.loadThreadServerSettings(environmentID: "mini").autoSettleOnMerge == false, "only the changed field is written")
        await host.applyAutoSettleDefaults()
        #expect(try #require(await host.load()).mismatchLabels.isEmpty)
    }

    @Test func aClientWithoutTheCallsShowsNoHostSections() async {
        let host = ClientThreadHostSettings(client: UnconfiguredGoatCoreClient(), machines: { machines }, scope: { SettingsScopeSelection() })
        #expect(await host.load() == nil)
    }

    @Test func controlsAreDisabledWithoutWriteAccess() async {
        let host = FixedThreadHost(SettingsThreadHostSnapshot(autoResumeLimitedThreads: false, snoozeLimitedThreads: false,
            autoSettleOnMerge: true, inactiveDays: 7, mismatchLabels: [], canWrite: false))
        let model = SettingsThreadBehaviorPageModel(preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), hostSettings: host)
        await model.loadHostSettings()
        #expect(model.hostControlsDisabled)
    }
}

@MainActor
private final class FixedThreadHost: SettingsThreadHostSettingsServing {
    let snapshot: SettingsThreadHostSnapshot
    init(_ snapshot: SettingsThreadHostSnapshot) { self.snapshot = snapshot }
    func load() async -> SettingsThreadHostSnapshot? { snapshot }
    func update(_ snapshot: SettingsThreadHostSnapshot) async {}
    func applyAutoSettleDefaults() async {}
}
