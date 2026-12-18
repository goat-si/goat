import Foundation
import Observation

/// Presentation ViewModel for the M4-C Machines & Connections surface.
@Observable
@MainActor
public final class MachinesViewModel {
    public let service: any MachinesServiceProtocol

    public var filter: MachinesFilterOption = .all
    public var searchQuery: String = ""
    public var pendingConfirmation: PendingMachineConfirmation?

    public private(set) var loadState: MachinesLoadState = .idle
    public private(set) var busyHostID: String?
    public private(set) var statusBannerMessage: String?
    public private(set) var actionErrorMessage: String?

    private var loadGeneration: UInt64 = 0

    public init(service: any MachinesServiceProtocol) {
        self.service = service
    }

    public var snapshot: MachinesSnapshot? {
        if case .loaded(let snap) = loadState { return snap }
        return nil
    }

    public var filteredHosts: [MachineHostItem] {
        guard let hosts = snapshot?.hosts else { return [] }
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return hosts.filter { host in
            let matchesFilter: Bool
            switch filter {
            case .all:
                matchesFilter = true
            case .online:
                matchesFilter = host.status == .online
            case .direct:
                matchesFilter = host.routeKind == .directLAN || host.routeKind == .tailscaleDirect
            case .relay:
                matchesFilter = host.routeKind == .penRelay
            }
            guard matchesFilter else { return false }
            guard !query.isEmpty else { return true }
            return host.name.lowercased().contains(query)
                || host.hostAddress.lowercased().contains(query)
                || host.routeKind.rawValue.lowercased().contains(query)
        }
    }

    public func load(preserveBanner: Bool = false) async {
        loadGeneration &+= 1
        let gen = loadGeneration
        loadState = .loading
        actionErrorMessage = nil
        if !preserveBanner {
            statusBannerMessage = nil
        }
        do {
            let loaded = try await service.loadMachines()
            guard gen == loadGeneration else { return }
            loadState = .loaded(loaded)
        } catch {
            guard gen == loadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func resetFilters() {
        filter = .all
        searchQuery = ""
    }

    public func selectMachine(id: String) async {
        guard busyHostID == nil else { return }
        busyHostID = id
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyHostID = nil }
        do {
            let updated = try await service.selectMachine(id: id)
            loadGeneration &+= 1
            loadState = .loaded(updated)
            if let name = updated.selectedHost?.name {
                statusBannerMessage = "Active machine switched to \(name)."
            }
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func setHomeMachine(id: String) async {
        guard busyHostID == nil else { return }
        busyHostID = id
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyHostID = nil }
        do {
            let updated = try await service.setHomeMachine(id: id)
            loadGeneration &+= 1
            loadState = .loaded(updated)
            if let name = updated.homeHost?.name {
                statusBannerMessage = "\(name) set as Home host."
            }
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func reconnectMachine(id: String) async {
        guard busyHostID == nil else { return }
        busyHostID = id
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyHostID = nil }
        do {
            let updated = try await service.reconnectMachine(id: id)
            loadGeneration &+= 1
            loadState = .loaded(updated)
            if let host = updated.hosts.first(where: { $0.id == id }) {
                statusBannerMessage = "Reconnected to \(host.name)."
            }
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func requestForgetConfirmation(host: MachineHostItem) {
        pendingConfirmation = .forgetHost(id: host.id, name: host.name, isHomeHost: host.isHomeHost)
    }

    public func cancelConfirmation() {
        pendingConfirmation = nil
    }

    /// Accepts an explicitly captured confirmation so SwiftUI `.confirmationDialog` dismissal
    /// clearing `pendingConfirmation` never races or drops the destructive action.
    public func confirmForgetMachine(_ confirmation: PendingMachineConfirmation? = nil) async {
        guard let pending = confirmation ?? pendingConfirmation, busyHostID == nil else { return }
        pendingConfirmation = nil
        guard case .forgetHost(let id, let name, _) = pending else { return }
        busyHostID = id
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyHostID = nil }
        do {
            let updated = try await service.forgetMachine(id: id)
            loadGeneration &+= 1
            loadState = .loaded(updated)
            statusBannerMessage = "Forgot \(name). You can re-add it below."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    /// Reverse action restoring a forgotten machine back into the active host catalog.
    public func reAddMachine(id: String) async {
        guard busyHostID == nil else { return }
        busyHostID = id
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyHostID = nil }
        do {
            let updated = try await service.reAddMachine(id: id)
            loadGeneration &+= 1
            loadState = .loaded(updated)
            if let restored = updated.hosts.first(where: { $0.id == id }) {
                statusBannerMessage = "Re-added \(restored.name) to connected machines."
            }
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }
}
