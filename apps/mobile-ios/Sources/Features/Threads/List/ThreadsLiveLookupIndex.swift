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
        let unreadNonRootIndices: [Int]
        let botSessionThreadIDs: Set<String>
        let liveCandidateIDs: Set<String>
        let parentByChildID: [String: String]
        let childrenByParentID: [String: [Int]]
        /// Local `parent.threadId` subagents that were idle on `ThreadSummary` at index-build time;
        /// checked against `lifecycle` in `lazyFoldableDescendants` so lifecycle-only active subagents
        /// materialize without rebuilding the index on lifecycle refreshes (C-Gate R1 P1-4).
        let idleLocalSubagentParentByID: [String: String]

        init(threads: [ThreadSummary]) {
            self.sourceThreads = threads
            var idxMap: [String: Int] = [:]
            idxMap.reserveCapacity(threads.count)
            var scopedMap: [String: Int] = [:]
            scopedMap.reserveCapacity(threads.count)
            var activeIndices: [Int] = []
            var nonRootChildren: [Int] = []
            var unreadNonRoots: [Int] = []
            var botIDs = Set<String>()
            var liveCandidates: [ThreadSummary] = []
            liveCandidates.reserveCapacity(threads.count)
            var candidateIDs = Set<String>()
            candidateIDs.reserveCapacity(threads.count)
            var idleLocalSubs: [ThreadSummary] = []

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
                    if !thread.isTopLevelRoot
                        && (thread.runState == .running
                            || thread.runState == .needsApproval
                            || [.approval, .input, .working, .waiting].contains(thread.status)) {
                        nonRootChildren.append(offset)
                    }
                    if !thread.isTopLevelRoot && thread.unreadCount > 0 {
                        unreadNonRoots.append(offset)
                    }
                    // Exclude idle/finished hidden lineage subagents (`isHiddenLineageChild`) from foldable
                    // `liveCandidates` / `childrenByParentID` so they never fabricate phantom launch groups,
                    // while keeping ACTIVE local `parent.threadId` subagents so running grandchildren under
                    // `v 1 thread · 1 running` materialize cleanly at depth 2+.
                    if thread.sideChatOfThreadID == nil {
                        if !thread.isHiddenLineageChild || ThreadListPartition.isActiveLocalSubagent(thread) {
                            liveCandidates.append(thread)
                            candidateIDs.insert(thread.id)
                        } else if let directParent = thread.parentThreadID,
                                  !directParent.isEmpty,
                                  thread.lineageRelationship?.lowercased() == "subagent" {
                            idleLocalSubs.append(thread)
                        }
                    }
                }
            }
            self.indexByID = idxMap
            self.byScopedKey = scopedMap
            self.activeNonArchivedIndices = activeIndices
            self.nonRootActiveChildIndices = nonRootChildren
            self.unreadNonRootIndices = unreadNonRoots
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
            var idleSubParentMap: [String: String] = [:]
            if !idleLocalSubs.isEmpty {
                idleSubParentMap.reserveCapacity(idleLocalSubs.count)
                for sub in idleLocalSubs {
                    if let parentID = lookup.resolveCandidateParentID(for: sub) {
                        idleSubParentMap[sub.id] = parentID
                    }
                }
            }
            self.parentByChildID = parentMap
            self.childrenByParentID = childrenMap
            self.idleLocalSubagentParentByID = idleSubParentMap
        }

        func thread(for id: String) -> ThreadSummary? {
            indexByID[id].map { sourceThreads[$0] }
        }

        /// Matches a pager/cached `ThreadSummary` against the live workspace snapshot by exact `id` first,
        /// falling back to canonical `(machineID, rawThreadID)` so differing scoped prefixes never let stale
        /// host page rows shadow live working status.
        func thread(matching row: ThreadSummary) -> ThreadSummary? {
            if let exact = indexByID[row.id] {
                return sourceThreads[exact]
            }
            let rawID = HostScopedThreadID.rawThreadID(from: row.id)
            let scopedKey = HostScopedThreadID.format(environmentID: row.machineID, threadID: rawID)
            return byScopedKey[scopedKey].map { sourceThreads[$0] }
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
            guard !roots.isEmpty else { return ([], [:]) }

            // Dynamically admit local `parent.threadId` subagents that are active strictly via
            // `lifecycle` (`isWorking` / `needsInput` / `hasChildAttention` / `isWaiting`) without
            // rebuilding the cached index (C-Gate R1 P1-4).
            var dynamicChildrenByParent: [String: [Int]] = [:]
            var dynamicParentByChild: [String: String] = [:]
            if !idleLocalSubagentParentByID.isEmpty && !lifecycle.lifecycles.isEmpty {
                for (subID, _) in lifecycle.lifecycles {
                    guard let parentID = idleLocalSubagentParentByID[subID],
                          let offset = indexByID[subID],
                          !hiddenThreadIDs.contains(subID),
                          ThreadListPartition.isActiveLocalSubagent(sourceThreads[offset], lifecycle: lifecycle) else {
                        continue
                    }
                    dynamicParentByChild[subID] = parentID
                    dynamicChildrenByParent[parentID, default: []].append(offset)
                }
            }
            guard !childrenByParentID.isEmpty || !dynamicChildrenByParent.isEmpty else { return ([], [:]) }

            func parentOf(_ childID: String) -> String? {
                parentByChildID[childID] ?? dynamicParentByChild[childID]
            }

            var selectedPathIDs = Set<String>()
            var selectedAncestors = Set<String>()
            if let selectedThreadID {
                selectedPathIDs.insert(selectedThreadID)
                var cursorID = parentOf(selectedThreadID)
                while let parentID = cursorID, selectedAncestors.insert(parentID).inserted {
                    selectedPathIDs.insert(parentID)
                    cursorID = parentOf(parentID)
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
                if thread.unreadCount > 0 || life.isWoke || life.isMarkedUnread || life.hasQueuedSend {
                    return 2
                }
                return 3
            }

            /// Matches `foldChildren` lift rules (RN `launchFold.ts:226`): remote `delegate_task`
            /// grandchildren only lift attention (rank 0) into ancestor rollups, and local subagents
            /// never lift unseen (rank 2). Both still keep their ancestor path alive past caps.
            func propagatedLiftRank(of child: ThreadSummary, rawRank: Int) -> Int {
                guard rawRank < 3 else { return 3 }
                let isRemoteTask = child.organizedParent == .unspecified
                    && isRemoteDelegatedChild(
                        launchedByKind: child.launchOrigin?.kind ?? child.launchedBy,
                        via: child.launchOrigin?.via ?? child.launchedByVia,
                        launcherEnvironmentID: child.launchOrigin?.environmentID ?? child.launchedByEnvironmentID,
                        isSubagentLineage: child.parentThreadID != nil
                    )
                if isRemoteTask {
                    return rawRank == 0 ? 0 : 3
                }
                if child.organizedParent == .unspecified && child.parentThreadID != nil && rawRank == 2 {
                    return 3
                }
                return rawRank
            }

            // Propagate urgency upward along `parentOf` in O((active + unread) * depth) so an idle
            // depth-1 child hosting a running/attention/unread depth-2+ grandchild survives caps
            // while respecting RN attention-only lift for remote `delegate_task` children (P2-1).
            var propagatedRollupRankByID: [String: Int] = [:]
            var keepAliveAncestors = Set<String>()
            func propagateUpward(from startOffset: Int) {
                let child = sourceThreads[startOffset]
                guard !hiddenThreadIDs.contains(child.id), parentOf(child.id) != nil else { return }
                let rawRank = ownUrgencyRank(child)
                guard rawRank < 3 else { return }
                var visited = Set<String>([child.id])
                var currentChild = child
                var currentLift = propagatedLiftRank(of: child, rawRank: rawRank)
                var ancestor = parentOf(child.id)
                while let parentID = ancestor, visited.insert(parentID).inserted {
                    keepAliveAncestors.insert(parentID)
                    if currentLift < 3 {
                        let prev = propagatedRollupRankByID[parentID] ?? 3
                        if currentLift < prev {
                            propagatedRollupRankByID[parentID] = currentLift
                        }
                    }
                    guard let parentOffset = indexByID[parentID] else { break }
                    currentChild = sourceThreads[parentOffset]
                    currentLift = propagatedLiftRank(of: currentChild, rawRank: currentLift)
                    ancestor = parentOf(parentID)
                }
            }
            for offset in nonRootActiveChildIndices { propagateUpward(from: offset) }
            for offset in activeNonArchivedIndices { propagateUpward(from: offset) }
            for offset in unreadNonRootIndices { propagateUpward(from: offset) }
            for (threadID, _) in lifecycle.lifecycles {
                guard let offset = indexByID[threadID] else { continue }
                propagateUpward(from: offset)
            }

            func rollupUrgencyRank(_ thread: ThreadSummary) -> Int {
                min(ownUrgencyRank(thread), propagatedRollupRankByID[thread.id] ?? 3)
            }

            func sortUrgencyRank(_ thread: ThreadSummary) -> Int {
                let r = rollupUrgencyRank(thread)
                if r < 3 { return r }
                return keepAliveAncestors.contains(thread.id) ? 2 : 3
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
                let staticOffsets = childrenByParentID[parentID] ?? []
                let extraOffsets = dynamicChildrenByParent[parentID] ?? []
                guard !staticOffsets.isEmpty || !extraOffsets.isEmpty else { continue }
                let rawChildOffsets = extraOffsets.isEmpty ? staticOffsets : (staticOffsets + extraOffsets)
                let childOffsets: [Int] = hiddenThreadIDs.isEmpty
                    ? rawChildOffsets
                    : rawChildOffsets.filter { !hiddenThreadIDs.contains(sourceThreads[$0].id) }
                guard !childOffsets.isEmpty else { continue }

                var attention = 0
                var running = 0
                for childOffset in childOffsets {
                    let rank = rollupUrgencyRank(sourceThreads[childOffset])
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
                        let lRank = sortUrgencyRank(sourceThreads[lhs])
                        let rRank = sortUrgencyRank(sourceThreads[rhs])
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
                        let mustKeep = sortUrgencyRank(child) < 3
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
