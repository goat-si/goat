import Foundation
import Observation

/// Per-`ThreadsViewModel` observable controller owning Phase 3A manual thread groups
/// (`subscribe_thread_groups` + `orchestration_change`), attached weakly so `ThreadsViewModel.swift` stays untouched.
/// Bot attention is not read here: RN draws none, and the host's `phone_alert` carries what rings on a phone.
@Observable
@MainActor
public final class ThreadGroupsStore {
    public private(set) var groupsByEnvironment: [String: [ThreadGroupRecord]] = [:]
    public private(set) var groupsSupportedByEnvironment: [String: Bool] = [:]
    public private(set) var groupsLiveByEnvironment: [String: Bool] = [:]
    public private(set) var groupsRefusalByEnvironment: [String: String] = [:]
    public private(set) var isMutatingGroup = false
    public var groupErrorMessage: String?

    /// The machines subscribed to now.
    public private(set) var subscribedEnvironmentIDs: Set<String> = []

    /// What the tab's organize prompts and sheets show (`ThreadsOrganizeMount`).
    var groupPrompt: ThreadGroupPrompt?
    var groupTitleDraft = ""
    var parentPickerThread: ThreadSummary?
    var projectMoveThread: ThreadSummary?
    var isArrangePresented = false
    /// The group whose board is open, the members being stopped, and what the last stop answered.
    var boardGroup: ThreadGroupRecord?
    var stoppingThreadIDs: Set<String> = []
    var boardMessage: String?

    @ObservationIgnored private var socketIDByEnv: [String: String] = [:]
    @ObservationIgnored private var namedThreadsCache: (rawIDs: Set<String>, workspace: [ThreadSummary], listed: [ThreadSummary], named: [ThreadSummary])?
    @ObservationIgnored private var groupTasksByEnv: [String: Task<Void, Never>] = [:]
    @ObservationIgnored private var groupTaskGenerationByEnv: [String: UInt64] = [:]

    public init() {}

    deinit {
        for task in groupTasksByEnv.values { task.cancel() }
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

    public func syncSubscriptions(
        client: any GoatCoreClientProtocol,
        environmentIDs: [String]
    ) {
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            stopAll()
            return
        }
        let targetSet = Set(environmentIDs.filter { !$0.isEmpty })
        if subscribedEnvironmentIDs != targetSet { subscribedEnvironmentIDs = targetSet }

        // Cancel removed environments.
        let knownGroupEnvironments = Set(groupTasksByEnv.keys).union(groupsByEnvironment.keys).union(groupsRefusalByEnvironment.keys)
        for envID in knownGroupEnvironments where !targetSet.contains(envID) {
            groupTaskGenerationByEnv[envID, default: 0] &+= 1
            groupTasksByEnv.removeValue(forKey: envID)?.cancel()
            groupsByEnvironment.removeValue(forKey: envID)
            groupsSupportedByEnvironment.removeValue(forKey: envID)
            groupsLiveByEnvironment.removeValue(forKey: envID)
            groupsRefusalByEnvironment.removeValue(forKey: envID)
        }

        // A reconnect opens a new socket and the host forgets the old one's subscriptions, which leaves their streams
        // silent. The machine may never read as offline in between.
        let routing = client as? any ThreadListRoutingClient
        if let routing {
            for envID in targetSet {
                guard let socketID = routing.liveSocketID(environmentID: envID) else { continue }
                if let previous = socketIDByEnv[envID], previous != socketID { stop(environmentID: envID) }
                socketIDByEnv[envID] = socketID
            }
        }

        // Start new environments. A refusal stands until the next connection.
        for envID in targetSet.sorted() where routing == nil || routing?.liveSocketID(environmentID: envID) != nil {
            if groupTasksByEnv[envID] == nil && groupsRefusalByEnvironment[envID] == nil {
                startThreadGroupsSubscription(rpcs: rpcs, environmentID: envID)
            }
        }
    }

    /// Ends one machine's subscriptions and forgets its refusals, keeping its groups.
    private func stop(environmentID envID: String) {
        groupTaskGenerationByEnv[envID, default: 0] &+= 1
        groupTasksByEnv.removeValue(forKey: envID)?.cancel()
        groupsRefusalByEnvironment.removeValue(forKey: envID)
        groupsSupportedByEnvironment.removeValue(forKey: envID)
    }

    public func stopAll() {
        for envID in Array(groupTasksByEnv.keys) {
            groupTaskGenerationByEnv[envID, default: 0] &+= 1
        }
        for task in groupTasksByEnv.values { task.cancel() }
        groupTasksByEnv.removeAll()
        groupsLiveByEnvironment.removeAll()
        groupsSupportedByEnvironment.removeAll()
        groupsRefusalByEnvironment.removeAll()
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
            var isAnswered = false
            loop: for await event in stream {
                guard let self, !Task.isCancelled, self.groupTaskGenerationByEnv[environmentID] == generation else { break loop }
                switch event {
                case .snapshot(let env, _, let incoming, let cursor, _, _):
                    isAnswered = true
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
                    // A failed read of another screen on the same socket arrives here too, because its error names no
                    // subscription. So a refusal never ends the stream, and one after a snapshot is not ours.
                    if isAnswered { continue }
                    self.groupsLiveByEnvironment[env] = false
                    if code == "not_available" || code == "unknown_frame" {
                        self.groupsSupportedByEnvironment[env] = false
                    }
                    self.groupsRefusalByEnvironment[env] = message.isEmpty ? code : message
                }
            }
            if let self, self.groupTaskGenerationByEnv[environmentID] == generation {
                if self.groupsLiveByEnvironment[environmentID] != false { self.groupsLiveByEnvironment[environmentID] = false }
                self.groupTasksByEnv.removeValue(forKey: environmentID)
            }
        }
    }

    // MARK: Organize prompts

    /// Where New group keeps a group: the selected machine, else the first one that keeps groups. Only a machine that
    /// answered the subscription counts; a relayed machine has no socket of its own and could not take the call.
    func creationEnvironmentID(selected: String?) -> String? {
        let candidates = selected.map { [$0] } ?? subscribedEnvironmentIDs.sorted()
        return candidates.first { subscribedEnvironmentIDs.contains($0) && groupsSupportedByEnvironment[$0] == true }
    }

    private static func route(of thread: ThreadSummary, client: any GoatCoreClientProtocol) -> ThreadGroupRoute {
        (client as? any ThreadListRoutingClient)?.groupRoute(threadID: thread.id)
            ?? ThreadGroupRoute(environmentID: thread.machineID, nodeID: nil, machineNodeID: nil)
    }

    /// The computer whose groups can hold the thread: the one it runs on, or for a relayed thread the one it comes through.
    func groupEnvironmentID(for thread: ThreadSummary, client: any GoatCoreClientProtocol) -> String? {
        creationEnvironmentID(selected: Self.route(of: thread, client: client).environmentID)
    }

    func groupOptions(for thread: ThreadSummary, client: any GoatCoreClientProtocol) -> [ThreadRowGroupOption] {
        guard !groupsByEnvironment.isEmpty else { return [] }
        let environmentID = groupEnvironmentID(for: thread, client: client)
        // Another computer's group is listed only while it holds the thread, so the thread can leave it.
        return allGroups.compactMap { group in
            let isMember = Self.member(for: thread, in: group, client: client) != nil
            guard isMember || group.environmentID == environmentID else { return nil }
            return ThreadRowGroupOption(groupID: group.groupID, title: group.displayTitle(locale: GoatL10n.activeLocale), isMember: isMember)
        }
    }

    /// Puts a thread in a group and takes it out of the person-made one it was in; an agent's group keeps it
    /// (web `runThreadSectionPick`).
    func move(_ thread: ThreadSummary, intoGroup groupID: String, client: any GoatCoreClientProtocol) async {
        guard let group = allGroups.first(where: { $0.groupID == groupID }),
              await setThreadMembership(thread: thread, in: group, included: true, client: client) != nil else { return }
        await leaveOtherGroups(thread, keeping: groupID, client: client)
    }

    func createGroup(title: String, with thread: ThreadSummary, environmentID: String, client: any GoatCoreClientProtocol) async {
        let projectID = Self.route(of: thread, client: client).nodeID == nil && !thread.projectID.isEmpty ? thread.projectID : nil
        guard let created = await createManualGroup(title: title, projectID: projectID, threads: [thread],
                                                    environmentID: environmentID, client: client) else { return }
        await leaveOtherGroups(thread, keeping: created.groupID, client: client)
    }

    private func leaveOtherGroups(_ thread: ThreadSummary, keeping groupID: String, client: any GoatCoreClientProtocol) async {
        for group in allGroups where group.groupID != groupID && group.isManualPersonGroup && Self.member(for: thread, in: group, client: client) != nil {
            await setThreadMembership(thread: thread, in: group, included: false, client: client)
        }
    }

    func promptForNewGroup(environmentID: String, thread: ThreadSummary) {
        groupTitleDraft = ""
        groupPrompt = .create(environmentID: environmentID, thread: thread)
    }

    func promptToRename(_ group: ThreadGroupRecord) {
        groupTitleDraft = group.title ?? ""
        groupPrompt = .rename(group)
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
            groupErrorMessage = ThreadOrganizeCopy.text("Thread groups are unavailable on this host.", "이 컴퓨터에서는 스레드 그룹을 쓸 수 없습니다.")
            return nil
        }
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanTitle.isEmpty else {
            groupErrorMessage = ThreadOrganizeCopy.text("Group title cannot be empty.", "그룹 이름을 입력하세요.")
            return nil
        }
        isMutatingGroup = true
        groupErrorMessage = nil
        defer { isMutatingGroup = false }
        let members = threads.map { thread in
            ThreadGroupMemberInputRecord(
                machineID: Self.wireMachineID(for: thread, in: environmentID, client: client),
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
            groupErrorMessage = GoatCoreError.userFacingMessage(
                for: error, fallback: ThreadOrganizeCopy.text("Could not create thread group.", "스레드 그룹을 만들 수 없습니다.")
            )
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
            groupErrorMessage = ThreadOrganizeCopy.text("Thread groups are unavailable on this host.", "이 컴퓨터에서는 스레드 그룹을 쓸 수 없습니다.")
            return nil
        }
        let cleanTitle = newTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanTitle.isEmpty else {
            groupErrorMessage = ThreadOrganizeCopy.text("Group title cannot be empty.", "그룹 이름을 입력하세요.")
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
            groupErrorMessage = GoatCoreError.userFacingMessage(
                for: error, fallback: ThreadOrganizeCopy.text("Could not rename thread group.", "스레드 그룹의 이름을 바꿀 수 없습니다.")
            )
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
            groupErrorMessage = ThreadOrganizeCopy.text("Thread groups are unavailable on this host.", "이 컴퓨터에서는 스레드 그룹을 쓸 수 없습니다.")
            return nil
        }
        isMutatingGroup = true
        groupErrorMessage = nil
        defer { isMutatingGroup = false }
        let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
        let machine = Self.wireMachineID(for: thread, in: group.environmentID, client: client)
        let addMembers = included ? [ThreadGroupMemberInputRecord(machineID: machine, threadID: rawID, role: .member)] : []
        let removeMembers = included ? [] : [ThreadGroupMemberRefRecord(machineID: Self.member(for: thread, in: group, client: client)?.machineID ?? machine, threadID: rawID)]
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
            groupErrorMessage = GoatCoreError.userFacingMessage(
                for: error, fallback: ThreadOrganizeCopy.text("Could not update group members.", "그룹에 스레드를 추가하거나 뺄 수 없습니다.")
            )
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
            groupErrorMessage = ThreadOrganizeCopy.text("Thread groups are unavailable on this host.", "이 컴퓨터에서는 스레드 그룹을 쓸 수 없습니다.")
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
            groupErrorMessage = GoatCoreError.userFacingMessage(
                for: error, fallback: ThreadOrganizeCopy.text("Could not delete thread group.", "스레드 그룹을 삭제할 수 없습니다.")
            )
            return false
        }
    }

    /// The group shown next to this one on its own computer. Another computer keeps its groups in an order of its own.
    static func neighbour(of group: ThreadGroupRecord, _ direction: ThreadListMoveDirection,
                          in shown: [ThreadGroupRecord]) -> ThreadGroupRecord? {
        let own = shown.filter { $0.environmentID == group.environmentID }
        guard let index = own.firstIndex(where: { $0.groupID == group.groupID }) else { return nil }
        let next = direction == .up ? index - 1 : index + 1
        return own.indices.contains(next) ? own[next] : nil
    }

    /// Moves the group to its shown neighbour's place in the computer's order (Web `ThreadGroupSections.tsx:55-67`).
    @discardableResult
    func moveGroup(_ group: ThreadGroupRecord, _ direction: ThreadListMoveDirection, in shown: [ThreadGroupRecord],
                   client: any GoatCoreClientProtocol) async -> Bool {
        let order = groupsByEnvironment[group.environmentID] ?? []
        guard !isMutatingGroup, let neighbour = Self.neighbour(of: group, direction, in: shown),
              let position = order.firstIndex(where: { $0.groupID == neighbour.groupID }) else { return false }
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            groupErrorMessage = ThreadOrganizeCopy.text("Thread groups are unavailable on this host.", "이 컴퓨터에서는 스레드 그룹을 쓸 수 없습니다.")
            return false
        }
        isMutatingGroup = true
        groupErrorMessage = nil
        defer { isMutatingGroup = false }
        do {
            let moved = try await rpcs.updateThreadGroup(
                environmentID: group.environmentID, groupID: group.groupID, expectedRevision: nil, title: nil,
                addMembers: [], removeMembers: [], position: UInt32(position), rollbackOnEmpty: nil
            )
            // The host numbers every group again from 0 and answers with this one only.
            var next = (groupsByEnvironment[group.environmentID] ?? []).filter { $0.groupID != moved.groupID }
            next.insert(moved, at: min(position, next.count))
            groupsByEnvironment[group.environmentID] = next.enumerated().map { $1.placed(at: UInt32($0)) }
            return true
        } catch {
            groupErrorMessage = GoatCoreError.userFacingMessage(
                for: error, fallback: ThreadOrganizeCopy.text("Could not move thread group.", "스레드 그룹을 이동할 수 없습니다.")
            )
            return false
        }
    }

    /// Stops a board member's run. A computer the phone is connected to ends it at once (`force_stop`); a relayed
    /// machine takes the ordinary stop, as on Web.
    func stopBoardMember(_ member: ThreadGroupBoard.Member, client: any GoatCoreClientProtocol,
                         refresh: @escaping @MainActor () async -> Void) async {
        guard let thread = member.thread, stoppingThreadIDs.insert(thread.id).inserted else { return }
        defer { stoppingThreadIDs.remove(thread.id) }
        do {
            if member.isRelayed {
                _ = try await client.stopThreadRun(threadID: thread.id)
            } else {
                guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
                    throw GoatCoreError.rpcFailure(message: ThreadOrganizeCopy.text(
                        "Force stop is unavailable on this host.", "이 컴퓨터에서는 강제 중지를 쓸 수 없습니다."))
                }
                let outcome = try await rpcs.forceStopThread(
                    environmentID: Self.route(of: thread, client: client).environmentID, threadID: thread.id, host: nil, runID: nil,
                    reason: "Force stopped from the thread group board"
                )
                if outcome.status == "pending" {
                    boardMessage = ThreadOrganizeCopy.text(
                        "“\(GoatThreadTitle.display(thread.title))” has not answered yet. It stops when it does.",
                        "“\(GoatThreadTitle.display(thread.title))”이(가) 아직 응답하지 않았습니다. 응답하면 중지됩니다.")
                }
            }
            await refresh()
        } catch {
            boardMessage = GoatCoreError.userFacingMessage(
                for: error, fallback: ThreadOrganizeCopy.text("Could not stop thread.", "스레드를 중지할 수 없습니다."))
        }
    }

    /// The host stores a member's machine ID as sent. Its own threads go without one, so it fills in the ID the other
    /// clients know, and another machine's go under that machine's node ID.
    private static func wireMachineID(for thread: ThreadSummary, in environmentID: String?, client: any GoatCoreClientProtocol) -> String? {
        let route = route(of: thread, client: client)
        guard let environmentID, route.environmentID != environmentID else { return route.nodeID }
        return route.machineNodeID ?? (thread.machineID.isEmpty ? nil : thread.machineID)
    }

    private static func member(for thread: ThreadSummary, in group: ThreadGroupRecord, client: any GoatCoreClientProtocol) -> ThreadGroupMemberRecord? {
        let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
        guard group.members.contains(where: { $0.threadID == rawID }) else { return nil }
        return group.member(for: thread, nodeID: wireMachineID(for: thread, in: group.environmentID, client: client))
    }

    /// The threads that groups name, out of every thread the phone knows. The list the tab draws
    /// leaves out other machines, later pages and folded bot work, and those still need their thread's state.
    func namedThreads(workspace: [ThreadSummary], listed: [ThreadSummary]) -> [ThreadSummary] {
        var rawIDs = Set<String>()
        for groups in groupsByEnvironment.values {
            for group in groups { rawIDs.formUnion(group.members.map(\.threadID)) }
        }
        guard !rawIDs.isEmpty else { return [] }
        if let cached = namedThreadsCache, cached.rawIDs == rawIDs, ThreadsViewModel.sameArray(cached.workspace, workspace),
           ThreadsViewModel.sameArray(cached.listed, listed) { return cached.named }
        var seen = Set<String>()
        var named: [ThreadSummary] = []
        for source in [workspace, listed] {
            for thread in source where rawIDs.contains(HostScopedThreadID.rawThreadID(from: thread.id)) && seen.insert(thread.id).inserted {
                named.append(thread)
            }
        }
        namedThreadsCache = (rawIDs, workspace, listed, named)
        return named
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

}

@MainActor
private enum ThreadGroupsStoreRegistry {
    private static let table = NSMapTable<ThreadsViewModel, ThreadGroupsStore>.weakToStrongObjects()

    static func store(for viewModel: ThreadsViewModel) -> ThreadGroupsStore {
        if let existing = table.object(forKey: viewModel) {
            return existing
        }
        let created = ThreadGroupsStore()
        table.setObject(created, forKey: viewModel)
        return created
    }
}

extension ThreadsViewModel {
    /// Phase 3A manual thread groups for this `ThreadsViewModel`.
    public var threadGroups: ThreadGroupsStore {
        ThreadGroupsStoreRegistry.store(for: self)
    }

    /// Resolves live thread group sections against `threads`, scoped by current machine & project filters. `listed` is the
    /// list the tab draws, whose project options are already worked out.
    public func resolvedThreadGroupSections(threads: [ThreadSummary], listed: [ThreadSummary]? = nil) -> [ResolvedThreadGroupSection] {
        let groups = threadGroups.allGroups
        guard !groups.isEmpty else { return [] }
        let projectScope = showsTerminals || selectedProjectName == nil ? nil : scopedProjectKey(in: projectOptions(from: listed ?? threads))
        return ThreadGroupResolution.resolveSections(
            groups: groups,
            threads: threads,
            machineFilter: selectedMachineID,
            projectFilter: projectScope,
            projectCatalog: projectRepositoryCatalog
        )
    }

    /// Starts or updates the `subscribe_thread_groups` streams for connected machines.
    public func syncThreadGroups(
        client: any GoatCoreClientProtocol,
        connectedMachineIDs: [String]
    ) {
        threadGroups.syncSubscriptions(client: client, environmentIDs: connectedMachineIDs)
    }
}
