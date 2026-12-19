import Foundation
import Observation

/// Route selection follows SettingsMemoryRouteScreen.tsx:145-266 and its logic.ts:25-46.
@Observable @MainActor
public final class SettingsMemoryRouteViewModel {
    public enum State: Equatable { case chooser, invalidLink, offline, loading, connected, failure }
    public enum Tab: String, CaseIterable, Identifiable { case overview = "Overview", history = "History", configure = "Configure"; public var id: String { rawValue } }

    public private(set) var state: State
    public private(set) var snapshot: GoatCoreMemorySnapshot?
    public private(set) var errorMessage: String?
    public private(set) var chooserMachines: [SettingsMachineRecord] = []
    public var selectedTab: Tab = .overview
    public let machines: [SettingsMachineRecord]
    public let params: [String: String]
    public let environmentID: String?
    private let client: any GoatCoreClientProtocol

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
        state = .loading
        errorMessage = nil
        do {
            snapshot = try await client.loadHostMemorySnapshot(environmentID: environmentID)
            state = .connected
        } catch {
            errorMessage = error.localizedDescription
            state = .failure
        }
    }
}
