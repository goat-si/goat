import Foundation
import Observation

/// Per-`ThreadsViewModel` observable controller owning Phase 3A manual thread groups
/// (`subscribe_thread_groups` + `orchestration_change`) and live bot attention
/// (`subscribe_attention`), attached weakly so `ThreadsViewModel.swift` stays untouched.
@Observable
@MainActor
public final class ThreadsGroupsAndAttentionStore {
    public private(set) var groupsByEnvironment: [String: [ThreadGroupRecord]] = [:]
    public private(set) var groupsSupportedByEnvironment: [String: Bool] = [:]
    public private(set) var groupsLiveByEnvironment: [String: Bool] = [:]
    public private(set) var groupsRefusalByEnvironment: [String: String] = [:]
    public private(set) var isMutatingGroup = false
    public var groupErrorMessage: String?

    public private(set) var attentionEvents: [ThreadAttentionEventRecord] = []
    public private(set) var attentionServedByEnvironment: [String: Bool] = [:]
    public private(set) var lastAttentionGapByEnvironment: [String: ThreadAttentionGapRecord] = [:]

    @ObservationIgnored private var groupTasksByEnv: [String: Task<Void, Never>] = [:]
    @ObservationIgnored private var groupTaskGenerationByEnv: [String: UInt64] = [:]
    @ObservationIgnored private var attentionTasksByEnv: [String: Task<Void, Never>] = [:]
    @ObservationIgnored private var attentionTaskGenerationByEnv: [String: UInt64] = [:]
    @ObservationIgnored private var attentionReducersByEnv: [String: ThreadAttentionCursorReducer] = [:]

    public init() {}

    deinit {
        for task in groupTasksByEnv.values { task.cancel() }
        for task in attentionTasksByEnv.values { task.cancel() }
    }

    public var allGroups: [ThreadGroupRecord] {
        groupsByEnvironment.values
            .flatMap { $0 }
            .sorted { lhs, rhs in
                if lhs.position != rhs.position { return lhs.position < rhs.position }
                if lhs.environmentID != rhs.environmentID { return lhs.environmentID < rhs.environmentID }
                return lhs.groupID < rhs.groupID
            }
    }

    public var hasLiveGroups: Bool {
        groupsLiveByEnvironment.values.contains(true)
    }

    public var unreadAttentionCount: Int {
        attentionEvents.count
    }

    public func lastAttentionSequence(for environmentID: String) -> UInt64? {
        attentionReducersByEnv[environmentID]?.lastSequence
    }

    public func syncSubscriptions(
        client: any GoatCoreClientProtocol,
        environmentIDs: [String]
    ) {
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            stopAll()
            return
        }
        let targetSet = Set(environmentIDs.filter { !$0.isEmpty })

        // Cancel removed environments.
        for envID in Array(groupTasksByEnv.keys) where !targetSet.contains(envID) {
            groupTaskGenerationByEnv[envID, default: 0] &+= 1
            groupTasksByEnv.removeValue(forKey: envID)?.cancel()
            groupsByEnvironment.removeValue(forKey: envID)
            groupsSupportedByEnvironment.removeValue(forKey: envID)
            groupsLiveByEnvironment.removeValue(forKey: envID)
            groupsRefusalByEnvironment.removeValue(forKey: envID)
        }
        for envID in Array(attentionTasksByEnv.keys) where !targetSet.contains(envID) {
            attentionTaskGenerationByEnv[envID, default: 0] &+= 1
            attentionTasksByEnv.removeValue(forKey: envID)?.cancel()
            attentionServedByEnvironment.removeValue(forKey: envID)
            attentionReducersByEnv.removeValue(forKey: envID)
            lastAttentionGapByEnvironment.removeValue(forKey: envID)
            rebuildAttentionEvents()
        }

        // Start new environments.
        for envID in targetSet.sorted() {
            if groupTasksByEnv[envID] == nil {
                startThreadGroupsSubscription(rpcs: rpcs, environmentID: envID)
            }
            if attentionTasksByEnv[envID] == nil {
                startAttentionSubscription(rpcs: rpcs, environmentID: envID)
            }
        }
    }

    public func stopAll() {
        for envID in Array(groupTasksByEnv.keys) {
            groupTaskGenerationByEnv[envID, default: 0] &+= 1
        }
        for task in groupTasksByEnv.values { task.cancel() }
        groupTasksByEnv.removeAll()
        for envID in Array(attentionTasksByEnv.keys) {
            attentionTaskGenerationByEnv[envID, default: 0] &+= 1
        }
        for task in attentionTasksByEnv.values { task.cancel() }
        attentionTasksByEnv.removeAll()
        groupsLiveByEnvironment.removeAll()
        attentionServedByEnvironment.removeAll()
    }

    public func startThreadGroupsSubscription(
        rpcs: any GoatGroupsAttentionAndExtendedRpcsProtocol,
        environmentID: String
    ) {
        let generation = groupTaskGenerationByEnv[environmentID, default: 0] &+ 1
        groupTaskGenerationByEnv[environmentID] = generation
        groupTasksByEnv[environmentID]?.cancel()
        let stream = rpcs.subscribeThreadGroups(environmentID: environmentID)
        groupTasksByEnv[environmentID] = Task { @MainActor [weak self] in
            loop: for await event in stream {
                guard let self, !Task.isCancelled, self.groupTaskGenerationByEnv[environmentID] == generation else { break loop }
                switch event {
                case .snapshot(let env, _, let incoming, let cursor, _, _):
                    let existing = self.groupsByEnvironment[env] ?? []
                    self.groupsByEnvironment[env] = ThreadGroupResolution.applyFrame(
                        existing: existing,
                        incoming: incoming,
                        cursor: cursor
                    )
                    self.groupsSupportedByEnvironment[env] = true
                    self.groupsLiveByEnvironment[env] = true
                    self.groupsRefusalByEnvironment.removeValue(forKey: env)
                case .refused(let env, _, let code, let message):
                    self.groupsLiveByEnvironment[env] = false
                    if code == "not_available" || code == "unknown_frame" {
                        self.groupsSupportedByEnvironment[env] = false
                    }
                    self.groupsRefusalByEnvironment[env] = message.isEmpty ? code : message
                    break loop
                }
            }
            if let self, self.groupTaskGenerationByEnv[environmentID] == generation {
                self.groupsLiveByEnvironment[environmentID] = false
                self.groupTasksByEnv.removeValue(forKey: environmentID)
            }
        }
    }

    public func startAttentionSubscription(
        rpcs: any GoatGroupsAttentionAndExtendedRpcsProtocol,
        environmentID: String
    ) {
        let generation = attentionTaskGenerationByEnv[environmentID, default: 0] &+ 1
        attentionTaskGenerationByEnv[environmentID] = generation
        attentionTasksByEnv[environmentID]?.cancel()
        let afterSeq = attentionReducersByEnv[environmentID]?.lastSequence
        if attentionReducersByEnv[environmentID] == nil {
            attentionReducersByEnv[environmentID] = ThreadAttentionCursorReducer(afterSequence: afterSeq)
        }
        let stream = rpcs.subscribeAttention(environmentID: environmentID, afterSequence: afterSeq)
        attentionServedByEnvironment[environmentID] = true
        attentionTasksByEnv[environmentID] = Task { @MainActor [weak self] in
            loop: for await event in stream {
                guard let self, !Task.isCancelled, self.attentionTaskGenerationByEnv[environmentID] == generation else { break loop }
                switch event {
                case .batch(let env, _, let incoming, let gap, _):
                    var reducer = self.attentionReducersByEnv[env] ?? ThreadAttentionCursorReducer()
                    _ = reducer.apply(incoming: incoming, gap: gap)
                    self.attentionReducersByEnv[env] = reducer
                    if let gap {
                        self.lastAttentionGapByEnvironment[env] = gap
                    }
                    self.attentionServedByEnvironment[env] = true
                    self.rebuildAttentionEvents()
                case .refused(let env, _, _, _):
                    self.attentionServedByEnvironment[env] = false
                    break loop
                }
            }
            if let self, self.attentionTaskGenerationByEnv[environmentID] == generation {
                self.attentionTasksByEnv.removeValue(forKey: environmentID)
            }
        }
    }

    public func dismissAttentionEvent(_ event: ThreadAttentionEventRecord) {
        var reducer = attentionReducersByEnv[event.environmentID] ?? ThreadAttentionCursorReducer()
        reducer.dismiss(eventID: event.eventID)
        attentionReducersByEnv[event.environmentID] = reducer
        rebuildAttentionEvents()
    }

    @discardableResult
    public func createManualGroup(
        title: String,
        projectID: String? = nil,
        threads: [ThreadSummary],
        environmentID: String?,
        client: any GoatCoreClientProtocol
    ) async -> ThreadGroupRecord? {
        guard !isMutatingGroup else { return nil }
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            groupErrorMessage = "Thread groups are unavailable on this host."
            return nil
        }
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanTitle.isEmpty else {
            groupErrorMessage = "Group title cannot be empty."
            return nil
        }
        isMutatingGroup = true
        groupErrorMessage = nil
        defer { isMutatingGroup = false }
        let members = threads.map { thread in
            ThreadGroupMemberInputRecord(
                machineID: thread.machineID.isEmpty ? nil : thread.machineID,
                threadID: HostScopedThreadID.rawThreadID(from: thread.id),
                role: .member
            )
        }
        do {
            let created = try await rpcs.createThreadGroup(
                environmentID: environmentID,
                title: cleanTitle,
                projectID: projectID,
                members: members,
                rollbackOnEmpty: false
            )
            upsertLocalGroup(created)
            return created
        } catch {
            groupErrorMessage = GoatCoreError.userFacingMessage(for: error, fallback: "Could not create thread group.")
            return nil
        }
    }

    @discardableResult
    public func renameGroup(
        _ group: ThreadGroupRecord,
        newTitle: String,
        client: any GoatCoreClientProtocol
    ) async -> ThreadGroupRecord? {
        guard !isMutatingGroup else { return nil }
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            groupErrorMessage = "Thread groups are unavailable on this host."
            return nil
        }
        let cleanTitle = newTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanTitle.isEmpty else {
            groupErrorMessage = "Group title cannot be empty."
            return nil
        }
        isMutatingGroup = true
        groupErrorMessage = nil
        defer { isMutatingGroup = false }
        do {
            let updated = try await rpcs.updateThreadGroup(
                environmentID: group.environmentID,
                groupID: group.groupID,
                expectedRevision: group.revision,
                title: cleanTitle,
                addMembers: [],
                removeMembers: [],
                position: nil,
                rollbackOnEmpty: nil
            )
            upsertLocalGroup(updated)
            return updated
        } catch {
            groupErrorMessage = GoatCoreError.userFacingMessage(for: error, fallback: "Could not rename thread group.")
            return nil
        }
    }

    @discardableResult
    public func setThreadMembership(
        thread: ThreadSummary,
        in group: ThreadGroupRecord,
        included: Bool,
        client: any GoatCoreClientProtocol
    ) async -> ThreadGroupRecord? {
        guard !isMutatingGroup else { return nil }
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            groupErrorMessage = "Thread groups are unavailable on this host."
            return nil
        }
        isMutatingGroup = true
        groupErrorMessage = nil
        defer { isMutatingGroup = false }
        let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
        let machine = thread.machineID.isEmpty ? nil : thread.machineID
        let addMembers = included ? [ThreadGroupMemberInputRecord(machineID: machine, threadID: rawID, role: .member)] : []
        let removeMembers = included ? [] : [ThreadGroupMemberRefRecord(machineID: machine, threadID: rawID)]
        do {
            let updated = try await rpcs.updateThreadGroup(
                environmentID: group.environmentID,
                groupID: group.groupID,
                expectedRevision: group.revision,
                title: nil,
                addMembers: addMembers,
                removeMembers: removeMembers,
                position: nil,
                rollbackOnEmpty: nil
            )
            upsertLocalGroup(updated)
            return updated
        } catch {
            groupErrorMessage = GoatCoreError.userFacingMessage(for: error, fallback: "Could not update group members.")
            return nil
        }
    }

    @discardableResult
    public func deleteGroup(
        _ group: ThreadGroupRecord,
        client: any GoatCoreClientProtocol
    ) async -> Bool {
        guard !isMutatingGroup else { return false }
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            groupErrorMessage = "Thread groups are unavailable on this host."
            return false
        }
        isMutatingGroup = true
        groupErrorMessage = nil
        defer { isMutatingGroup = false }
        do {
            let outcome = try await rpcs.deleteThreadGroup(
                environmentID: group.environmentID,
                groupID: group.groupID,
                expectedRevision: group.revision
            )
            groupsByEnvironment[group.environmentID]?.removeAll { $0.groupID == group.groupID }
            return outcome.deleted
        } catch {
            groupErrorMessage = GoatCoreError.userFacingMessage(for: error, fallback: "Could not delete thread group.")
            return false
        }
    }

    private func upsertLocalGroup(_ group: ThreadGroupRecord) {
        var list = groupsByEnvironment[group.environmentID] ?? []
        if let idx = list.firstIndex(where: { $0.groupID == group.groupID }) {
            list[idx] = group
        } else {
            list.append(group)
        }
        groupsByEnvironment[group.environmentID] = list.sorted { lhs, rhs in
            if lhs.position != rhs.position { return lhs.position < rhs.position }
            return lhs.groupID < rhs.groupID
        }
    }

    private func rebuildAttentionEvents() {
        attentionEvents = attentionReducersByEnv.values
            .flatMap(\.events)
            .sorted { lhs, rhs in
                if lhs.occurredAt != rhs.occurredAt { return lhs.occurredAt > rhs.occurredAt }
                return lhs.sequence > rhs.sequence
            }
    }
}

@MainActor
private enum ThreadsGroupsStoreRegistry {
    private static let table = NSMapTable<ThreadsViewModel, ThreadsGroupsAndAttentionStore>.weakToStrongObjects()

    static func store(for viewModel: ThreadsViewModel) -> ThreadsGroupsAndAttentionStore {
        if let existing = table.object(forKey: viewModel) {
            return existing
        }
        let created = ThreadsGroupsAndAttentionStore()
        table.setObject(created, forKey: viewModel)
        return created
    }
}

extension ThreadsViewModel {
    /// Phase 3A manual thread groups and live attention state for this `ThreadsViewModel`.
    public var groupsAndAttention: ThreadsGroupsAndAttentionStore {
        ThreadsGroupsStoreRegistry.store(for: self)
    }

    /// Resolves live thread group sections against `threads`, scoped by current machine & project filters.
    public func resolvedThreadGroupSections(threads: [ThreadSummary]) -> [ResolvedThreadGroupSection] {
        let projectScope = showsTerminals ? nil : scopedProjectKey(in: projectOptions(from: threads))
        return ThreadGroupResolution.resolveSections(
            groups: groupsAndAttention.allGroups,
            threads: threads,
            machineFilter: selectedMachineID,
            projectFilter: projectScope,
            projectCatalog: projectRepositoryCatalog
        )
    }

    /// Starts or updates `subscribe_thread_groups` and `subscribe_attention` streams for connected machines.
    public func syncThreadGroupsAndAttention(
        client: any GoatCoreClientProtocol,
        connectedMachineIDs: [String]
    ) {
        groupsAndAttention.syncSubscriptions(client: client, environmentIDs: connectedMachineIDs)
    }
}
