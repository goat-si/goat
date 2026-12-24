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
    private let confirmationID = UUID()
    public let target: SettingsScheduledTasksTarget
    public let task: GoatScheduledTask
    public var title: String { GoatL10n.sourceText("Delete task?") }
    public var message: String { task.title }
    public var confirmLabel: String { GoatL10n.sourceText("Delete") }
    public var cancelLabel: String { GoatL10n.sourceText("Cancel") }
}

public struct SettingsScheduledTaskAlertError: Equatable {
    public let title: String
    public let message: String
}

/// Comparable connection/capability fingerprint for one paired machine so 80 ms workspace token
/// ticks from unrelated streaming threads never trigger redundant RPC storms (`IOS-P0-1`).
struct ScheduledTasksMachineDigest: Equatable, Sendable {
    let id: String
    let label: String
    let isOnline: Bool
    let routeKind: ConnectionRouteKind?
    let permissionScopes: [SettingsMachinePermissionScope]

    init(_ record: SettingsMachineRecord) {
        self.id = record.id
        self.label = record.label
        self.isOnline = record.isOnline
        self.routeKind = record.routeKind
        self.permissionScopes = record.permissionScopes
    }
}

/// Shared capability resolver for `host_status.mobileRoutineCrud` across list, editor, and deep-link routes
/// (RN `SettingsScheduledTasksRouteScreen.tsx:228`). An explicit `false` from either source always wins.
enum ScheduledTaskCapability {
    static func resolveMobileRoutineCrud(hostFlag: Bool?, loadedFlag: Bool?) -> Bool? {
        if hostFlag == false || loadedFlag == false {
            return false
        }
        if hostFlag == true || loadedFlag == true {
            return true
        }
        return nil
    }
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
    public var targets: [SettingsScheduledTasksTarget] {
        didSet {
            for previous in oldValue where !targets.contains(previous) {
                handleDisconnect(environmentID: previous.id)
            }
        }
    }
    public var hasAvailableTargets: Bool

    @ObservationIgnored private let load: @MainActor (String) async throws -> GoatScheduledTasksResult
    @ObservationIgnored private let readRoutineCrud: (@MainActor (String) async throws -> Bool?)?
    @ObservationIgnored private let changeEnabled: @MainActor (String, String, Bool) async throws -> Void
    @ObservationIgnored private let run: @MainActor (String, String) async throws -> Void
    @ObservationIgnored private let delete: @MainActor (String, String) async throws -> Void
    @ObservationIgnored private let canOpenRoute: @MainActor (SettingsRouteName) -> Bool
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    @ObservationIgnored private let editorStore: SettingsScheduledTaskEditorStore?
    @ObservationIgnored private var refreshGenerations: [String: Int] = [:]
    @ObservationIgnored private var lastConnectionDigests: [String: ScheduledTasksMachineDigest] = [:]
    @ObservationIgnored private var inFlightEnvironments: Set<String> = []
    @ObservationIgnored private var lastFailureAtByEnv: [String: Date] = [:]
    @ObservationIgnored private var pendingDebouncedTargets: [String: SettingsScheduledTasksTarget] = [:]
    @ObservationIgnored private var pendingFlushReads: [(SettingsScheduledTasksTarget, Int)] = []
    @ObservationIgnored private var connectionDebounceTask: Task<Void, Never>?
    @ObservationIgnored private var connectionDebounceTaskID: UInt64 = 0
    @ObservationIgnored private var activeBatchTask: Task<Void, Never>?
    @ObservationIgnored var connectionDebounceNanoseconds: UInt64 = 250_000_000
    @ObservationIgnored var debounceWait: @MainActor (UInt64) async throws -> Void = { delay in
        if delay > 0 {
            try await Task.sleep(nanoseconds: delay)
        }
    }
    @ObservationIgnored var transientFailureRetryCooldownSeconds: TimeInterval = 5.0
    @ObservationIgnored static let maxConcurrentRefreshes = 4
    @ObservationIgnored var currentTargets: (@MainActor () -> [SettingsScheduledTasksTarget])?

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
        readRoutineCrud: (@MainActor (String) async throws -> Bool?)? = nil,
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

    private func nextRefreshGeneration(for environmentID: String) -> Int {
        let next = (refreshGenerations[environmentID] ?? 0) + 1
        refreshGenerations[environmentID] = next
        return next
    }

    private func dropCapabilityFailClosed(for environmentID: String) {
        if case var .loaded(result) = states[environmentID] {
            result.mobileRoutineCrud = nil
            result.canWrite = false
            result.canToggle = false
            result.canRunNow = false
            states[environmentID] = .loaded(result)
        }
        if pendingDelete?.target.id == environmentID {
            pendingDelete = nil
        }
    }

    private func hasActiveAuthorityOrPendingDelete(for environmentID: String) -> Bool {
        if pendingDelete?.target.id == environmentID { return true }
        if case let .loaded(result) = states[environmentID] {
            return result.mobileRoutineCrud != nil || result.canWrite || result.canToggle || result.canRunNow
        }
        return false
    }

    /// Immediately drops an environment to the operational view on disconnect and invalidates any in-flight refresh
    /// (RN `hostRoutineCrud.ts:65-70,87-105` — fail closed with no false settings:write denied flash).
    public func handleDisconnect(environmentID: String) {
        pendingDebouncedTargets.removeValue(forKey: environmentID)
        pendingFlushReads.removeAll { $0.0.id == environmentID }
        inFlightEnvironments.remove(environmentID)
        _ = nextRefreshGeneration(for: environmentID)
        if case .loading = states[environmentID] {
            states[environmentID] = .failed(GoatL10n.string(.errorComputerOffline))
        }
        dropCapabilityFailClosed(for: environmentID)
    }

    /// Re-reads capability and tasks on connection change; fails closed immediately before awaiting the host
    /// (RN `hostRoutineCrud.ts:65-70,87-105`).
    public func handleConnectionChange(environmentID: String, isConnected: Bool) async {
        guard isConnected else {
            handleDisconnect(environmentID: environmentID)
            return
        }
        handleDisconnect(environmentID: environmentID)
        guard let target = targets.first(where: { $0.id == environmentID }) else { return }
        await refresh(target)
    }

    /// Reconciles live machine updates with per-environment digest filtering, single-flight dedup,
    /// and starvation-free debounce so 80 ms `.goatLiveWorkspaceDidChange` churn across 21 machines
    /// never fires redundant RPC storms, starves initial/recovery loads, or fails closed on unchanged
    /// online hosts (`IOS-P0-1`).
    func connectionChanged(_ machines: [SettingsMachineRecord]) {
        let now = Date()
        let nextDigests = Dictionary(
            machines.map { ($0.id, ScheduledTasksMachineDigest($0)) },
            uniquingKeysWith: { _, latest in latest }
        )
        let knownIDs = Set(states.keys).union(lastConnectionDigests.keys)
        for id in knownIDs {
            let isNowOnline = nextDigests[id]?.isOnline ?? false
            if !isNowOnline {
                let wasOnline = lastConnectionDigests[id]?.isOnline ?? false
                if wasOnline || hasActiveAuthorityOrPendingDelete(for: id) {
                    handleDisconnect(environmentID: id)
                }
                if let next = nextDigests[id] {
                    lastConnectionDigests[id] = next
                } else {
                    lastConnectionDigests.removeValue(forKey: id)
                }
            }
        }

        var newlyQueued = false
        var anyDigestChanged = false
        for target in targets {
            guard let digest = nextDigests[target.id], digest.isOnline else { continue }
            let previous = lastConnectionDigests[target.id]
            lastConnectionDigests[target.id] = digest
            let digestChanged = (previous != nil && previous != digest)
            let isInitialUnloaded = (states[target.id] == nil && !inFlightEnvironments.contains(target.id))
            let isRecoveringFailure: Bool = {
                guard case .failed = states[target.id], !inFlightEnvironments.contains(target.id) else { return false }
                guard let failedAt = lastFailureAtByEnv[target.id] else { return true }
                return now.timeIntervalSince(failedAt) >= transientFailureRetryCooldownSeconds
            }()
            if digestChanged || isInitialUnloaded || isRecoveringFailure {
                // Single-flight & starvation guard: if an unchanged target is already debouncing or loading,
                // do not cancel/reset the debounce timer or restart the in-flight RPC.
                if !digestChanged && (inFlightEnvironments.contains(target.id) || pendingDebouncedTargets[target.id] != nil) {
                    continue
                }
                pendingDebouncedTargets[target.id] = target
                newlyQueued = true
                if digestChanged {
                    anyDigestChanged = true
                }
            }
        }

        guard newlyQueued else { return }
        // Only reset an armed debounce timer when an actual machine digest changed; otherwise let the
        // already-armed timer fire so continuous 80 ms workspace ticks can never starve initial/recovery loads.
        if connectionDebounceTask != nil && !anyDigestChanged {
            return
        }
        connectionDebounceTask?.cancel()
        connectionDebounceTaskID &+= 1
        let taskID = connectionDebounceTaskID
        let delay = connectionDebounceNanoseconds
        let wait = debounceWait
        connectionDebounceTask = Task { [weak self] in
            defer {
                if let self, self.connectionDebounceTaskID == taskID {
                    self.connectionDebounceTask = nil
                }
            }
            if delay > 0 {
                do {
                    try await wait(delay)
                } catch {
                    return
                }
            }
            guard !Task.isCancelled, let self, self.connectionDebounceTaskID == taskID else { return }
            self.connectionDebounceTask = nil
            self.flushDebouncedConnectionRefreshes()
        }
    }

    private func flushDebouncedConnectionRefreshes() {
        let queued = Array(pendingDebouncedTargets.values)
        pendingDebouncedTargets.removeAll()
        guard !queued.isEmpty else { return }
        let currentSet = Set(targets.map(\.id))
        let reads = queued
            .filter { currentSet.contains($0.id) }
            .map { ($0, beginRefresh($0)) }
        guard !reads.isEmpty else { return }
        pendingFlushReads.append(contentsOf: reads)
        guard activeBatchTask == nil else { return }
        activeBatchTask = Task { [weak self] in
            await self?.drainPendingFlushReads()
        }
    }

    private func drainPendingFlushReads() async {
        defer { activeBatchTask = nil }
        while !pendingFlushReads.isEmpty {
            let batch = pendingFlushReads
            pendingFlushReads.removeAll()
            await finishBatch(batch)
        }
    }

    func waitForPendingConnectionRefreshesForTesting() async {
        while connectionDebounceTask != nil || activeBatchTask != nil {
            if let debounce = connectionDebounceTask {
                await debounce.value
            }
            if let batch = activeBatchTask {
                await batch.value
            }
        }
    }

    public func syncConnectionStates(_ machines: [SettingsMachineRecord]) async {
        connectionDebounceTask?.cancel()
        connectionDebounceTask = nil
        connectionDebounceTaskID &+= 1
        pendingDebouncedTargets.removeAll()
        pendingFlushReads.removeAll()
        for record in machines {
            lastConnectionDigests[record.id] = ScheduledTasksMachineDigest(record)
        }
        await finishBatch(prepareConnectionRefresh(machines))
    }

    private func prepareConnectionRefresh(_ machines: [SettingsMachineRecord]) -> [(SettingsScheduledTasksTarget, Int)] {
        let online = Set(machines.filter(\.isOnline).map(\.id))
        for id in states.keys where !online.contains(id) { handleDisconnect(environmentID: id) }
        return targets.filter { online.contains($0.id) }.map { ($0, beginRefresh($0)) }
    }

    /// Allocate every generation before starting the first request. A queued child cannot
    /// revive authority after a disconnect or a newer batch.
    func refreshAll(_ selected: [SettingsScheduledTasksTarget]) async {
        await finishBatch(selected.map { ($0, beginRefresh($0)) })
    }

    private func finishBatch(_ reads: [(SettingsScheduledTasksTarget, Int)]) async {
        guard !reads.isEmpty else { return }
        let maxConcurrent = min(Self.maxConcurrentRefreshes, reads.count)
        var index = 0
        await withTaskGroup(of: Void.self) { group in
            func enqueueNext() {
                guard index < reads.count else { return }
                let (target, generation) = reads[index]
                index += 1
                group.addTask { await self.finishRefresh(target, generation: generation) }
            }
            for _ in 0..<maxConcurrent {
                enqueueNext()
            }
            for await _ in group {
                if Task.isCancelled { break }
                enqueueNext()
            }
        }
        while index < reads.count {
            let (target, generation) = reads[index]
            index += 1
            finalizeIncompleteRefreshIfCurrent(target, generation: generation)
        }
    }

    private func finalizeIncompleteRefreshIfCurrent(
        _ target: SettingsScheduledTasksTarget,
        generation: Int
    ) {
        guard refreshGenerations[target.id] == generation else { return }
        inFlightEnvironments.remove(target.id)
        if case .loading = states[target.id] {
            lastFailureAtByEnv[target.id] = Date()
            states[target.id] = .failed(GoatL10n.string(.errorRequestTimedOut))
        }
    }

    private func beginRefresh(_ target: SettingsScheduledTasksTarget) -> Int {
        let generation = nextRefreshGeneration(for: target.id)
        inFlightEnvironments.insert(target.id)
        dropCapabilityFailClosed(for: target.id)
        if case .loaded = states[target.id] { return generation }
        states[target.id] = .loading
        return generation
    }

    public func refresh(_ target: SettingsScheduledTasksTarget) async {
        guard targets.contains(target) else { return }
        await finishRefresh(target, generation: beginRefresh(target))
    }

    private func finishRefresh(_ target: SettingsScheduledTasksTarget, generation: Int) async {
        defer {
            finalizeIncompleteRefreshIfCurrent(target, generation: generation)
        }
        guard refreshGenerations[target.id] == generation, !Task.isCancelled else { return }
        do {
            var result = try await load(target.id)
            guard refreshGenerations[target.id] == generation, !Task.isCancelled else { return }
            if let readRoutineCrud {
                // Re-read host_status.mobileRoutineCrud on every refresh; explicit false always wins.
                let hostFlag = (try? await readRoutineCrud(target.id)) ?? nil
                guard refreshGenerations[target.id] == generation, !Task.isCancelled else { return }
                result.mobileRoutineCrud = ScheduledTaskCapability.resolveMobileRoutineCrud(
                    hostFlag: hostFlag,
                    loadedFlag: result.mobileRoutineCrud
                )
            }
            lastFailureAtByEnv.removeValue(forKey: target.id)
            states[target.id] = .loaded(result)
            if let pending = pendingDelete, pending.target.id == target.id, !canDeleteRow(pending.target) {
                pendingDelete = nil
            }
        } catch is CancellationError {
            return
        } catch {
            guard refreshGenerations[target.id] == generation, !Task.isCancelled else { return }
            lastFailureAtByEnv[target.id] = Date()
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
        isCurrent(target) && isCrudMode(target) && canWrite(target)
    }

    private func isCurrent(_ target: SettingsScheduledTasksTarget) -> Bool {
        targets.contains(target) && (currentTargets?().contains(target) ?? true)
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

    /// A routine an app event starts is set up on the computer. Here it can only pause or resume.
    public func canEdit(_ target: SettingsScheduledTasksTarget, _ task: GoatScheduledTask) -> Bool {
        task.appEvent == nil && canEditRow(target)
    }

    public func canDelete(_ target: SettingsScheduledTasksTarget, _ task: GoatScheduledTask) -> Bool {
        task.appEvent == nil && canDeleteRow(target)
    }

    /// RN EnvironmentTasks:1281-1285 vs OperationalRoutinesSection footer.
    public func sectionFooter(_ target: SettingsScheduledTasksTarget) -> String? {
        if isCrudMode(target) {
            return canWrite(target) ? nil : GoatL10n.sourceText("Settings write permission is required on this device.")
        }
        return GoatL10n.sourceText("Create, edit, or delete routines on desktop.")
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
            guard canManage(target), case let .loaded(result) = states[target.id] else {
                return nil
            }
            return SettingsScheduledTaskEditorEnvironment(
                id: target.id,
                label: target.label,
                projects: result.projects,
                timeZone: result.timeZone,
                bots: result.bots,
                conversations: result.conversations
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
                availableEnvironments: eligibleEditorEnvironments(),
                bots: result.bots,
                conversations: result.conversations
            ),
            onDidMutate: { [weak self] envID in await self?.refreshEnvironment(id: envID) }
        )
        onOpen(SettingsRouteRequest(.settingsScheduledTaskNew))
    }

    public func startEditTask(target: SettingsScheduledTasksTarget, task: GoatScheduledTask) {
        guard canEdit(target, task), case let .loaded(result) = states[target.id] else { return }
        editorStore?.start(
            SettingsScheduledTaskEditorSession(
                environmentID: target.id,
                environmentLabel: target.label,
                task: task,
                projects: result.projects,
                timeZone: result.timeZone,
                mobileRoutineCrud: result.mobileRoutineCrud,
                canWrite: result.canWrite,
                availableEnvironments: eligibleEditorEnvironments(),
                bots: result.bots,
                conversations: result.conversations
            ),
            onDidMutate: { [weak self] envID in await self?.refreshEnvironment(id: envID) }
        )
        onOpen(SettingsRouteRequest(.settingsScheduledTaskEdit))
    }

    public func requestDelete(target: SettingsScheduledTasksTarget, task: GoatScheduledTask) {
        guard canDelete(target, task), !isDeleting(target, task), visibleTasks(target).contains(task) else { return }
        pendingDelete = SettingsScheduledTaskPendingDelete(target: target, task: task)
    }

    public func cancelDelete() {
        pendingDelete = nil
    }

    public func confirmDelete() async {
        guard let pendingDelete else { return }
        await startDelete(pendingDelete)?.value
    }

    /// Capture the displayed confirmation synchronously, before SwiftUI dismisses the alert.
    @discardableResult
    func startDelete(_ displayed: SettingsScheduledTaskPendingDelete) -> Task<Void, Never>? {
        guard pendingDelete == displayed else { return nil }
        pendingDelete = nil
        let target = displayed.target
        let task = displayed.task
        let id = key(target, task)
        guard canDelete(target, task), let generation = refreshGenerations[target.id],
              deleting.insert(id).inserted else { return nil }
        return Task {
            defer { deleting.remove(id) }
            guard !Task.isCancelled, refreshGenerations[target.id] == generation,
                  canDeleteRow(target), visibleTasks(target).contains(task) else { return }
            await performDelete(target: target, task: task)
        }
    }

    private func performDelete(target: SettingsScheduledTasksTarget, task: GoatScheduledTask) async {
        do {
            try await delete(target.id, task.id)
            if case var .loaded(result) = states[target.id] {
                result.tasks.removeAll { $0.id == task.id }
                states[target.id] = .loaded(result)
            }
        } catch {
            alertError = SettingsScheduledTaskAlertError(
                title: GoatL10n.sourceText("Could not delete task"),
                message: error.localizedDescription
            )
        }
    }

    public func setEnabled(_ enabled: Bool, target: SettingsScheduledTasksTarget, task: GoatScheduledTask) async {
        let id = key(target, task)
        guard isCurrent(target), case let .loaded(result) = states[target.id], result.canToggle, !toggling.contains(id) else { return }
        toggling.insert(id)
        actionErrors[id] = nil
        defer { toggling.remove(id) }
        do {
            try await changeEnabled(target.id, task.id, enabled)
            await refresh(target)
        } catch {
            if isCrudMode(target) {
                alertError = SettingsScheduledTaskAlertError(
                    title: GoatL10n.sourceText("Could not update task"),
                    message: error.localizedDescription
                )
            } else {
                let prefix = enabled ? GoatL10n.sourceText("Could not resume routine") : GoatL10n.sourceText("Could not pause routine")
                actionErrors[id] = "\(prefix): \(error.localizedDescription)"
            }
        }
    }

    public func runNow(target: SettingsScheduledTasksTarget, task: GoatScheduledTask) async {
        let id = key(target, task)
        guard isCurrent(target), case let .loaded(result) = states[target.id], result.canRunNow, !running.contains(id),
              task.canStartNow else { return }
        running.insert(id)
        actionErrors[id] = nil
        defer { running.remove(id) }
        do {
            try await run(target.id, task.id)
            await refresh(target)
        } catch {
            if isCrudMode(target) {
                alertError = SettingsScheduledTaskAlertError(
                    title: GoatL10n.sourceText("Could not run task"),
                    message: error.localizedDescription
                )
            } else {
                actionErrors[id] = GoatL10n.sourceText("Could not start routine: \(error.localizedDescription)")
            }
        }
    }

    /// The thread of the routine's last run, on the computer that ran it.
    public func lastRunThread(target: SettingsScheduledTasksTarget, task: GoatScheduledTask) -> GoatThreadRef? {
        task.lastRun?.threadID.map { GoatThreadRef(environmentId: target.id, threadId: $0) }
    }
}
