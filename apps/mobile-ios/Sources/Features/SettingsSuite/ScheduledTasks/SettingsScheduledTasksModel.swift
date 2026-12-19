import Foundation
import Observation

/// RN SettingsScheduledTasksRouteScreen.tsx:208-334,1202-1405 and OperationalRoutinesSection.tsx:40-115.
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

public struct SettingsScheduledTaskPendingDelete: Equatable {
    public let target: SettingsScheduledTasksTarget
    public let task: GoatScheduledTask
    public var title: String { "Delete task?" }
    public var message: String { task.title }
    public var confirmLabel: String { "Delete" }
    public var cancelLabel: String { "Cancel" }
}

public struct SettingsScheduledTaskAlertError: Equatable {
    public let title: String
    public let message: String
}

@MainActor @Observable
public final class SettingsScheduledTasksModel {
    public private(set) var states: [String: SettingsScheduledTasksState] = [:]
    public private(set) var toggling: Set<String> = []
    public private(set) var running: Set<String> = []
    public private(set) var deleting: Set<String> = []
    public private(set) var actionErrors: [String: String] = [:]
    public var pendingDelete: SettingsScheduledTaskPendingDelete?
    public var alertError: SettingsScheduledTaskAlertError?
    public var targets: [SettingsScheduledTasksTarget]
    public var hasAvailableTargets: Bool

    @ObservationIgnored private let load: @MainActor (String) async throws -> GoatScheduledTasksResult
    @ObservationIgnored private let readRoutineCrud: @MainActor (String) async throws -> Bool?
    @ObservationIgnored private let changeEnabled: @MainActor (String, String, Bool) async throws -> Void
    @ObservationIgnored private let run: @MainActor (String, String) async throws -> Void
    @ObservationIgnored private let delete: @MainActor (String, String) async throws -> Void
    @ObservationIgnored private let canOpenRoute: @MainActor (SettingsRouteName) -> Bool
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    @ObservationIgnored private let editorStore: SettingsScheduledTaskEditorStore?

    public convenience init(
        client: any GoatCoreClientProtocol,
        targets: [SettingsScheduledTasksTarget],
        hasAvailableTargets: Bool,
        editorStore: SettingsScheduledTaskEditorStore? = nil,
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in true },
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.init(
            targets: targets,
            hasAvailableTargets: hasAvailableTargets,
            load: { try await client.loadScheduledTasks(environmentID: $0) },
            readRoutineCrud: { try await client.readHostRoutineCrud(environmentID: $0) },
            setEnabled: { try await client.setScheduledTaskEnabled(environmentID: $0, taskID: $1, enabled: $2) },
            runNow: { try await client.runScheduledTaskNow(environmentID: $0, taskID: $1) },
            deleteTask: { try await client.deleteScheduledTask(environmentID: $0, taskID: $1) },
            editorStore: editorStore,
            canOpen: canOpen,
            onOpen: onOpen
        )
    }

    init(
        targets: [SettingsScheduledTasksTarget],
        hasAvailableTargets: Bool,
        load: @escaping @MainActor (String) async throws -> GoatScheduledTasksResult,
        readRoutineCrud: @escaping @MainActor (String) async throws -> Bool? = { _ in nil },
        setEnabled: @escaping @MainActor (String, String, Bool) async throws -> Void,
        runNow: @escaping @MainActor (String, String) async throws -> Void,
        deleteTask: @escaping @MainActor (String, String) async throws -> Void = { _, _ in },
        editorStore: SettingsScheduledTaskEditorStore? = nil,
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in true },
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.load = load
        self.readRoutineCrud = readRoutineCrud
        self.changeEnabled = setEnabled
        self.run = runNow
        self.delete = deleteTask
        self.editorStore = editorStore
        self.canOpenRoute = canOpen
        self.onOpen = onOpen
        self.targets = targets
        self.hasAvailableTargets = hasAvailableTargets
    }

    public func refresh(_ target: SettingsScheduledTasksTarget) async {
        states[target.id] = .loading
        do {
            var result = try await load(target.id)
            if result.mobileRoutineCrud == nil {
                // Fail closed: any error or missing binding leaves mobileRoutineCrud as nil (operational view).
                result.mobileRoutineCrud = (try? await readRoutineCrud(target.id)) ?? nil
            }
            states[target.id] = .loaded(result)
        } catch {
            states[target.id] = .failed(error.localizedDescription)
        }
    }

    public func refreshEnvironment(id: String) async {
        guard let target = targets.first(where: { $0.id == id }) else { return }
        await refresh(target)
    }

    public func visibleTasks(_ target: SettingsScheduledTasksTarget) -> [GoatScheduledTask] {
        guard case let .loaded(result) = states[target.id] else { return [] }
        return result.tasks.filter { target.projectIDs?.contains($0.projectID) ?? true }
    }

    /// True only when the host explicitly reports `mobileRoutineCrud == true` (fail closed on nil/false).
    public func isCrudMode(_ target: SettingsScheduledTasksTarget) -> Bool {
        guard case let .loaded(result) = states[target.id] else { return false }
        return result.mobileRoutineCrud == true
    }

    public func canWrite(_ target: SettingsScheduledTasksTarget) -> Bool {
        guard case let .loaded(result) = states[target.id] else { return false }
        return result.canWrite
    }

    /// RN `canManage = canWrite && (!goat2Phone || mobileRoutineCrud === true)` (SettingsScheduledTasksRouteScreen.tsx:1229).
    public func canManage(_ target: SettingsScheduledTasksTarget) -> Bool {
        isCrudMode(target) && canWrite(target)
    }

    public var canCreate: Bool {
        canOpenRoute(.settingsScheduledTaskNew) && targets.contains(where: { canManage($0) })
    }

    public func canEditRow(_ target: SettingsScheduledTasksTarget) -> Bool {
        canManage(target) && canOpenRoute(.settingsScheduledTaskEdit)
    }

    public func canDeleteRow(_ target: SettingsScheduledTasksTarget) -> Bool {
        canManage(target)
    }

    /// RN EnvironmentTasks:1281-1285 vs OperationalRoutinesSection footer.
    public func sectionFooter(_ target: SettingsScheduledTasksTarget) -> String? {
        if isCrudMode(target) {
            return canWrite(target) ? nil : "Settings write permission is required on this device."
        }
        return "Create, edit, or delete routines on desktop."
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
    public func isDeleting(_ target: SettingsScheduledTasksTarget, _ task: GoatScheduledTask) -> Bool {
        deleting.contains(key(target, task))
    }
    public func actionError(_ target: SettingsScheduledTasksTarget, _ task: GoatScheduledTask) -> String? {
        actionErrors[key(target, task)]
    }

    private func eligibleEditorEnvironments() -> [SettingsScheduledTaskEditorEnvironment] {
        targets.compactMap { target in
            guard case let .loaded(result) = states[target.id], result.mobileRoutineCrud == true, result.canWrite else {
                return nil
            }
            return SettingsScheduledTaskEditorEnvironment(
                id: target.id,
                label: target.label,
                projects: result.projects,
                timeZone: result.timeZone
            )
        }
    }

    public func startNewTask() {
        guard canCreate, let target = targets.first(where: { canManage($0) }),
              case let .loaded(result) = states[target.id] else { return }
        editorStore?.start(
            SettingsScheduledTaskEditorSession(
                environmentID: target.id,
                environmentLabel: target.label,
                task: nil,
                projects: result.projects,
                timeZone: result.timeZone,
                mobileRoutineCrud: result.mobileRoutineCrud,
                canWrite: result.canWrite,
                availableEnvironments: eligibleEditorEnvironments()
            ),
            onDidMutate: { [weak self] envID in await self?.refreshEnvironment(id: envID) }
        )
        onOpen(SettingsRouteRequest(.settingsScheduledTaskNew))
    }

    public func startEditTask(target: SettingsScheduledTasksTarget, task: GoatScheduledTask) {
        guard canEditRow(target), case let .loaded(result) = states[target.id] else { return }
        editorStore?.start(
            SettingsScheduledTaskEditorSession(
                environmentID: target.id,
                environmentLabel: target.label,
                task: task,
                projects: result.projects,
                timeZone: result.timeZone,
                mobileRoutineCrud: result.mobileRoutineCrud,
                canWrite: result.canWrite,
                availableEnvironments: eligibleEditorEnvironments()
            ),
            onDidMutate: { [weak self] envID in await self?.refreshEnvironment(id: envID) }
        )
        onOpen(SettingsRouteRequest(.settingsScheduledTaskEdit))
    }

    public func requestDelete(target: SettingsScheduledTasksTarget, task: GoatScheduledTask) {
        guard canDeleteRow(target) else { return }
        pendingDelete = SettingsScheduledTaskPendingDelete(target: target, task: task)
    }

    public func cancelDelete() {
        pendingDelete = nil
    }

    public func confirmDelete() async {
        guard let pending = pendingDelete else { return }
        pendingDelete = nil
        let target = pending.target
        let task = pending.task
        let id = key(target, task)
        guard canDeleteRow(target), !deleting.contains(id) else { return }
        deleting.insert(id)
        defer { deleting.remove(id) }
        do {
            try await delete(target.id, task.id)
            if case var .loaded(result) = states[target.id] {
                result.tasks.removeAll { $0.id == task.id }
                states[target.id] = .loaded(result)
            }
        } catch {
            alertError = SettingsScheduledTaskAlertError(
                title: "Could not delete task",
                message: error.localizedDescription
            )
        }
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
            if isCrudMode(target) {
                alertError = SettingsScheduledTaskAlertError(
                    title: "Could not update task",
                    message: error.localizedDescription
                )
            } else {
                let prefix = enabled ? "Could not resume routine" : "Could not pause routine"
                actionErrors[id] = "\(prefix): \(error.localizedDescription)"
            }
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
        } catch {
            if isCrudMode(target) {
                alertError = SettingsScheduledTaskAlertError(
                    title: "Could not run task",
                    message: error.localizedDescription
                )
            } else {
                actionErrors[id] = "Could not start routine: \(error.localizedDescription)"
            }
        }
    }
}
