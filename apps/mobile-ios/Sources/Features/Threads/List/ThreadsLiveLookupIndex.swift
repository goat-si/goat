import Foundation

extension ThreadsViewModel {
    /// Cached O(1) lookup & parent-child folding index built in ONE pass per `workspaceThreads`
    /// snapshot, storing integer indices instead of duplicating `ThreadSummary` structs and
    /// precomputing `parentByChildID`, `byScopedKey`, `nonRootActiveChildIndices`, and
    /// `botSessionThreadIDs` so `listedThreads` never rebuilds secondary 9,630-entry hash maps.
    struct LiveThreadsLookupIndex: Sendable {
        /// Quiet children of one coordinator that the list takes in. The counts cover the others.
        static let quietChildCap = 8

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
                    if !thread.isTopLevelRoot
                        && (thread.runState == .running
                            || thread.runState == .needsApproval
                            || [.approval, .input, .working, .waiting].contains(thread.status)) {
                        nonRootChildren.append(offset)
                    }
                    if !thread.isTopLevelRoot && thread.unreadCount > 0 {
                        unreadNonRoots.append(offset)
                    }
                    if thread.sideChatOfThreadID == nil && !thread.isHiddenLineageChild {
                        candidateIDs.insert(thread.id)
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

            var childrenMap: [String: [Int]] = [:]
            var parentMap: [String: String] = [:]
            for link in ThreadListPartition.parentLinks(threads) {
                guard let childOffset = idxMap[link.childID] else { continue }
                parentMap[link.childID] = link.parentID
                childrenMap[link.parentID, default: []].append(childOffset)
            }
            self.parentByChildID = parentMap
            self.childrenByParentID = childrenMap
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
        /// quiet finished children stop at `quietChildCap`, while all urgent, unseen and selected-path children stay, so
        /// Priority lift and unread clear stay exact. The sheet of a group lists the others.
        func lazyFoldableDescendants(
            of roots: [ThreadSummary],
            selectedThreadID: String?,
            lifecycle: ThreadListLifecycleSnapshot,
            hiddenThreadIDs: Set<String> = []
        ) -> (descendants: [ThreadSummary], rollups: [String: ThreadLauncherCountRollup]) {
            guard !roots.isEmpty else { return ([], [:]) }

            guard !childrenByParentID.isEmpty else { return ([], [:]) }

            var selectedPathIDs = Set<String>()
            if let selectedThreadID {
                selectedPathIDs.insert(selectedThreadID)
                var cursorID = parentByChildID[selectedThreadID]
                while let parentID = cursorID, selectedPathIDs.insert(parentID).inserted {
                    cursorID = parentByChildID[parentID]
                }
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

            /// As the shared core lifts (RN `launchFold.ts:226`): remote `delegate_task`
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

            // Propagate urgency upward along `parentByChildID` in O((active + unread) * depth) so an idle
            // depth-1 child hosting a running/attention/unread depth-2+ grandchild survives caps
            // while respecting RN attention-only lift for remote `delegate_task` children (P2-1).
            var propagatedRollupRankByID: [String: Int] = [:]
            var keepAliveAncestors = Set<String>()
            func propagateUpward(from startOffset: Int) {
                let child = sourceThreads[startOffset]
                guard !hiddenThreadIDs.contains(child.id), parentByChildID[child.id] != nil else { return }
                let rawRank = ownUrgencyRank(child)
                guard rawRank < 3 else { return }
                var visited = Set<String>([child.id])
                var currentChild = child
                var currentLift = propagatedLiftRank(of: child, rawRank: rawRank)
                var ancestor = parentByChildID[child.id]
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
                    ancestor = parentByChildID[parentID]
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
                guard let rawChildOffsets = childrenByParentID[parentID] else { continue }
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
                // A pinned or detached thread has no parent link, so it is not in these counts.
                rollups[parentID] = ThreadLauncherCountRollup(
                    totalCards: childOffsets.count,
                    runningCards: running,
                    needsYouCards: attention,
                    includesPinnedOrDetached: false
                )

                let cap = Self.quietChildCap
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
