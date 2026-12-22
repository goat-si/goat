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

    /// Events the host replayed from before this store started (web `coordinator.ts:606-607`).
    public private(set) var replayedAttentionEventIDs: Set<String> = []
    /// The machines subscribed to now.
    public private(set) var subscribedEnvironmentIDs: Set<String> = []

    /// What the tab's organize prompts and sheets show (`ThreadsOrganizeMount`).
    var groupPrompt: ThreadGroupPrompt?
    var groupTitleDraft = ""
    var parentPickerThread: ThreadSummary?
    var isArrangePresented = false

    @ObservationIgnored private let startedAt: Date
    @ObservationIgnored private var socketIDByEnv: [String: String] = [:]
    @ObservationIgnored private var namedThreadsCache: (rawIDs: Set<String>, workspace: [ThreadSummary], listed: [ThreadSummary], named: [ThreadSummary])?
    @ObservationIgnored private var groupTasksByEnv: [String: Task<Void, Never>] = [:]
    @ObservationIgnored private var groupTaskGenerationByEnv: [String: UInt64] = [:]
    @ObservationIgnored private var attentionTasksByEnv: [String: Task<Void, Never>] = [:]
    @ObservationIgnored private var attentionTaskGenerationByEnv: [String: UInt64] = [:]
    @ObservationIgnored private var attentionReducersByEnv: [String: ThreadAttentionCursorReducer] = [:]

    public init(startedAt: Date = Date()) {
        self.startedAt = startedAt
    }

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

    /// The cursor of a subscribed machine. One that dropped keeps its cursor for its next subscription.
    public func lastAttentionSequence(for environmentID: String) -> UInt64? {
        attentionServedByEnvironment[environmentID] == nil ? nil : attentionReducersByEnv[environmentID]?.lastSequence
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
        let knownAttentionEnvironments = Set(attentionTasksByEnv.keys).union(attentionServedByEnvironment.keys)
        for envID in knownAttentionEnvironments where !targetSet.contains(envID) {
            attentionTaskGenerationByEnv[envID, default: 0] &+= 1
            attentionTasksByEnv.removeValue(forKey: envID)?.cancel()
            attentionServedByEnvironment.removeValue(forKey: envID)
            // The cursor stays, so a reconnect does not replay what was already seen or dismissed.
            lastAttentionGapByEnvironment.removeValue(forKey: envID)
            rebuildAttentionEvents()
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
            if attentionTasksByEnv[envID] == nil && attentionServedByEnvironment[envID] != false {
                startAttentionSubscription(rpcs: rpcs, environmentID: envID)
            }
        }
    }

    /// Ends one machine's subscriptions and forgets its refusals, keeping its groups and attention cursor.
    private func stop(environmentID envID: String) {
        groupTaskGenerationByEnv[envID, default: 0] &+= 1
        groupTasksByEnv.removeValue(forKey: envID)?.cancel()
        groupsRefusalByEnvironment.removeValue(forKey: envID)
        groupsSupportedByEnvironment.removeValue(forKey: envID)
        attentionTaskGenerationByEnv[envID, default: 0] &+= 1
        attentionTasksByEnv.removeValue(forKey: envID)?.cancel()
        attentionServedByEnvironment.removeValue(forKey: envID)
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
        groupsSupportedByEnvironment.removeAll()
        groupsRefusalByEnvironment.removeAll()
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
        if attentionServedByEnvironment[environmentID] != true {
            attentionServedByEnvironment[environmentID] = true
            // The host sends nothing when nothing is new, so what this machine sent before it dropped comes back here.
            rebuildAttentionEvents()
        }
        attentionTasksByEnv[environmentID] = Task { @MainActor [weak self] in
            var isAnswered = false
            loop: for await event in stream {
                guard let self, !Task.isCancelled, self.attentionTaskGenerationByEnv[environmentID] == generation else { break loop }
                switch event {
                case .batch(let env, _, let incoming, let gap, _):
                    isAnswered = true
                    var reducer = self.attentionReducersByEnv[env] ?? ThreadAttentionCursorReducer()
                    let isReplay = reducer.isReplaying
                    let fresh = reducer.apply(incoming: incoming, gap: gap)
                    if isReplay { self.noteReplayed(fresh) }
                    self.attentionReducersByEnv[env] = reducer
                    if let gap {
                        self.lastAttentionGapByEnvironment[env] = gap
                    }
                    self.attentionServedByEnvironment[env] = true
                    self.rebuildAttentionEvents()
                case .refused(let env, _, _, _):
                    if !isAnswered { self.attentionServedByEnvironment[env] = false }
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

    private func noteReplayed(_ events: [ThreadAttentionEventRecord]) {
        let startedAtMs = Int64(startedAt.timeIntervalSince1970 * 1000)
        let old = events.filter { (LiveGoatCoreClientFrames.parseRFC3339Ms($0.occurredAt) ?? 0) < startedAtMs }.map(\.id)
        if !old.isEmpty { replayedAttentionEventIDs.formUnion(old) }
    }

    /// The thread an opened event is about. The event goes only after the lookup, which finds threads by what names them.
    func takeThread(of event: ThreadAttentionEventRecord, from named: @autoclosure () -> [ThreadSummary]) -> ThreadSummary? {
        let match = named().first { $0.id == event.scopedThreadID }
        dismissAttention(through: event)
        return match
    }

    /// Dismisses an event and the older ones of its thread, which would otherwise take its place in the strip.
    func dismissAttention(through event: ThreadAttentionEventRecord) {
        guard var reducer = attentionReducersByEnv[event.environmentID] else { return }
        for older in reducer.events where older.threadID == event.threadID && older.sequence <= event.sequence {
            reducer.dismiss(eventID: older.id)
        }
        attentionReducersByEnv[event.environmentID] = reducer
        rebuildAttentionEvents()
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

    func createGroup(title: String, with thread: ThreadSummary?, environmentID: String, client: any GoatCoreClientProtocol) async {
        let projectID = thread.flatMap { thread in
            Self.route(of: thread, client: client).nodeID == nil && !thread.projectID.isEmpty ? thread.projectID : nil
        }
        guard let created = await createManualGroup(title: title, projectID: projectID, threads: thread.map { [$0] } ?? [],
                                                    environmentID: environmentID, client: client), let thread else { return }
        await leaveOtherGroups(thread, keeping: created.groupID, client: client)
    }

    private func leaveOtherGroups(_ thread: ThreadSummary, keeping groupID: String, client: any GoatCoreClientProtocol) async {
        for group in allGroups where group.groupID != groupID && group.isManualPersonGroup && Self.member(for: thread, in: group, client: client) != nil {
            await setThreadMembership(thread: thread, in: group, included: false, client: client)
        }
    }

    func promptForNewGroup(environmentID: String, thread: ThreadSummary?) {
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

    /// The threads that groups and attention events name, out of every thread the phone knows. The list the tab draws
    /// leaves out other machines, later pages and folded bot work, and those still need their thread's state.
    func namedThreads(workspace: [ThreadSummary], listed: [ThreadSummary]) -> [ThreadSummary] {
        var rawIDs = Set(attentionEvents.map(\.threadID))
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

    private func rebuildAttentionEvents() {
        let events = attentionReducersByEnv
            .filter { attentionServedByEnvironment[$0.key] != nil }
            .flatMap(\.value.events)
            .sorted { lhs, rhs in
                if lhs.occurredAt != rhs.occurredAt { return lhs.occurredAt > rhs.occurredAt }
                return lhs.sequence > rhs.sequence
            }
        if attentionEvents != events { attentionEvents = events }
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

    /// Resolves live thread group sections against `threads`, scoped by current machine & project filters. `listed` is the
    /// list the tab draws, whose project options are already worked out.
    public func resolvedThreadGroupSections(threads: [ThreadSummary], listed: [ThreadSummary]? = nil) -> [ResolvedThreadGroupSection] {
        let groups = groupsAndAttention.allGroups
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

    /// Starts or updates `subscribe_thread_groups` and `subscribe_attention` streams for connected machines.
    public func syncThreadGroupsAndAttention(
        client: any GoatCoreClientProtocol,
        connectedMachineIDs: [String]
    ) {
        groupsAndAttention.syncSubscriptions(client: client, environmentIDs: connectedMachineIDs)
    }
}
