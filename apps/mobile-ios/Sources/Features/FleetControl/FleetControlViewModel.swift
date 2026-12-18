import Foundation
import Observation

/// Presentation ViewModel for the M4-C Bot & Fleet Control surface supporting pause/resume
/// toggles on bots & scheduled routines plus the "Only my agents" fleet filter.
@Observable
@MainActor
public final class FleetControlViewModel {
    public let service: any FleetControlServiceProtocol

    public var onlyMyAgents: Bool = false
    public var statusFilter: FleetStatusFilterOption = .all
    public var searchQuery: String = ""

    public private(set) var loadState: FleetControlLoadState = .idle
    public private(set) var busyItemID: String?
    public private(set) var statusBannerMessage: String?
    public private(set) var actionErrorMessage: String?

    private var loadGeneration: UInt64 = 0

    public init(service: any FleetControlServiceProtocol) {
        self.service = service
    }

    public var snapshot: FleetControlSnapshot? {
        if case .loaded(let snap) = loadState { return snap }
        return nil
    }

    public var filteredAgents: [FleetAgentItem] {
        guard let agents = snapshot?.agents else { return [] }
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return agents.filter { agent in
            if onlyMyAgents && !agent.isMyAgent { return false }
            let matchesStatus: Bool
            switch statusFilter {
            case .all:
                matchesStatus = true
            case .running:
                matchesStatus = agent.status == .running
            case .paused:
                matchesStatus = agent.status == .paused
            case .attention:
                matchesStatus = agent.status == .needsAttention
            }
            guard matchesStatus else { return false }
            guard !query.isEmpty else { return true }
            return agent.name.lowercased().contains(query)
                || agent.roleSummary.lowercased().contains(query)
                || agent.machineName.lowercased().contains(query)
        }
    }

    public var filteredRoutines: [ScheduledRoutineItem] {
        guard let routines = snapshot?.routines else { return [] }
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return routines.filter { routine in
            if onlyMyAgents && !routine.isMyAgent { return false }
            let matchesStatus: Bool
            switch statusFilter {
            case .all:
                matchesStatus = true
            case .running:
                matchesStatus = routine.status == .active
            case .paused:
                matchesStatus = routine.status == .paused
            case .attention:
                matchesStatus = routine.status == .failed
            }
            guard matchesStatus else { return false }
            guard !query.isEmpty else { return true }
            return routine.name.lowercased().contains(query)
                || routine.botName.lowercased().contains(query)
                || routine.machineName.lowercased().contains(query)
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
            let loaded = try await service.loadFleetSnapshot()
            guard gen == loadGeneration else { return }
            loadState = .loaded(loaded)
        } catch {
            guard gen == loadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func toggleOnlyMyAgents() {
        onlyMyAgents.toggle()
    }

    public func resetFilters() {
        onlyMyAgents = false
        statusFilter = .all
        searchQuery = ""
    }

    public func toggleAgentPaused(agentID: String) async {
        guard busyItemID == nil,
              let agent = snapshot?.agents.first(where: { $0.id == agentID }) else { return }
        busyItemID = agentID
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyItemID = nil }
        let nextPaused = !agent.isPaused
        do {
            let updated = try await service.setAgentPaused(agentID: agentID, paused: nextPaused)
            loadGeneration &+= 1
            loadState = .loaded(updated)
            statusBannerMessage = nextPaused
                ? "Paused \(agent.name)."
                : "Resumed \(agent.name)."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func toggleRoutinePaused(routineID: String) async {
        guard busyItemID == nil,
              let routine = snapshot?.routines.first(where: { $0.id == routineID }) else { return }
        busyItemID = routineID
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyItemID = nil }
        let nextPaused = !routine.isPaused
        do {
            let updated = try await service.setRoutinePaused(routineID: routineID, paused: nextPaused)
            loadGeneration &+= 1
            loadState = .loaded(updated)
            statusBannerMessage = nextPaused
                ? "Paused schedule \(routine.name)."
                : "Resumed schedule \(routine.name)."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func triggerRoutineNow(routineID: String) async {
        guard busyItemID == nil,
              let routine = snapshot?.routines.first(where: { $0.id == routineID }) else { return }
        busyItemID = routineID
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyItemID = nil }
        do {
            let updated = try await service.triggerRoutineNow(routineID: routineID)
            loadGeneration &+= 1
            loadState = .loaded(updated)
            statusBannerMessage = "Triggered \(routine.name) now."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }
}
