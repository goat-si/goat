import Foundation
import Observation

/// Route selection follows apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:145-266
/// and SettingsMemoryRouteScreen.logic.ts:25-46 in that directory.
@Observable @MainActor
public final class SettingsMemoryRouteViewModel {
    public enum State: Equatable { case chooser, invalidLink, offline, loading, connected, failure }
    public enum Tab: String, CaseIterable, Identifiable { case overview = "Overview", history = "History", configure = "Configure"; public var id: String { rawValue } }

    public private(set) var state: State
    public private(set) var snapshot: GoatCoreMemorySnapshot?
    public private(set) var liveStatus: GoatCoreMemoryLiveStatus?
    public private(set) var errorMessage: String?
    public private(set) var chooserMachines: [SettingsMachineRecord] = []
    public var selectedTab: Tab = .overview
    public private(set) var machines: [SettingsMachineRecord]
    public let params: [String: String]
    public let environmentID: String?
    private let client: any GoatCoreClientProtocol
    @ObservationIgnored private var updatesTask: Task<Void, Never>?

    deinit { updatesTask?.cancel() }

    public init(params: [String: String], machines: [SettingsMachineRecord], client: any GoatCoreClientProtocol) {
        self.params = params
        self.machines = machines
        self.environmentID = params["environmentId"]
        self.client = client
        if !SettingsMemoryDestination.isValid(params) { state = .invalidLink }
        else if params["environmentId"] == nil { state = .chooser }
        else if !machines.contains(where: { $0.id == params["environmentId"] && $0.isOnline }) { state = .offline }
        else { state = .loading }
    }

    public var deviceLabel: String {
        machines.first(where: { $0.id == environmentID })?.label ?? environmentID ?? ""
    }

    /// apps/mobile/src/features/settings/MemoryV2Screen.tsx:952-972 shows only its banner while offline.
    public var showsTabs: Bool { state == .connected && errorMessage == nil }
    /// A known GOAT 2 snapshot uses the offline banner, not legacy connection links.
    public var showsOfflineConnectionActions: Bool { state == .offline && snapshot == nil }

    public func load() async {
        if state == .chooser {
            do {
                let reachable = try await client.loadMemoryReachability()
                chooserMachines = machines.filter { reachable[$0.id] == true }
                errorMessage = nil
            } catch {
                errorMessage = error.localizedDescription
            }
            return
        }
        guard let environmentID, state == .loading || state == .failure else { return }
        updatesTask?.cancel()
        state = .loading
        errorMessage = nil
        do {
            let stream = try await client.subscribeMemoryStatus(environmentID: environmentID)
            try Task.checkCancellation()
            await withCheckedContinuation { continuation in
                updatesTask = Task { [weak self] in
                    var responded = false
                    do {
                        for try await status in stream {
                            guard !Task.isCancelled, let self else { break }
                            try await self.refresh(environmentID: environmentID, status: status)
                            self.state = .connected
                            if !responded { responded = true; continuation.resume() }
                        }
                        if !responded {
                            if !Task.isCancelled {
                                self?.errorMessage = "Memory status ended before the host responded."
                                self?.state = .failure
                            }
                            continuation.resume()
                        }
                    } catch {
                        if !Task.isCancelled {
                            self?.errorMessage = error.localizedDescription
                            if self?.snapshot == nil { self?.state = .failure }
                        }
                        if !responded { continuation.resume() }
                    }
                }
            }
        } catch is CancellationError {
            state = .loading
        } catch {
            errorMessage = error.localizedDescription
            state = .failure
        }
    }

    private func refresh(environmentID: String, status: GoatCoreMemoryLiveStatus) async throws {
        let files = try await client.listMemoryFiles(environmentID: environmentID, includeConflicts: true)
        try Task.checkCancellation()
        liveStatus = status
        snapshot = GoatCoreMemorySnapshot(status: nil, files: files, available: true)
        errorMessage = nil
    }

    /// SettingsMemoryRouteScreen.tsx:245-258 retains a GOAT 2 snapshot across disconnects.
    public func updateMachines(_ updated: [SettingsMachineRecord]) async {
        guard machines != updated else { return }
        machines = updated
        if state == .chooser { await load(); return }
        guard state != .invalidLink, let environmentID else { return }
        let online = updated.contains { $0.id == environmentID && $0.isOnline }
        if !online {
            updatesTask?.cancel()
            updatesTask = nil
            errorMessage = nil
            state = .offline
        } else if state == .offline {
            state = .loading
            await load()
        }
    }

    public func stop() {
        updatesTask?.cancel()
        updatesTask = nil
        if state == .connected { state = .loading }
    }
}
