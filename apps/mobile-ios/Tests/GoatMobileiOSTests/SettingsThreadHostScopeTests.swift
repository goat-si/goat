import Testing
@testable import GoatMobileiOSCore

/// Delta review of P17B-11. RN reads and writes only the currently selected connected computers (syncTargets,
/// SettingsThreadsRouteScreen.tsx:79-118), shows a usage-limit switch as on only when every target agrees
/// (settings-scoped-server.ts:101-109), alerts per-machine save failures (useSettingsWriter.ts:25-40) and disables
/// Apply without write access (:248-252).
@MainActor
private final class ScriptedServers {
    var settings: [String: SettingsThreadServerSettings]
    var failing: Set<String> = []
    var writes: [String] = []
    init(_ settings: [String: SettingsThreadServerSettings]) { self.settings = settings }
    func load(_ id: String) throws -> SettingsThreadServerSettings {
        guard let value = settings[id] else { throw GoatCoreError.rpcFailure(message: "offline") }
        return value
    }
    func write(_ id: String, _ patch: SettingsThreadServerSettingsPatch) throws {
        writes.append(id)
        if failing.contains(id) { throw GoatCoreError.rpcFailure(message: "Settings are read-only") }
        settings[id] = patch.applied(to: settings[id]!)
    }
}

@MainActor
private final class ScopeBox { var selection = SettingsScopeSelection() }

@MainActor
@Suite("Settings thread host settings scope and failures")
struct SettingsThreadHostScopeTests {
    private let machines = [
        SettingsMachineRecord(id: "studio", label: "Studio", status: .online),
        SettingsMachineRecord(id: "mini", label: "Mini", status: .online),
    ]
    private func value(resume: Bool = false, merge: Bool = true, days: Int? = 7, write: Bool = true) -> SettingsThreadServerSettings {
        SettingsThreadServerSettings(autoResumeLimitedThreads: resume, snoozeLimitedThreads: false, autoSettleOnMerge: merge,
                                     autoSettleAfterDays: days, canWrite: write)
    }
    private func host(_ servers: ScriptedServers, _ scope: ScopeBox) -> ClientThreadHostSettings {
        ClientThreadHostSettings(load: { try servers.load($0) }, write: { try servers.write($0, $1) },
                                 machines: { machines }, scope: { scope.selection })
    }
    private func narrowToStudio(_ scope: ScopeBox) {
        scope.selection.toggleEnvironment("mini", connected: ["studio", "mini"], known: ["studio", "mini"])
    }

    @Test func onlySelectedComputersAreReadAndWritten() async throws {
        let servers = ScriptedServers(["studio": value(), "mini": value(days: 30)])
        let scope = ScopeBox()
        narrowToStudio(scope)
        let host = host(servers, scope)
        var snapshot = try #require(await host.load())
        #expect(snapshot.mismatchLabels.isEmpty)
        snapshot.autoResumeLimitedThreads = true
        await host.update(snapshot)
        #expect(servers.writes == ["studio"])
    }

    @Test func aScopeChangeAfterLoadingNeverWritesTheOldSelection() async throws {
        let servers = ScriptedServers(["studio": value(), "mini": value()])
        let scope = ScopeBox()
        let host = host(servers, scope)
        var snapshot = try #require(await host.load())
        narrowToStudio(scope)
        snapshot.autoResumeLimitedThreads = true
        await host.update(snapshot)
        #expect(!servers.writes.contains("mini"), "wrote to a computer that is no longer selected")
        #expect(host.targetKey == "studio")
    }

    @Test func mixedUsageValuesReadAsOff() async throws {
        let servers = ScriptedServers(["studio": value(resume: true), "mini": value(resume: false)])
        let snapshot = try #require(await host(servers, ScopeBox()).load())
        #expect(snapshot.autoResumeLimitedThreads == false)
    }

    @Test func aFailedWriteIsReportedPerComputer() async throws {
        let servers = ScriptedServers(["studio": value(), "mini": value()])
        servers.failing = ["mini"]
        let model = SettingsThreadBehaviorPageModel(preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                                                    hostSettings: host(servers, ScopeBox()))
        await model.loadHostSettings()
        await model.setAutoResume(true)
        #expect(model.hostError == SettingsThreadHostError(title: "Could not save settings", message: "Mini: Settings are read-only"))
        #expect(servers.writes.sorted() == ["mini", "studio"])
    }

    @Test func applyNeedsWriteAccess() async throws {
        let servers = ScriptedServers(["studio": value(write: false), "mini": value(days: 30)])
        let model = SettingsThreadBehaviorPageModel(preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                                                    hostSettings: host(servers, ScopeBox()))
        await model.loadHostSettings()
        #expect(model.hostControlsDisabled)
        await model.applyAutoSettleDefaults()
        #expect(servers.writes.isEmpty)
    }
}
