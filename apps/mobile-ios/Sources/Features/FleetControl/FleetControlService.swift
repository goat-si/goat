import Foundation

/// Typed async service boundary for the M4-C Bot & Fleet Control surface.
public protocol FleetControlServiceProtocol: Sendable {
    func loadFleetSnapshot() async throws -> FleetControlSnapshot
    func setAgentPaused(agentID: String, paused: Bool) async throws -> FleetControlSnapshot
    func setRoutinePaused(routineID: String, paused: Bool) async throws -> FleetControlSnapshot
    func triggerRoutineNow(routineID: String) async throws -> FleetControlSnapshot
}

/// Fail-closed default used when M1-INT UniFFI native bindings are not attached.
public struct UnconfiguredFleetControlService: FleetControlServiceProtocol {
    public init() {}

    public func loadFleetSnapshot() async throws -> FleetControlSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "loadFleetSnapshot")
    }

    public func setAgentPaused(agentID: String, paused: Bool) async throws -> FleetControlSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "setAgentPaused(\(agentID), \(paused))")
    }

    public func setRoutinePaused(routineID: String, paused: Bool) async throws -> FleetControlSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "setRoutinePaused(\(routineID), \(paused))")
    }

    public func triggerRoutineNow(routineID: String) async throws -> FleetControlSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "triggerRoutineNow(\(routineID))")
    }
}

/// Enforces `BootstrapCutoverGate` before EVERY Fleet Control read or write (fail-closed).
public final class CutoverGatedFleetControlService: FleetControlServiceProtocol, Sendable {
    private let underlying: any FleetControlServiceProtocol
    public let cutoverGate: BootstrapCutoverGate

    public init(underlying: any FleetControlServiceProtocol, cutoverGate: BootstrapCutoverGate) {
        self.underlying = underlying
        self.cutoverGate = cutoverGate
    }

    public func loadFleetSnapshot() async throws -> FleetControlSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "loading fleet control")
        return try await underlying.loadFleetSnapshot()
    }

    public func setAgentPaused(agentID: String, paused: Bool) async throws -> FleetControlSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating agent pause state")
        return try await underlying.setAgentPaused(agentID: agentID, paused: paused)
    }

    public func setRoutinePaused(routineID: String, paused: Bool) async throws -> FleetControlSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating routine schedule")
        return try await underlying.setRoutinePaused(routineID: routineID, paused: paused)
    }

    public func triggerRoutineNow(routineID: String) async throws -> FleetControlSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "triggering routine run")
        return try await underlying.triggerRoutineNow(routineID: routineID)
    }
}

/// Deterministic stateful Fleet Control store for previews and unit tests.
public final class PreviewFleetControlService: FleetControlServiceProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var snapshot: FleetControlSnapshot
    public var forcedError: M4CServiceError?

    public init(snapshot: FleetControlSnapshot = PreviewFleetControlService.defaultSnapshot) {
        self.snapshot = snapshot
    }

    public static var defaultSnapshot: FleetControlSnapshot {
        FleetControlSnapshot(
            agents: [
                FleetAgentItem(
                    id: "bot-goat-lead",
                    name: "GOAT Coordinator",
                    roleSummary: "Manages PR queue, review merges, and mobile release gates",
                    machineName: "mac-studio",
                    ownerLabel: "You",
                    isMyAgent: true,
                    status: .running,
                    activeRunsCount: 2,
                    modelLabel: "Gemini 4 Neon",
                    lastActivityLabel: "Active now"
                ),
                FleetAgentItem(
                    id: "bot-ci-sweeper",
                    name: "CI Triage Bot",
                    roleSummary: "Monitors goat-ci failures and prepares flaky test repros",
                    machineName: "cc-linux-05",
                    ownerLabel: "You",
                    isMyAgent: true,
                    status: .needsAttention,
                    activeRunsCount: 1,
                    modelLabel: "Claude Sonnet 4",
                    lastActivityLabel: "4m ago"
                ),
                FleetAgentItem(
                    id: "bot-nightly-qa",
                    name: "Nightly QA Fleet",
                    roleSummary: "Runs end-to-end device matrix checks on staging builds",
                    machineName: "gpu-worker-02",
                    ownerLabel: "Team Fleet",
                    isMyAgent: false,
                    status: .paused,
                    activeRunsCount: 0,
                    modelLabel: "GPT-5.2 Codex",
                    lastActivityLabel: "Paused 1h ago"
                ),
                FleetAgentItem(
                    id: "bot-docs-sync",
                    name: "Docs Sync Bot",
                    roleSummary: "Audits structure/manifest drift across merged pull requests",
                    machineName: "cc-linux-05",
                    ownerLabel: "Team Fleet",
                    isMyAgent: false,
                    status: .idle,
                    activeRunsCount: 0,
                    modelLabel: "Claude Sonnet 4",
                    lastActivityLabel: "22m ago"
                ),
            ],
            routines: [
                ScheduledRoutineItem(
                    id: "rtn-ci-digest",
                    name: "Morning CI Digest",
                    botID: "bot-goat-lead",
                    botName: "GOAT Coordinator",
                    machineName: "mac-studio",
                    cadenceLabel: "Daily · 08:30",
                    nextRunLabel: "In 5h",
                    lastOutcomeLabel: "Passed (0 blockers)",
                    status: .active,
                    isMyAgent: true
                ),
                ScheduledRoutineItem(
                    id: "rtn-stale-pr",
                    name: "Stale PR Sweep",
                    botID: "bot-ci-sweeper",
                    botName: "CI Triage Bot",
                    machineName: "cc-linux-05",
                    cadenceLabel: "Every 4h",
                    nextRunLabel: "In 1h 20m",
                    lastOutcomeLabel: "2 PRs flagged",
                    status: .active,
                    isMyAgent: true
                ),
                ScheduledRoutineItem(
                    id: "rtn-device-soak",
                    name: "iOS/Android Soak Run",
                    botID: "bot-nightly-qa",
                    botName: "Nightly QA Fleet",
                    machineName: "gpu-worker-02",
                    cadenceLabel: "Nightly · 02:00",
                    nextRunLabel: "Paused",
                    lastOutcomeLabel: "Paused by operator",
                    status: .paused,
                    isMyAgent: false
                ),
            ],
            isOffline: false
        )
    }

    private func throwIfForced() throws {
        if let err = lock.withLock({ forcedError }) {
            throw err
        }
    }

    public func loadFleetSnapshot() async throws -> FleetControlSnapshot {
        try throwIfForced()
        return lock.withLock { snapshot }
    }

    public func setAgentPaused(agentID: String, paused: Bool) async throws -> FleetControlSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard snapshot.agents.contains(where: { $0.id == agentID }) else {
                throw M4CServiceError.notFound(resource: "Agent \(agentID)")
            }
            let updatedAgents = snapshot.agents.map { agent -> FleetAgentItem in
                guard agent.id == agentID else { return agent }
                return agent.withStatus(
                    paused ? .paused : .running,
                    lastActivityLabel: paused ? "Paused just now" : "Resumed just now"
                )
            }
            snapshot = FleetControlSnapshot(
                agents: updatedAgents,
                routines: snapshot.routines,
                isOffline: snapshot.isOffline
            )
            return snapshot
        }
    }

    public func setRoutinePaused(routineID: String, paused: Bool) async throws -> FleetControlSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard snapshot.routines.contains(where: { $0.id == routineID }) else {
                throw M4CServiceError.notFound(resource: "Routine \(routineID)")
            }
            let updatedRoutines = snapshot.routines.map { routine -> ScheduledRoutineItem in
                guard routine.id == routineID else { return routine }
                return routine.updating(
                    status: paused ? .paused : .active,
                    nextRunLabel: paused ? "Paused" : "Scheduled next cycle"
                )
            }
            snapshot = FleetControlSnapshot(
                agents: snapshot.agents,
                routines: updatedRoutines,
                isOffline: snapshot.isOffline
            )
            return snapshot
        }
    }

    public func triggerRoutineNow(routineID: String) async throws -> FleetControlSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard let target = snapshot.routines.first(where: { $0.id == routineID }) else {
                throw M4CServiceError.notFound(resource: "Routine \(routineID)")
            }
            guard target.status != .paused else {
                throw M4CServiceError.validationFailed(
                    message: "Resume \(target.name) before triggering an immediate run."
                )
            }
            let updatedRoutines = snapshot.routines.map { routine in
                routine.id == routineID
                    ? routine.updating(lastOutcomeLabel: "Triggered manually · Running")
                    : routine
            }
            snapshot = FleetControlSnapshot(
                agents: snapshot.agents,
                routines: updatedRoutines,
                isOffline: snapshot.isOffline
            )
            return snapshot
        }
    }
}
