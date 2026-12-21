import Foundation

extension ThreadsViewModel {
    /// Cached O(1) lookup & parent-child folding index built in ONE pass per `workspaceThreads`
    /// snapshot, storing integer indices instead of duplicating `ThreadSummary` structs and
    /// precomputing `parentByChildID`, `byScopedKey`, `nonRootActiveChildIndices`, and
    /// `botSessionThreadIDs` so `listedThreads` never rebuilds secondary 9,630-entry hash maps.
    struct LiveThreadsLookupIndex: Sendable {
        let sourceThreads: [ThreadSummary]
        let indexByID: [String: Int]
        let byScopedKey: [String: Int]
        let activeNonArchivedIndices: [Int]
        let nonRootActiveChildIndices: [Int]
        let botSessionThreadIDs: Set<String>
        let liveCandidateIDs: Set<String>
        let parentByChildID: [String: String]
        let childrenByParentID: [String: [Int]]

        init(threads: [ThreadSummary]) {
            self.sourceThreads = threads
            var idxMap: [String: Int] = [:]
            idxMap.reserveCapacity(threads.count)
            var scopedMap: [String: Int] = [:]
            scopedMap.reserveCapacity(threads.count)
            var activeIndices: [Int] = []
            var nonRootChildren: [Int] = []
            var botIDs = Set<String>()
            var liveCandidates: [ThreadSummary] = []
            liveCandidates.reserveCapacity(threads.count)
            var candidateIDs = Set<String>()
            candidateIDs.reserveCapacity(threads.count)

            for (offset, thread) in threads.enumerated() {
                if idxMap[thread.id] == nil {
                    idxMap[thread.id] = offset
                }
                if thread.botSession == true {
                    botIDs.insert(thread.id)
                }
                if !thread.isArchived {
                    let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
                    let scopedKey = HostScopedThreadID.format(environmentID: thread.machineID, threadID: rawID)
                    if scopedMap[scopedKey] == nil {
                        scopedMap[scopedKey] = offset
                    }
                    if [.approval, .input, .working, .waiting].contains(thread.status) {
                        activeIndices.append(offset)
                    }
                    if !thread.isTopLevelRoot && (thread.runState == .running || thread.runState == .needsApproval) {
                        nonRootChildren.append(offset)
                    }
                    // Exclude idle/finished hidden lineage subagents (`isHiddenLineageChild`) from foldable
                    // `liveCandidates` / `childrenByParentID` so they never fabricate phantom launch groups,
                    // while keeping ACTIVE local `parent.threadId` subagents so running grandchildren under
                    // `v 1 thread · 1 running` materialize cleanly at depth 2+.
                    if thread.sideChatOfThreadID == nil
                        && (!thread.isHiddenLineageChild || ThreadListPartition.isActiveLocalSubagent(thread)) {
                        liveCandidates.append(thread)
                        candidateIDs.insert(thread.id)
                    }
                }
            }
            self.indexByID = idxMap
            self.byScopedKey = scopedMap
            self.activeNonArchivedIndices = activeIndices
            self.nonRootActiveChildIndices = nonRootChildren
            self.botSessionThreadIDs = botIDs
            self.liveCandidateIDs = candidateIDs

            let hiddenSubagentOwners = ThreadListPartition.hiddenSubagentOwnerMap(
                from: threads,
                visibleIDs: candidateIDs
            )
            // Single-pass parent -> foldable children + child -> parent adjacency using ThreadLookupIndex.
            let lookup = ThreadListPartition.ThreadLookupIndex(
                liveCandidates,
                hiddenSubagentOwners: hiddenSubagentOwners
            )
            var childrenMap: [String: [Int]] = [:]
            var parentMap: [String: String] = [:]
            for thread in liveCandidates {
                if let parentID = lookup.resolveCandidateParentID(for: thread),
                   let childOffset = idxMap[thread.id] {
                    parentMap[thread.id] = parentID
                    childrenMap[parentID, default: []].append(childOffset)
                }
            }
            self.parentByChildID = parentMap
            self.childrenByParentID = childrenMap
        }

        func thread(for id: String) -> ThreadSummary? {
            indexByID[id].map { sourceThreads[$0] }
        }

        func rootLauncher(for child: ThreadSummary) -> ThreadSummary? {
            ThreadSummary.rootLauncher(
                for: child,
                lookupByID: { id in
                    guard let offset = indexByID[id] else { return nil }
                    let candidate = sourceThreads[offset]
                    return candidate.isArchived ? nil : candidate
                },
                lookupByScopedKey: { scoped in
                    byScopedKey[scoped].map { sourceThreads[$0] }
                }
            )
        }

        func foldableAncestors(of listed: [ThreadSummary], allowedMachineID: String?) -> [ThreadSummary] {
            guard !listed.isEmpty, !parentByChildID.isEmpty else { return [] }
            var known = Set<String>()
            known.reserveCapacity(listed.count)
            var queue: [String] = []
            queue.reserveCapacity(listed.count)
            for row in listed where known.insert(row.id).inserted {
                queue.append(row.id)
            }
            var result: [ThreadSummary] = []
            var cursor = 0
            while cursor < queue.count {
                let childID = queue[cursor]
                cursor += 1
                guard let parentID = parentByChildID[childID],
                      let parent = thread(for: parentID) else { continue }
                if let allowedMachineID, parent.machineID != allowedMachineID { continue }
                if known.insert(parent.id).inserted {
                    result.append(parent)
                    queue.append(parent.id)
                }
            }
            return result
        }

        /// Lazily materializes foldable descendants for `roots` while computing exact per-launcher
        /// `ThreadLauncherCountRollup` totals (PR #6838 + PR #6404 OPT-19):
        /// - Collapsed groups cap quiet finished children at `collapsedQuietPreviewCap` (8 dots) while
        ///   keeping all urgent/unseen/selected-path children so Priority lift and unread clear stay exact.
        /// - Expanded groups lazily materialize active-first `limit` rows (25 initial, +25 per Show more).
        func lazyFoldableDescendants(
            of roots: [ThreadSummary],
            expandedLaunchGroups: [String: Bool],
            launchGroupLimits: [String: Int],
            routeCollapsedLaunchGroups: Set<String>,
            selectedThreadID: String?,
            lifecycle: ThreadListLifecycleSnapshot,
            hiddenThreadIDs: Set<String> = []
        ) -> (descendants: [ThreadSummary], rollups: [String: ThreadLauncherCountRollup]) {
            guard !roots.isEmpty, !childrenByParentID.isEmpty else { return ([], [:]) }

            var selectedPathIDs = Set<String>()
            var selectedAncestors = Set<String>()
            if let selectedThreadID {
                selectedPathIDs.insert(selectedThreadID)
                var cursorID = parentByChildID[selectedThreadID]
                while let parentID = cursorID, selectedAncestors.insert(parentID).inserted {
                    selectedPathIDs.insert(parentID)
                    cursorID = parentByChildID[parentID]
                }
            }

            func isGroupExpanded(_ parentID: String) -> Bool {
                if selectedAncestors.contains(parentID) {
                    return !routeCollapsedLaunchGroups.contains(parentID)
                }
                return expandedLaunchGroups[parentID] == true
            }

            func ownUrgencyRank(_ thread: ThreadSummary) -> Int {
                let life = lifecycle.lifecycle(for: thread.id)
                if thread.status == .approval || thread.status == .input
                    || life.needsInput || life.hasChildAttention || thread.childCounts.needsYou > 0 {
                    return 0
                }
                if thread.status == .working || thread.status == .waiting
                    || (life.isWaiting && thread.status == .ready)
                    || life.isWorking || thread.childCounts.running > 0 {
                    return 1
                }
                if thread.unreadCount > 0 || life.isWoke || life.hasQueuedSend {
                    return 2
                }
                return 3
            }

            // Propagate urgency upward along `parentByChildID` in O(active * depth) so an idle
            // depth-1 child hosting a running/attention depth-2+ grandchild survives the 8-row
            // collapsed cap and 25-row expanded cap and lifts its root ancestor into Priority.
            var propagatedUrgencyByID: [String: Int] = [:]
            func propagateUpward(from startID: String, rank: Int) {
                guard rank < 3 else { return }
                var visited = Set<String>([startID])
                var ancestor = parentByChildID[startID]
                while let parentID = ancestor, visited.insert(parentID).inserted {
                    let prev = propagatedUrgencyByID[parentID] ?? 3
                    if rank < prev {
                        propagatedUrgencyByID[parentID] = rank
                        ancestor = parentByChildID[parentID]
                    } else {
                        break
                    }
                }
            }
            for offset in nonRootActiveChildIndices {
                let child = sourceThreads[offset]
                guard !hiddenThreadIDs.contains(child.id), parentByChildID[child.id] != nil else { continue }
                propagateUpward(from: child.id, rank: ownUrgencyRank(child))
            }
            for offset in activeNonArchivedIndices {
                let child = sourceThreads[offset]
                guard !hiddenThreadIDs.contains(child.id), parentByChildID[child.id] != nil else { continue }
                propagateUpward(from: child.id, rank: ownUrgencyRank(child))
            }
            for (threadID, life) in lifecycle.lifecycles {
                guard parentByChildID[threadID] != nil,
                      !hiddenThreadIDs.contains(threadID),
                      let offset = indexByID[threadID] else { continue }
                let rank = ownUrgencyRank(sourceThreads[offset])
                if rank < 3 || life.isWorking || life.needsInput || life.hasChildAttention || life.isWoke || life.hasQueuedSend {
                    propagateUpward(from: threadID, rank: min(rank, 2))
                }
            }

            func urgencyRank(_ thread: ThreadSummary) -> Int {
                min(ownUrgencyRank(thread), propagatedUrgencyByID[thread.id] ?? 3)
            }

            var known = Set<String>()
            known.reserveCapacity(roots.count)
            var queue: [String] = []
            queue.reserveCapacity(roots.count)
            for root in roots where known.insert(root.id).inserted {
                queue.append(root.id)
            }
            var result: [ThreadSummary] = []
            var rollups: [String: ThreadLauncherCountRollup] = [:]
            var cursor = 0
            while cursor < queue.count {
                let parentID = queue[cursor]
                cursor += 1
                guard let rawChildOffsets = childrenByParentID[parentID], !rawChildOffsets.isEmpty else { continue }
                let childOffsets: [Int] = hiddenThreadIDs.isEmpty
                    ? rawChildOffsets
                    : rawChildOffsets.filter { !hiddenThreadIDs.contains(sourceThreads[$0].id) }
                guard !childOffsets.isEmpty else { continue }

                var attention = 0
                var running = 0
                for childOffset in childOffsets {
                    let rank = urgencyRank(sourceThreads[childOffset])
                    if rank == 0 { attention += 1 }
                    else if rank == 1 { running += 1 }
                }
                // `childrenByParentID` is built from `resolveCandidateParentID`, which already excludes
                // pinned and detached rows -> set `includesPinnedOrDetached: false` (C-Gate R1 P1-1).
                rollups[parentID] = ThreadLauncherCountRollup(
                    totalCards: childOffsets.count,
                    runningCards: running,
                    needsYouCards: attention,
                    includesPinnedOrDetached: false
                )

                let expanded = isGroupExpanded(parentID)
                let cap = expanded
                    ? max(launchGroupLimits[parentID] ?? LaunchFoldConstants.page, LaunchFoldConstants.page)
                    : ThreadLaunchPageResolver.collapsedQuietPreviewCap
                let parentSettled = lifecycle.lifecycle(for: parentID).settled

                let chosenOffsets: [Int]
                if childOffsets.count <= cap {
                    chosenOffsets = childOffsets
                } else {
                    let ranked = childOffsets.sorted { lhs, rhs in
                        let lRank = urgencyRank(sourceThreads[lhs])
                        let rRank = urgencyRank(sourceThreads[rhs])
                        if lRank != rRank { return lRank < rRank }
                        let lDate = sourceThreads[lhs].updatedAt ?? .distantPast
                        let rDate = sourceThreads[rhs].updatedAt ?? .distantPast
                        if lDate != rDate { return lDate > rDate }
                        return lhs < rhs
                    }
                    var picked = Array(ranked.prefix(cap))
                    var pickedSet = Set(picked)
                    for offset in ranked.dropFirst(cap) {
                        let child = sourceThreads[offset]
                        let mustKeep = urgencyRank(child) < 3
                            || selectedPathIDs.contains(child.id)
                            || (parentSettled && !lifecycle.lifecycle(for: child.id).settled)
                        if mustKeep && pickedSet.insert(offset).inserted {
                            picked.append(offset)
                        }
                    }
                    chosenOffsets = picked
                }

                for childOffset in chosenOffsets {
                    let child = sourceThreads[childOffset]
                    if known.insert(child.id).inserted {
                        result.append(child)
                        queue.append(child.id)
                    }
                }
            }
            return (result, rollups)
        }
    }
}
