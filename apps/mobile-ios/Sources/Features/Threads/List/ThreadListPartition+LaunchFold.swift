import Foundation

extension ThreadListPartition {

    // MARK: - O(N) Single-Pass Parent-Child Folding

    /// True when a local `parent.threadId` subagent (`task.create` / `thread.start`) is actively
    /// running, waiting, requesting user attention, or hosting an active nested child, so it folds
    /// cleanly under its parent row instead of leaving an empty void under `v 1 thread · 1 running`.
    /// Idle/finished local subagents stay hidden so they never fabricate phantom groups or inflate
    /// launched-child totals (Build 17 C-Gate R1 P0-1).
    static func isActiveLocalSubagent(
        _ thread: ThreadSummary,
        lifecycle: ThreadListLifecycleSnapshot = .empty
    ) -> Bool {
        guard thread.sideChatOfThreadID == nil,
              let directParent = thread.parentThreadID,
              !directParent.isEmpty,
              thread.lineageRelationship?.lowercased() == "subagent" else {
            return false
        }
        if [.approval, .input, .working, .waiting].contains(thread.status)
            || thread.childCounts.running > 0
            || thread.childCounts.needsYou > 0 {
            return true
        }
        let life = lifecycle.lifecycle(for: thread.id)
        return life.isWorking
            || (life.isWaiting && thread.status == .ready)
            || life.needsInput
            || life.hasChildAttention
    }

    /// Maps each hidden idle local subagent (`"machineID\0rawID"`) to its parent (`"machineID\0rawParentID"`)
    /// so threads launched by a hidden subagent fold under that subagent's first visible owner row
    /// (RN `launchFold.ts:116-143` `resolveRow` parity).
    static func hiddenSubagentOwnerMap(
        from allThreads: [ThreadSummary],
        visibleIDs: Set<String>
    ) -> [String: String] {
        var owners: [String: String] = [:]
        for thread in allThreads where !thread.isArchived && thread.sideChatOfThreadID == nil {
            guard !visibleIDs.contains(thread.id),
                  thread.lineageRelationship?.lowercased() == "subagent" else { continue }
            let rawParent = thread.parentThreadID ?? thread.lineageParentThreadID
            guard let rawParent, !rawParent.isEmpty else { continue }
            let ownKey = "\(thread.machineID)\u{0000}\(HostScopedThreadID.rawThreadID(from: thread.id))"
            let parentEnv = HostScopedThreadID.environmentID(from: rawParent) ?? thread.machineID
            let parentKey = "\(parentEnv)\u{0000}\(HostScopedThreadID.rawThreadID(from: rawParent))"
            if ownKey != parentKey {
                owners[ownKey] = parentKey
            }
        }
        return owners
    }

    struct ThreadLookupIndex {
        let byID: [String: ThreadSummary]
        let byMachineAndRaw: [String: String]
        /// Maps raw thread ID -> unique scoped thread ID, or `nil` when ambiguous across machines.
        let uniqueIDByRaw: [String: String?]
        /// Maps hidden subagent `"machineID\0rawID"` -> parent `"machineID\0rawParentID"`.
        let hiddenSubagentOwners: [String: String]
        /// Maps raw hidden subagent ID -> unique `"machineID\0rawID"` key, or `nil` when ambiguous.
        let uniqueHiddenKeyByRaw: [String: String?]

        init(_ threads: [ThreadSummary], hiddenSubagentOwners: [String: String] = [:]) {
            var idMap: [String: ThreadSummary] = [:]
            idMap.reserveCapacity(threads.count)
            var machineRawMap: [String: String] = [:]
            machineRawMap.reserveCapacity(threads.count)
            var rawMap: [String: String?] = [:]
            rawMap.reserveCapacity(threads.count)
            for thread in threads {
                idMap[thread.id] = thread
                let raw = HostScopedThreadID.rawThreadID(from: thread.id)
                let mk = "\(thread.machineID)\u{0000}\(raw)"
                if machineRawMap[mk] == nil {
                    machineRawMap[mk] = thread.id
                }
                if let existing = rawMap[raw] {
                    if existing != thread.id {
                        rawMap[raw] = .some(nil)
                    }
                } else {
                    rawMap[raw] = .some(thread.id)
                }
            }
            var hiddenRawMap: [String: String?] = [:]
            if !hiddenSubagentOwners.isEmpty {
                hiddenRawMap.reserveCapacity(hiddenSubagentOwners.count)
                for hiddenKey in hiddenSubagentOwners.keys {
                    guard let sep = hiddenKey.firstIndex(of: "\u{0000}") else { continue }
                    let raw = String(hiddenKey[hiddenKey.index(after: sep)...])
                    if let existing = hiddenRawMap[raw] {
                        if existing != hiddenKey {
                            hiddenRawMap[raw] = .some(nil)
                        }
                    } else {
                        hiddenRawMap[raw] = .some(hiddenKey)
                    }
                }
            }
            self.byID = idMap
            self.byMachineAndRaw = machineRawMap
            self.uniqueIDByRaw = rawMap
            self.hiddenSubagentOwners = hiddenSubagentOwners
            self.uniqueHiddenKeyByRaw = hiddenRawMap
        }

        func resolveCandidateParentID(for thread: ThreadSummary) -> String? {
            guard !thread.isPinned else { return nil }
            switch thread.organizedParent {
            case .detached:
                return nil
            case .parent(let targetRaw):
                let normalizedRaw = HostScopedThreadID.rawThreadID(from: targetRaw)
                return resolveSameMachine(machineID: thread.machineID, rawID: normalizedRaw, excluding: thread.id)
            case .unspecified:
                break
            }
            return resolveNaturalLauncherParentID(for: thread, respectPinned: true)
        }

        /// Resolves the natural launcher parent ignoring `isPinned` and `.detached` so unfolded children
        /// (pinned, detached, or escaped from snoozed/settled parents) can be subtracted from rollups
        /// and `launch_pages` totals without double-counting (RN `unfoldedSummary`, PR #6838).
        func resolveNaturalLauncherParentID(for thread: ThreadSummary) -> String? {
            resolveNaturalLauncherParentID(for: thread, respectPinned: false)
        }

        private func resolveNaturalLauncherParentID(for thread: ThreadSummary, respectPinned: Bool) -> String? {
            let pinnedFlag = respectPinned ? thread.isPinned : false
            if let origin = thread.launchOrigin {
                let isSubagent = thread.parentThreadID != nil
                if foldsUnderLauncherRow(
                    launchedByKind: origin.kind,
                    via: origin.via,
                    launcherEnvironmentID: origin.environmentID,
                    isSubagentLineage: isSubagent,
                    pinned: pinnedFlag
                ) {
                    let rawOriginID = HostScopedThreadID.rawThreadID(from: origin.threadID)
                    let targetEnv = nonEmpty(origin.environmentID) ?? HostScopedThreadID.environmentID(from: origin.threadID)
                    return resolveLauncherTarget(
                        preferredMachineID: targetEnv,
                        fallbackMachineID: thread.machineID,
                        rawID: rawOriginID,
                        excluding: thread.id,
                        walkHiddenOwners: true
                    )
                }
            } else if let launchedBy = thread.launchedBy,
                      let parentRaw = thread.lineageParentThreadID,
                      !parentRaw.isEmpty,
                      foldsUnderLauncherRow(
                          launchedByKind: launchedBy,
                          via: thread.launchedByVia,
                          launcherEnvironmentID: thread.launchedByEnvironmentID,
                          isSubagentLineage: thread.parentThreadID != nil || thread.lineageRelationship?.lowercased() == "subagent",
                          pinned: pinnedFlag
                      ) {
                let rawParentID = HostScopedThreadID.rawThreadID(from: parentRaw)
                let targetEnv = nonEmpty(thread.launchedByEnvironmentID) ?? HostScopedThreadID.environmentID(from: parentRaw)
                return resolveLauncherTarget(
                    preferredMachineID: targetEnv,
                    fallbackMachineID: thread.machineID,
                    rawID: rawParentID,
                    excluding: thread.id,
                    walkHiddenOwners: true
                )
            }

            // Local `parent.threadId` child threads (`task.create` / `thread.start`) collapse cleanly
            // under their parent row whenever that parent is present. Forks (`lineageRelationship == "fork"`,
            // `parentThreadID == nil`) never fold.
            if let directParent = thread.parentThreadID, !directParent.isEmpty {
                let rawParentID = HostScopedThreadID.rawThreadID(from: directParent)
                let targetEnv = HostScopedThreadID.environmentID(from: directParent)
                return resolveLauncherTarget(
                    preferredMachineID: targetEnv,
                    fallbackMachineID: thread.machineID,
                    rawID: rawParentID,
                    excluding: thread.id,
                    walkHiddenOwners: true
                )
            }
            return nil
        }

        private func nonEmpty(_ value: String?) -> String? {
            guard let value, !value.isEmpty else { return nil }
            return value
        }

        private func resolveLauncherTarget(
            preferredMachineID: String?,
            fallbackMachineID: String,
            rawID: String,
            excluding selfID: String,
            walkHiddenOwners: Bool
        ) -> String? {
            let primaryMachine = preferredMachineID ?? fallbackMachineID
            if let exact = resolveSameMachine(machineID: primaryMachine, rawID: rawID, excluding: selfID) {
                return exact
            }
            if preferredMachineID != nil,
               let local = resolveSameMachine(machineID: fallbackMachineID, rawID: rawID, excluding: selfID) {
                return local
            }
            // Cross-host `launchedBy` may omit `environmentId` (null) or carry a local nodeId that differs
            // from the transport environmentId; match unambiguous parent thread ID across the fleet.
            if let unique = uniqueIDByRaw[rawID] ?? nil, unique != selfID {
                return unique
            }
            guard walkHiddenOwners, !hiddenSubagentOwners.isEmpty else { return nil }
            let startKey: String?
            let preferredHiddenKey = "\(primaryMachine)\u{0000}\(rawID)"
            if hiddenSubagentOwners[preferredHiddenKey] != nil {
                startKey = preferredHiddenKey
            } else if preferredMachineID != nil,
                      hiddenSubagentOwners["\(fallbackMachineID)\u{0000}\(rawID)"] != nil {
                startKey = "\(fallbackMachineID)\u{0000}\(rawID)"
            } else {
                startKey = uniqueHiddenKeyByRaw[rawID] ?? nil
            }
            guard let initial = startKey else { return nil }
            var visited = Set<String>([initial])
            var cursor = hiddenSubagentOwners[initial]
            while let key = cursor {
                if let match = byMachineAndRaw[key], match != selfID {
                    return match
                }
                guard visited.insert(key).inserted else { return nil }
                cursor = hiddenSubagentOwners[key]
            }
            return nil
        }

        private func resolveSameMachine(machineID: String, rawID: String, excluding selfID: String) -> String? {
            if let direct = byID[rawID], direct.id != selfID, direct.machineID == machineID {
                return direct.id
            }
            if let match = byMachineAndRaw["\(machineID)\u{0000}\(rawID)"], match != selfID {
                return match
            }
            return nil
        }
    }

    static func joinFoldableDescendants(
        scoped: [ThreadSummary],
        allLive: [ThreadSummary],
        hasScopeFilter: Bool,
        hiddenSubagentOwners: [String: String] = [:]
    ) -> (listed: [ThreadSummary], joinedIDs: Set<String>) {
        guard hasScopeFilter, !scoped.isEmpty, allLive.count > scoped.count else {
            return (scoped, [])
        }
        let allIndex = ThreadLookupIndex(allLive, hiddenSubagentOwners: hiddenSubagentOwners)
        var childrenByParent: [String: [ThreadSummary]] = [:]
        for thread in allLive {
            if let parentID = allIndex.resolveCandidateParentID(for: thread) {
                childrenByParent[parentID, default: []].append(thread)
            }
        }
        guard !childrenByParent.isEmpty else { return (scoped, []) }

        var listed = scoped
        var listedSet = Set(scoped.map(\.id))
        var joinedIDs = Set<String>()
        var queue = scoped.map(\.id)
        var cursor = 0
        while cursor < queue.count {
            let parentID = queue[cursor]
            cursor += 1
            guard let kids = childrenByParent[parentID] else { continue }
            for child in kids where listedSet.insert(child.id).inserted {
                joinedIDs.insert(child.id)
                listed.append(child)
                queue.append(child.id)
            }
        }
        return (listed, joinedIDs)
    }

    static func foldChildren(
        listed: [ThreadSummary],
        state: (ThreadSummary) -> (snoozed: Bool, settled: Bool, caps: ThreadListCapabilities),
        lifecycle: ThreadListLifecycleSnapshot,
        hiddenSubagentOwners: [String: String] = [:]
    ) -> FoldResult {
        guard !listed.isEmpty else {
            return FoldResult(
                roots: [],
                childrenByParentID: [:],
                parentByChildID: [:],
                liftByID: [:],
                stateByID: [:],
                unseenChildIDs: [],
                unfoldedByParentID: [:],
                unfoldedEscapedByParentID: [:]
            )
        }
        let index = ThreadLookupIndex(listed, hiddenSubagentOwners: hiddenSubagentOwners)
        var positionByID: [String: Int] = [:]
        positionByID.reserveCapacity(listed.count)
        for (offset, thread) in listed.enumerated() {
            positionByID[thread.id] = offset
        }

        // Pass 1: O(N) candidate parent mapping
        var candidateParent: [String: String] = [:]
        for thread in listed {
            if let parentID = index.resolveCandidateParentID(for: thread) {
                candidateParent[thread.id] = parentID
            }
        }

        // Fast path: no parent-child edges at all -> still check pinned/detached unfolded children for rollup accuracy.
        guard !candidateParent.isEmpty else {
            var unfolded: [String: ThreadLauncherUnfoldedSummary] = [:]
            for thread in listed {
                guard let naturalParent = index.resolveNaturalLauncherParentID(for: thread) else { continue }
                var entry = unfolded[naturalParent] ?? .zero
                entry.total += 1
                let life = lifecycle.lifecycle(for: thread.id)
                if thread.status == .approval || thread.status == .input || life.needsInput || life.hasChildAttention {
                    entry.attention += 1
                } else if thread.status == .working || thread.status == .waiting
                    || (life.isWaiting && thread.status == .ready) || life.isWorking {
                    entry.running += 1
                }
                unfolded[naturalParent] = entry
            }
            return FoldResult(
                roots: listed,
                childrenByParentID: [:],
                parentByChildID: [:],
                liftByID: [:],
                stateByID: [:],
                unseenChildIDs: [],
                unfoldedByParentID: unfolded,
                unfoldedEscapedByParentID: [:]
            )
        }

        // Pass 2: O(N) cycle detection — any thread on a cycle stays a top-level root.
        var walked = Set<String>()
        walked.reserveCapacity(candidateParent.count)
        var onLoop = Set<String>()
        for start in candidateParent.keys where !walked.contains(start) {
            var path: [String] = []
            var onPath = Set<String>()
            var current: String? = start
            while let key = current, !onPath.contains(key), !walked.contains(key) {
                path.append(key)
                onPath.insert(key)
                current = candidateParent[key]
            }
            if let cycleEntry = current, onPath.contains(cycleEntry),
               let idx = path.firstIndex(of: cycleEntry) {
                for key in path[idx...] {
                    onLoop.insert(key)
                }
            }
            for key in path {
                walked.insert(key)
            }
        }
        for key in onLoop {
            candidateParent.removeValue(forKey: key)
        }

        // Pass 3: O(N) adjacency lists
        var candidateChildren: [String: [String]] = [:]
        for (childID, parentID) in candidateParent {
            candidateChildren[parentID, default: []].append(childID)
        }

        // Pass 4: O(N) bottom-up lift & staysFoldedUnderLauncher decision
        var parentByChildID: [String: String] = [:]
        var liftByID: [String: LaunchLift] = [:]
        var stateByID: [String: LaunchChildState] = [:]
        var unseenChildIDs = Set<String>()
        stateByID.reserveCapacity(listed.count)

        func ownLift(of thread: ThreadSummary, canFold: Bool, snoozed: Bool) -> LaunchLift? {
            let life = lifecycle.lifecycle(for: thread.id)
            if thread.status == .approval { return .approval }
            if thread.status == .input || life.needsInput { return .input }
            if life.hasChildAttention { return .approval }
            if thread.status == .working || thread.status == .waiting
                || (life.isWaiting && thread.status == .ready) || life.isWorking {
                return .working
            }
            if canFold && !snoozed && (thread.unreadCount > 0 || life.isWoke) {
                return .unseen
            }
            return nil
        }

        func decide(_ id: String) -> LaunchLift? {
            guard let thread = index.byID[id] else { return nil }
            let parentState = state(thread)
            var below: LaunchLift?
            if let kids = candidateChildren[id] {
                for childID in kids {
                    guard let child = index.byID[childID] else { continue }
                    let childLift = decide(childID)
                    let childState = state(child)
                    let isRemoteTask = child.organizedParent == .unspecified
                        && isRemoteDelegatedChild(
                            launchedByKind: child.launchOrigin?.kind ?? child.launchedBy,
                            via: child.launchOrigin?.via ?? child.launchedByVia,
                            launcherEnvironmentID: child.launchOrigin?.environmentID ?? child.launchedByEnvironmentID,
                            isSubagentLineage: child.parentThreadID != nil
                        )
                    // C-Gate P1-3 + Build 12 Bug C.3: local `parent.threadId` subagents are never individually
                    // read or settled; settling their parent keeps finished workers folded under it, AND an
                    // unread finished local subagent (`.unseen`) must NEVER lift a settled/idle parent into Priority.
                    let isLocalSubagent = child.organizedParent == .unspecified
                        && child.parentThreadID != nil
                    let effectiveLift: LaunchLift? = if isRemoteTask {
                        (childLift == .approval || childLift == .input) ? childLift : nil
                    } else if isLocalSubagent {
                        (childLift == .unseen) ? nil : childLift
                    } else {
                        childLift
                    }
                    if isRemoteTask || isLocalSubagent {
                        unseenChildIDs.remove(childID)
                    }
                    let stays = staysFoldedUnderLauncher(
                        childLift: effectiveLift,
                        childSettled: isRemoteTask || isLocalSubagent || childState.settled,
                        launcherSnoozed: parentState.snoozed,
                        launcherSettled: parentState.settled
                    )
                    guard stays else { continue }
                    parentByChildID[childID] = id
                    below = moreUrgentLaunchLift(below, effectiveLift)
                }
            }
            if let below {
                liftByID[id] = below
            }
            let own = ownLift(of: thread, canFold: candidateParent[id] != nil, snoozed: parentState.snoozed)
            if own == .unseen {
                unseenChildIDs.insert(id)
            }
            let combined = moreUrgentLaunchLift(own, below)
            stateByID[id] = launchStateOfLift(combined)
            return combined
        }

        for thread in listed where candidateParent[thread.id] == nil {
            _ = decide(thread.id)
        }

        // Pass 5: O(N) grouping + per-group sort (attention -> working -> finished, newest first)
        var grouped: [String: [ThreadSummary]] = [:]
        for (childID, parentID) in parentByChildID {
            if let child = index.byID[childID] {
                grouped[parentID, default: []].append(child)
            }
        }
        func childStateRank(_ id: String) -> Int {
            switch stateByID[id] ?? .finished {
            case .attention: return 0
            case .working: return 1
            case .finished: return 2
            }
        }
        var childrenByParentID: [String: [ThreadSummary]] = [:]
        childrenByParentID.reserveCapacity(grouped.count)
        for (parentID, siblings) in grouped {
            if siblings.count < 2 {
                childrenByParentID[parentID] = siblings
            } else {
                childrenByParentID[parentID] = siblings.sorted { lhs, rhs in
                    let lRank = childStateRank(lhs.id)
                    let rRank = childStateRank(rhs.id)
                    if lRank != rRank { return lRank < rRank }
                    let lDate = lhs.updatedAt ?? .distantPast
                    let rDate = rhs.updatedAt ?? .distantPast
                    if lDate != rDate { return lDate > rDate }
                    return (positionByID[lhs.id] ?? .max) < (positionByID[rhs.id] ?? .max)
                }
            }
        }

        let roots = listed.filter { parentByChildID[$0.id] == nil }
        let foldedUnseen = unseenChildIDs.filter { parentByChildID[$0] != nil }
        var unfoldedByParentID: [String: ThreadLauncherUnfoldedSummary] = [:]
        var unfoldedEscapedByParentID: [String: ThreadLauncherUnfoldedSummary] = [:]
        for thread in roots {
            let childState = stateByID[thread.id] ?? .finished
            if let naturalParent = index.resolveNaturalLauncherParentID(for: thread) {
                var entry = unfoldedByParentID[naturalParent] ?? .zero
                entry.total += 1
                switch childState {
                case .attention: entry.attention += 1
                case .working: entry.running += 1
                case .finished: break
                }
                unfoldedByParentID[naturalParent] = entry
            }
            if let escapedParent = candidateParent[thread.id] {
                var escaped = unfoldedEscapedByParentID[escapedParent] ?? .zero
                escaped.total += 1
                switch childState {
                case .attention: escaped.attention += 1
                case .working: escaped.running += 1
                case .finished: break
                }
                unfoldedEscapedByParentID[escapedParent] = escaped
            }
        }
        return FoldResult(
            roots: roots,
            childrenByParentID: childrenByParentID,
            parentByChildID: parentByChildID,
            liftByID: liftByID,
            stateByID: stateByID,
            unseenChildIDs: foldedUnseen,
            unfoldedByParentID: unfoldedByParentID,
            unfoldedEscapedByParentID: unfoldedEscapedByParentID
        )
    }

    static func collectFoldedUnseenIDs(under parentID: String, fold: FoldResult) -> [String] {
        var found: [String] = []
        var queue = [parentID]
        var cursor = 0
        while cursor < queue.count {
            let current = queue[cursor]
            cursor += 1
            for child in fold.childrenByParentID[current] ?? [] {
                if fold.unseenChildIDs.contains(child.id) {
                    found.append(child.id)
                }
                queue.append(child.id)
            }
        }
        return found
    }

    /// Resolves foldable descendants in `candidates` whose ancestor is already present in `roots` via O(N) BFS
    /// (used by `ThreadsViewModel.listedThreads` so orphaned/detached children never bypass host pagination).
    static func collectFoldableDescendants(
        of roots: [ThreadSummary],
        from candidates: [ThreadSummary],
        lifecycle: ThreadListLifecycleSnapshot = .empty
    ) -> [ThreadSummary] {
        guard !roots.isEmpty, !candidates.isEmpty else { return [] }
        let liveCandidates = candidates.filter { !$0.isArchived && $0.sideChatOfThreadID == nil }
        var combined: [ThreadSummary] = roots
        var seenCombined = Set(roots.map(\.id))
        for thread in liveCandidates where seenCombined.insert(thread.id).inserted {
            combined.append(thread)
        }
        let visibleCombined = combined.filter { !$0.isHiddenLineageChild || isActiveLocalSubagent($0, lifecycle: lifecycle) }
        let hiddenOwners = hiddenSubagentOwnerMap(from: combined, visibleIDs: Set(visibleCombined.map(\.id)))
        let index = ThreadLookupIndex(visibleCombined, hiddenSubagentOwners: hiddenOwners)
        var childrenByParent: [String: [ThreadSummary]] = [:]
        for thread in liveCandidates {
            if let parentID = index.resolveCandidateParentID(for: thread) {
                childrenByParent[parentID, default: []].append(thread)
            }
        }
        guard !childrenByParent.isEmpty else { return [] }
        var known = Set(roots.map(\.id))
        var result: [ThreadSummary] = []
        var queue = roots.map(\.id)
        var cursor = 0
        while cursor < queue.count {
            let parentID = queue[cursor]
            cursor += 1
            for child in childrenByParent[parentID] ?? [] where known.insert(child.id).inserted {
                result.append(child)
                queue.append(child.id)
            }
        }
        return result
    }

    /// Resolves missing launcher/parent ancestors in `candidates` for any child thread already in `listed`
    /// so active cross-host child lanes fold under their parent instead of leaking into top-level Priority
    /// when host pagination truncated the parent row.
    static func collectFoldableAncestors(
        of listed: [ThreadSummary],
        from candidates: [ThreadSummary],
        allowedMachineID: String? = nil
    ) -> [ThreadSummary] {
        guard !listed.isEmpty, !candidates.isEmpty else { return [] }
        let liveCandidates = candidates.filter { !$0.isArchived && $0.sideChatOfThreadID == nil }
        var combined: [ThreadSummary] = listed
        var seenCombined = Set(listed.map(\.id))
        for thread in liveCandidates where seenCombined.insert(thread.id).inserted {
            combined.append(thread)
        }
        let visibleCombined = combined.filter { !$0.isHiddenLineageChild || isActiveLocalSubagent($0) }
        let hiddenOwners = hiddenSubagentOwnerMap(from: combined, visibleIDs: Set(visibleCombined.map(\.id)))
        let index = ThreadLookupIndex(visibleCombined, hiddenSubagentOwners: hiddenOwners)
        var known = Set(listed.map(\.id))
        var result: [ThreadSummary] = []
        var queue = listed
        var cursor = 0
        while cursor < queue.count {
            let child = queue[cursor]
            cursor += 1
            guard let parentID = index.resolveCandidateParentID(for: child),
                  let parent = index.byID[parentID] else { continue }
            if let allowedMachineID, parent.machineID != allowedMachineID { continue }
            if known.insert(parent.id).inserted {
                result.append(parent)
                queue.append(parent)
            }
        }
        return result
    }

    static func ancestorIDs(of threadID: String?, parentByChildID: [String: String]) -> [String] {
        guard let threadID else { return [] }
        var ancestors: [String] = []
        var visited = Set<String>([threadID])
        var current = parentByChildID[threadID]
        while let parent = current, visited.insert(parent).inserted {
            ancestors.append(parent)
            current = parentByChildID[parent]
        }
        return ancestors
    }

    /// RN `projectThreadWindow`: ordinary idle roots (unread Priority rows and active rows) and, with the Settled
    /// shelf open, ordinary settled roots share `limit` rows in host order; the selected row always shows.
    static func window(
        unread: [ThreadSummary], active: [ThreadSummary], settled: [ThreadSummary], expanded: Bool, limit: Int,
        order: [ThreadSummary], isSelected: (ThreadSummary) -> Bool, isOrdinary: (ThreadSummary) -> Bool
    ) -> (hidden: Set<String>, hiddenIdle: Int, idleCount: Int) {
        let position = Dictionary(order.enumerated().map { ($0.element.id, $0.offset) }, uniquingKeysWith: { first, _ in first })
        let idle = (unread + active).filter(isOrdinary)
        let candidates = (expanded ? idle + settled.filter(isOrdinary) : idle)
            .sorted { (position[$0.id] ?? .max) < (position[$1.id] ?? .max) }
        let hidden = Set(candidates.dropFirst(max(0, limit)).filter { !isSelected($0) }.map(\.id))
        return (hidden, idle.filter { hidden.contains($0.id) }.count, idle.count)
    }

    /// Searching lists every match flat, each row keeping its shelf's look (`threadListV2.ts:567-610`).
    static func searchLayout(
        scoped: [ThreadSummary],
        query: String,
        input: ThreadListPartitionInput,
        section: (ThreadSummary) -> Section,
        hasAny: Bool
    ) -> ThreadListLayout {
        // `scoped` is the host's search page. RN ranks that page with the command palette's scoring, typos included,
        // keeps the page when the scoring matches nothing, and lists threads matched only by their messages after
        // the ranked rows in the host's order (`threadListV2.ts:556-568,621-670`).
        let ranked = ThreadsSearchRanking.rank(scoped, query: query, now: input.now)
        var seen = Set(ranked.map(\.id))
        let results = ranked.isEmpty ? scoped : ranked + scoped.filter { seen.insert($0.id).inserted }
        let items: [ThreadListItem] = results.map { thread in
            let kind = section(thread)
            let slim: Bool
            let snoozed: Bool
            var pinned = thread.isPinned
            switch kind {
            case .snoozed: slim = true; snoozed = true; pinned = false
            case .settled: slim = true; snoozed = false; pinned = false
            default: slim = false; snoozed = false
            }
            return .row(ThreadListRowModel(
                thread: thread,
                lifecycle: input.lifecycle.lifecycle(for: thread.id),
                variant: slim ? .slim : .card,
                snoozed: snoozed,
                pinned: pinned,
                canMoveUp: false,
                canMoveDown: false
            ))
        }
        return ThreadListLayout(
            items: items,
            priorityThreadIDs: [],
            workingCount: 0,
            snoozedCount: 0,
            settledCount: 0,
            hiddenSettledCount: 0,
            hiddenIdleCount: 0,
            idleCount: 0,
            hasAnyThreads: hasAny,
            launchRouteAncestorIDs: [],
            launchRevealParentIDs: [],
            foldedUnseenByParentID: [:]
        )
    }
}
