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

extension SettingsHubMemoryRefreshTests {
    private func eventually(_ condition: () -> Bool) async -> Bool {
        let limit = ContinuousClock.now.advanced(by: .seconds(3))
        while !condition() && ContinuousClock.now < limit { await Task.yield() }
        return condition()
    }

    @Test func notificationReprobesUnchangedHostAndRejectsLateAnswers() async throws {
        let source = Source()
        source.reachable = false
        let center = NotificationCenter()
        let model = source.makeModel()
        model.observeHostChanges(center: center)
        defer { model.stopObservingHostChanges() }
        await model.load()
        #expect(rows(model).isEmpty)
        source.reachable = true
        center.post(name: .goatLiveMemoryAccessDidChange, object: "studio")
        #expect(await eventually { self.rows(model).count == 1 })
        let visible = try #require(rows(model).first)
        source.suspend = true
        center.post(name: .goatLiveMemoryAccessDidChange, object: "studio")
        #expect(rows(model).isEmpty)
        #expect(await eventually { source.held != nil })
        let held = try #require(source.held)
        source.suspend = false
        source.reachable = false
        center.post(name: .goatLiveMemoryAccessDidChange, object: "studio")
        #expect(await eventually { source.probes == 4 })
        held.resume()
        model.open(visible)
        #expect(source.opened.isEmpty)
        source.reachable = true
        center.post(name: .goatLiveMemoryAccessDidChange, object: "studio")
        #expect(await eventually { self.rows(model) == [visible] })
        source.fail = true
        center.post(name: .goatLiveMemoryAccessDidChange, object: "studio")
        #expect(await eventually { source.probes == 6 })
        #expect(rows(model).isEmpty)
    }

    @Test func hostListAndConnectionsChangeWhileSettingsStaysOpen() async {
        let center = NotificationCenter()
        let source = Source()
        let model = source.makeModel()
        model.observeHostChanges(center: center)
        await model.load()
        #expect(rows(model).count == 1)
        source.online = false
        center.post(name: .goatLiveWorkspaceDidChange, object: nil)
        #expect(await eventually { model.connectedMachines.isEmpty && self.rows(model).isEmpty })
        source.hosts = ["new"]
        source.online = true
        center.post(name: .goatLiveWorkspaceDidChange, object: nil)
        #expect(await eventually { self.rows(model).first?.params["environmentId"] == "new" })
        model.stopObservingHostChanges()
        #expect(rows(model).isEmpty)
        center.post(name: .goatLiveMemoryAccessDidChange, object: "new")
        #expect(rows(model).isEmpty)
    }
}

extension SettingsHubMemoryRefreshTests {
    @Test func actualHelloRevocationAndDisconnectChangeTheMountedHub() async throws {
        let bridge = FakeNativeClientBridge()
        let live = LiveGoatCoreClient(bridge: bridge,
            machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()),
            enableNetworkMonitor: false)
        let id = UUID().uuidString
        let socket = "socket-" + id
        live.lock.withLock {
            live.connectionStatusByEnv[id] = .online
            live.socketIDByEnv[id] = socket
        }
        let model = SettingsHubViewModel(
            loadMachines: { [.init(id: id, label: "Studio", hostAddress: "", isOnline: true, hasConnectionError: false)] },
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permissionReader: HubRefreshPermission(),
            probeMemoryReachability: { try await live.loadMemoryReachability() },
            onOpen: { _ in Issue.record("Stale route opened") }
        )
        func hello(scopes: [String]) {
            bridge.emitInboundFrame(environmentID: id, socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello", "hello": ["capabilities": ["host_memory"]],
                "scopes": scopes, "environmentId": id
            ]))
        }
        model.observeHostChanges()
        defer { model.stopObservingHostChanges() }
        await model.load()
        #expect(rows(model).isEmpty)
        hello(scopes: ["memory:read"])
        #expect(await eventually { self.rows(model).first?.params["environmentId"] == id })
        let visible = try #require(rows(model).first)
        hello(scopes: [])
        #expect(await eventually { self.rows(model).isEmpty })
        model.open(visible)
        hello(scopes: ["memory:read"])
        #expect(await eventually { self.rows(model) == [visible] })
        bridge.triggerWake(with: .init(changes: [
            .socketStateChanged(environmentID: id, socketID: socket, state: "closed", detail: nil)
        ], hasMore: false))
        #expect(await eventually { self.rows(model).isEmpty })
        model.open(visible)
    }
}
