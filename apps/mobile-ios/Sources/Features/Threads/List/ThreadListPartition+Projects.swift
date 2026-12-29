import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The project view as the person left it, and what the computers said about it.
struct ThreadProjectView: Sendable, Equatable {
    var facts = ProjectSectionFacts()
    var fill = MainListGroupFills()
    /// Nil until the person, or a long list, closed one.
    var closedKeys: Set<String>?
    /// How many quiet threads each open project lists.
    var limits: [String: Int] = [:]
    /// An older computer has more threads than it sent.
    var hasUnloadedPages = false
}

/// The name of a project over its threads.
public struct ThreadProjectHeaderModel: Sendable, Equatable {
    let key: String
    /// Nil for the threads without a project.
    let label: String?
    /// The machine or the path, which tells sections of the same name apart.
    let note: String?
    let count: Int
    /// More threads may belong here than the phone holds yet.
    let isAtLeast: Bool
    /// What waits, runs and has news in it.
    let counts: LaunchedGroupCounts
    let isExpanded: Bool
    let groupIDs: [FfiFillGroupId]
}

/// The last row of an open project that has more threads.
public struct ThreadProjectMoreModel: Sendable, Equatable {
    let key: String
    let paging: ThreadListPaging
    /// The computers hold back more of it.
    let canFill: Bool
    let groupIDs: [FfiFillGroupId]
}

/// What the rest of the list needs to know of the projects.
struct ThreadProjectsState: Sendable, Equatable {
    var closedKeys: Set<String> = []
    /// A project says itself that its threads did not come.
    var showsFailure = false
    /// The computers hold back threads whose project nobody knows yet.
    var hasMoreOutside = false
}

/// How far the groups of the main list were read.
struct MainListGroupFills: Sendable, Equatable {
    struct Group: Sendable, Equatable { let id: FfiFillGroupId, machineID: String, row: FfiMainGroup, state: FfiFillState, isStale: Bool }
    var groups: [Group] = []
    /// The machines whose threads come group by group, and those of them that named every group under no thread.
    var machines: Set<String> = [], topLevel: Set<String> = []
    var isLoading = false
}

extension ThreadListPartition {
    /// With more projects than this, a long list starts with only the first ones open (web ThreadSidebarProjectsView.tsx).
    private static let openAtFirst = 3, longList = 30

    /// A busy thread is listed first, and also while its project is closed.
    struct ProjectThread { let thread: ThreadSummary, isBusy: Bool, counts: LaunchedGroupCounts }

    struct ProjectBlock { let header: ThreadProjectHeaderModel, rows: [ProjectThread], more: ThreadProjectMoreModel?, hasFailed: Bool }

    static func projectThread(_ thread: ThreadSummary, life: ThreadListLifecycle, lift: LaunchLift?, isQuiet: Bool, canSettle: Bool) -> ProjectThread {
        let rank = liftedPriorityRank(priorityRank(thread, lifecycle: life, settled: life.settled, heldSettled: nil), lift: lift)
        let needsYou = rank == 0 || thread.status == .request
        let isRunning = !needsYou && (rank == 1 || thread.status == .working || thread.status == .waiting)
        let isUnread = thread.unreadCount > 0 || life.isMarkedUnread || lift == .unseen
        return ProjectThread(
            thread: thread, isBusy: needsYou || isRunning || (!isQuiet && !isUnread && canSettle),
            counts: LaunchedGroupCounts(total: 1, running: isRunning ? 1 : 0, needsYou: needsYou ? 1 : 0, unread: isUnread ? 1 : 0)
        )
    }

    /// Pinned and snoozed threads stand outside the projects. Nil while nothing is known of the projects.
    static func projectBlocks(
        _ input: ThreadListPartitionInput, view: ThreadProjectView, threads: [ProjectThread], pinned: [ThreadSummary], snoozed: [ThreadSummary],
        selectedRootID: String?
    ) -> (blocks: [ProjectBlock], state: ThreadProjectsState)? {
        guard let rule = input.projectSectionsRule,
              !view.facts.projects.isEmpty || threads.contains(where: { $0.thread.place != nil }) else { return nil }
        let homeID = view.facts.homeID
        let order: FfiThreadOrder = input.preferences.sort == .created ? .created : .lastActivity
        let all = threads.map(\.thread)
        let sections = rule(
            view.facts.projects.map { $0.core(homeID: homeID) },
            all.map { sectionThread($0, isSnoozed: false, facts: view.facts) } + snoozed.map { sectionThread($0, isSnoozed: true, facts: view.facts) },
            Dictionary((all + snoozed).map { ($0.machineID, $0.machineName) }, uniquingKeysWith: { first, _ in first })
                .sorted { $0.key < $1.key }.map { FfiSectionMachine(nodeId: $0.key, name: $0.value) },
            .lastActivity, order
        )
        let byID = Dictionary(threads.map { ($0.thread.id, $0) }, uniquingKeysWith: { first, _ in first })
        let shown = sections.filter { isInScope($0, input: input, homeID: homeID, byID: byID) }
        let startsShort = shown.count > openAtFirst && threads.count > longList && input.projectName == nil
        let closed = view.closedKeys ?? (startsShort ? Set(shown.dropFirst(openAtFirst).map(\.key)) : [])
        let blocks = shown.map { section in
            block(section, input: input, view: view, rows: section.threadIds.compactMap { byID[$0] }, elsewhere: pinned + snoozed,
                  isOpen: !closed.contains(section.key), selectedRootID: selectedRootID)
        }
        let listed = Set(blocks.flatMap(\.header.groupIDs))
        let state = ThreadProjectsState(
            closedKeys: closed, showsFailure: blocks.contains { $0.hasFailed && $0.header.isExpanded },
            hasMoreOutside: input.projectName == nil && !view.fill.isLoading && view.fill.groups.contains {
                $0.state == .open && !$0.isStale && !listed.contains($0.id) && (input.machineID == nil || $0.machineID == input.machineID)
            }
        )
        return (blocks, state)
    }

    private static func sectionThread(_ thread: ThreadSummary, isSnoozed: Bool, facts: ProjectSectionFacts) -> FfiSectionThread {
        func ms(_ date: Date?) -> Int64? { date.map { Int64(saturating: ($0.timeIntervalSince1970 * 1000).rounded()) } }
        let place = thread.place
        var projectID = thread.projectID.isEmpty ? place?.projectID : thread.projectID
        if projectID == nil, place == nil, !thread.projectName.isEmpty {
            // A saved thread knows only the name of its project until its computer sends it.
            let named = facts.projects.filter { $0.place.machineID == thread.machineID && $0.card.title == thread.projectName }
            if named.count == 1 { projectID = named[0].place.projectID }
        }
        let checkout: FfiSectionCheckout = place?.hasCheckout != true ? .notReported : place?.mainRoot.map { .mainRoot(path: $0) } ?? .outsideRepository
        return FfiSectionThread(
            id: thread.id, nodeId: thread.machineID == facts.homeID ? nil : thread.machineID, projectId: projectID, workspaceRoot: place?.workspaceRoot,
            cwd: place?.cwd ?? "", worktreePath: place?.worktreePath, checkout: checkout, repositoryKey: place?.repositoryKey,
            rootCommitSha: place?.rootCommitSha, isPinned: false, isSnoozed: isSnoozed, createdMs: ms(thread.createdAt),
            updatedMs: ms(thread.cardUpdatedAt ?? thread.updatedAt), latestUserMessageMs: place?.latestUserMessageMs
        )
    }

    private static func members(of section: FfiProjectSection, homeID: String?) -> Set<ProjectOnMachine> {
        Set(section.projects.map { ProjectOnMachine(machineID: $0.nodeId ?? homeID ?? "", projectID: $0.projectId) })
    }

    /// The machine filter and the project filter leave out projects as they leave out threads.
    private static func isInScope(
        _ section: FfiProjectSection, input: ThreadListPartitionInput, homeID: String?, byID: [String: ProjectThread]
    ) -> Bool {
        let members = members(of: section, homeID: homeID)
        if let machineID = input.machineID, section.threadIds.isEmpty, !members.contains(where: { $0.machineID == machineID }) { return false }
        guard let key = input.projectName else { return true }
        let catalog = input.projectRepositoryCatalog
        if section.threadIds.contains(where: { byID[$0].map { catalog.matches(thread: $0.thread, selectedProjectKey: key) } == true }) { return true }
        let identity = ThreadProjectRepositoryCatalog.repositoryIdentity(fromUnifiedKey: key)
        return members.contains { member in
            "\(member.machineID):\(member.projectID)" == key
                || (identity != nil && catalog.repositoryIdentity(environmentId: member.machineID, projectId: member.projectID, cwd: nil) == identity)
        }
    }

    private static func block(
        _ section: FfiProjectSection, input: ThreadListPartitionInput, view: ThreadProjectView, rows: [ProjectThread], elsewhere: [ThreadSummary],
        isOpen: Bool, selectedRootID: String?
    ) -> ProjectBlock {
        let members = members(of: section, homeID: view.facts.homeID)
        func isInView(_ machineID: String) -> Bool { input.machineID == nil || input.machineID == machineID }
        // The threads of a folder are among those that the computer counts without a project.
        let groups = view.fill.groups.filter { group in
            guard isInView(group.machineID) else { return false }
            switch group.row.kind {
            case .project: return members.contains(ProjectOnMachine(machineID: group.machineID, projectID: group.row.projectId ?? ""))
            case .other: return section.kind != .project
            default: return false
            }
        }
        let machines = view.fill.machines.filter { machineID in
            isInView(machineID) && (section.kind != .project || members.contains { $0.machineID == machineID })
        }
        let isComplete = !view.hasUnloadedPages && machines.isSubset(of: view.fill.topLevel) && groups.allSatisfy { $0.state == .done && !$0.isStale }
        // The next threads without a project are offered once, under their own name.
        let own = section.kind == .folder ? [] : groups
        let waiting = own.contains { $0.state == .open && !$0.isStale }
        let isLoading = own.contains { $0.state == .reading } || (waiting && view.fill.isLoading)

        let limit = view.limits[section.key] ?? previewCount
        let quiet = rows.filter { !$0.isBusy }
        let listed = quiet.enumerated().filter { (isOpen && $0.offset < limit) || $0.element.thread.id == selectedRootID }.map(\.element)
        let hidden = quiet.count - listed.count
        let waits = hidden == 0, hasFailed = !isLoading && own.contains { $0.state == .failed }
        var paging = ThreadListPaging(
            hidden: hidden, loading: waits && isLoading, failed: waits && hasFailed, canShowLess: limit > previewCount && quiet.count > previewCount,
            offersMore: hidden > 0 || isLoading || hasFailed || waiting, hasUnknownMore: waits
        )
        (paging.step, paging.isAtLeast) = (pageCount, !isComplete)

        let counted = own.reduce(0) { $0 + Int(clamping: $1.row.counts.total) } - elsewhere.count { thread in
            own.contains { $0.machineID == thread.machineID && ($0.row.kind == .other ? thread.projectID.isEmpty : $0.row.projectId == thread.projectID) }
        }
        // The same number as in the header, less the rows that are on screen.
        let count = isComplete ? rows.count : max(rows.count, counted)
        paging.remaining = count - (rows.count - quiet.count) - listed.count
        let sum = rows.reduce(LaunchedGroupCounts(total: rows.count)) { sum, row in
            LaunchedGroupCounts(total: sum.total, running: sum.running + row.counts.running, needsYou: sum.needsYou + row.counts.needsYou,
                                unread: sum.unread + row.counts.unread)
        }
        let note = [section.machineName, section.pathHint].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        return ProjectBlock(
            header: ThreadProjectHeaderModel(
                key: section.key, label: section.kind == .noProject ? nil : section.label, note: note.isEmpty ? nil : note,
                count: count, isAtLeast: !isComplete, counts: sum, isExpanded: isOpen,
                groupIDs: own.map(\.id)
            ),
            rows: rows.filter(\.isBusy) + listed,
            more: isOpen && (paging.offersMore || paging.canShowLess)
                ? ThreadProjectMoreModel(key: section.key, paging: paging, canFill: waiting && !isLoading, groupIDs: own.map(\.id)) : nil,
            hasFailed: hasFailed
        )
    }
}

private extension ProjectSectionProject {
    func core(homeID: String?) -> FfiSectionProject {
        FfiSectionProject(
            nodeId: place.machineID == homeID ? nil : place.machineID, id: place.projectID, title: card.title, hasCustomTitle: card.hasCustomTitle,
            workspaceRoot: workspaceRoot, repository: card.repository, createdMs: card.createdMs, updatedMs: card.updatedMs
        )
    }
}
