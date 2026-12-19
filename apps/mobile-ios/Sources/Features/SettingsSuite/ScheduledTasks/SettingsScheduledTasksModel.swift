import Foundation
import Observation

/// RN SettingsScheduledTasksRouteScreen.tsx:208-214,272-289 and OperationalRoutinesSection.tsx:40-115.
public struct SettingsScheduledTasksTarget: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    /// nil means all projects; an empty set means the selected group has no member on this host.
    public var projectIDs: Set<String>?
    public init(id: String, label: String, projectIDs: Set<String>? = nil) {
        self.id = id
        self.label = label
        self.projectIDs = projectIDs
    }
}

public enum SettingsScheduledTasksState: Equatable {
    case loading
    case loaded(GoatScheduledTasksResult)
    case failed(String)
}

@MainActor @Observable
public final class SettingsScheduledTasksModel {
    public private(set) var states: [String: SettingsScheduledTasksState] = [:]
    public private(set) var toggling: Set<String> = []
    public private(set) var running: Set<String> = []
    public private(set) var actionErrors: [String: String] = [:]
    public var targets: [SettingsScheduledTasksTarget]
    public var hasAvailableTargets: Bool
    @ObservationIgnored private let load: @MainActor (String) async throws -> GoatScheduledTasksResult
    @ObservationIgnored private let changeEnabled: @MainActor (String, String, Bool) async throws -> Void
    @ObservationIgnored private let run: @MainActor (String, String) async throws -> Void

    public convenience init(client: any GoatCoreClientProtocol, targets: [SettingsScheduledTasksTarget], hasAvailableTargets: Bool) {
        self.init(targets: targets, hasAvailableTargets: hasAvailableTargets,
                  load: { try await client.loadScheduledTasks(environmentID: $0) },
                  setEnabled: { try await client.setScheduledTaskEnabled(environmentID: $0, taskID: $1, enabled: $2) },
                  runNow: { try await client.runScheduledTaskNow(environmentID: $0, taskID: $1) })
    }

    init(targets: [SettingsScheduledTasksTarget], hasAvailableTargets: Bool,
         load: @escaping @MainActor (String) async throws -> GoatScheduledTasksResult,
         setEnabled: @escaping @MainActor (String, String, Bool) async throws -> Void,
         runNow: @escaping @MainActor (String, String) async throws -> Void) {
        self.load = load
        self.changeEnabled = setEnabled
        self.run = runNow
        self.targets = targets
        self.hasAvailableTargets = hasAvailableTargets
    }

    public func refresh(_ target: SettingsScheduledTasksTarget) async {
        states[target.id] = .loading
        do { states[target.id] = .loaded(try await load(target.id)) }
        catch { states[target.id] = .failed(error.localizedDescription) }
    }

    public func visibleTasks(_ target: SettingsScheduledTasksTarget) -> [GoatScheduledTask] {
        guard case let .loaded(result) = states[target.id] else { return [] }
        return result.tasks.filter { target.projectIDs?.contains($0.projectID) ?? true }
    }

    private func key(_ target: SettingsScheduledTasksTarget, _ task: GoatScheduledTask) -> String {
        "\(target.id):\(task.id)"
    }

    public func isToggling(_ target: SettingsScheduledTasksTarget, _ task: GoatScheduledTask) -> Bool {
        toggling.contains(key(target, task))
    }
    public func isRunning(_ target: SettingsScheduledTasksTarget, _ task: GoatScheduledTask) -> Bool {
        running.contains(key(target, task))
    }
    public func actionError(_ target: SettingsScheduledTasksTarget, _ task: GoatScheduledTask) -> String? {
        actionErrors[key(target, task)]
    }

    public func setEnabled(_ enabled: Bool, target: SettingsScheduledTasksTarget, task: GoatScheduledTask) async {
        let id = key(target, task)
        guard case let .loaded(result) = states[target.id], result.canToggle, !toggling.contains(id) else { return }
        toggling.insert(id)
        actionErrors[id] = nil
        defer { toggling.remove(id) }
        do {
            try await changeEnabled(target.id, task.id, enabled)
            await refresh(target)
        } catch {
            let prefix = enabled ? "Could not resume routine" : "Could not pause routine"
            actionErrors[id] = "\(prefix): \(error.localizedDescription)"
        }
    }

    public func runNow(target: SettingsScheduledTasksTarget, task: GoatScheduledTask) async {
        let id = key(target, task)
        guard case let .loaded(result) = states[target.id], result.canRunNow, !running.contains(id),
              task.schedule != .webhook else { return }
        running.insert(id)
        actionErrors[id] = nil
        defer { running.remove(id) }
        do {
            try await run(target.id, task.id)
            await refresh(target)
        } catch { actionErrors[id] = "Could not start routine: \(error.localizedDescription)" }
    }
}
