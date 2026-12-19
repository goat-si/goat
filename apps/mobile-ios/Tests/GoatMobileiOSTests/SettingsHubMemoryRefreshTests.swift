import Foundation
import Testing
@testable import GoatMobileiOSCore

private struct HubRefreshPermission: SettingsNotificationPermissionReading {
    func currentPermission() async -> SettingsNotificationPermission { .enabled }
}

@MainActor
@Suite("Memory eligibility while Settings stays open")
struct SettingsHubMemoryRefreshTests {
    @MainActor private final class Source {
        var online = true
        var reachable = true
        var suspend = false
        var held: CheckedContinuation<Void, Never>?
        var fail = false
        var opened: [SettingsRouteRequest] = []
        var hosts = ["studio"]
        var probes = 0

        func makeModel() -> SettingsHubViewModel {
            SettingsHubViewModel(
                loadMachines: {
                    self.hosts.map { SettingsHubMachine(id: $0, label: $0, hostAddress: "", isOnline: self.online, hasConnectionError: false) }
                },
                preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                permissionReader: HubRefreshPermission(),
                probeMemoryReachability: {
                    self.probes += 1
                    if self.fail { throw GoatCoreError.environmentOffline(environmentID: "studio") }
                    let ids = Dictionary(uniqueKeysWithValues: self.hosts.map { ($0, self.reachable) })
                    if self.suspend { await withCheckedContinuation { self.held = $0 } }
                    return ids
                },
                onOpen: { self.opened.append($0) }
            )
        }
    }

    private func rows(_ model: SettingsHubViewModel) -> [SettingsRouteRequest] {
        model.sections.flatMap(\.rows).map(\.request).filter { $0.name == .settingsMemory }
    }

    @Test func laterRevocationWinsEvenWhenOlderProbeIgnoresCancellation() async throws {
        let source = Source()
        let model = source.makeModel()
        await model.load()
        let old = try #require(rows(model).first)
        source.suspend = true
        let first = Task { await model.load() }
        let limit = ContinuousClock.now.advanced(by: .seconds(2))
        while source.held == nil && ContinuousClock.now < limit { await Task.yield() }
        source.suspend = false
        let held = try #require(source.held)
        source.reachable = false
        await model.load()
        #expect(rows(model).isEmpty)
        held.resume()
        await first.value
        #expect(rows(model).isEmpty)
        model.open(old)
        #expect(source.opened.isEmpty)
    }
}
