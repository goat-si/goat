import Foundation

/// Projection cache, O(1) indexes, and incremental post upsert helpers for `ThreadBoardViewModel`.
extension ThreadBoardViewModel {
    func restorePreviousOrIdle(_ previous: ThreadBoardSnapshot?) {
        if let previous {
            commitFullSnapshot(previous)
        } else {
            clearProjections()
            loadState = .idle
        }
    }

    func commitFullSnapshot(_ incoming: ThreadBoardSnapshot) {
        let uniquePosts = ThreadBoardAttention.linked(
            Self.deduplicateLatest(incoming.posts), members: Self.deduplicateLatest(incoming.members)
        )
        let normalizedPosts: [ThreadBoardPost]
        if Self.isSortedAscending(uniquePosts) {
            normalizedPosts = uniquePosts
        } else {
            normalizedPosts = uniquePosts.sorted(by: Self.isPostOrderedBefore)
        }
        let uniqueMembers = Self.deduplicateLatest(incoming.members)
        let uniqueOutcomes = Self.deduplicateLatest(incoming.outcomes)
        let normalizedSnapshot = incoming.with(
            outcomes: uniqueOutcomes,
            members: uniqueMembers,
            posts: normalizedPosts
        )
        lastLoadedSnapshot = normalizedSnapshot
        loadState = .loaded(normalizedSnapshot)

        if selectedChannel != "all", !normalizedSnapshot.channels.contains(selectedChannel) {
            isRebuildingProjections = true
            selectedChannel = "all"
            isRebuildingProjections = false
        }

        rebuildAllProjections(from: normalizedSnapshot, preSortedPosts: normalizedPosts)
    }

    func clearProjections() {
        sortedPosts = []
        postIndexByID = [:]
        postBySeq = [:]
        filteredIndexByID = [:]
        activeMemberByID = [:]
        cachedFilterCounts = [.all: 0, .urgent: 0, .unresolved: 0, .resolved: 0]
        activeMembers = []
        visibleMembers = []
        visibleComposerRecipients = []
        visibleOutcomes = []
        channelTabs = []
        urgentEscalations = []
        actionableAttentionCount = 0
        staleAttention = []
        filteredPosts = []
        visiblePosts = []
    }

    func rebuildAllProjections(
        from snapshot: ThreadBoardSnapshot,
        preSortedPosts: [ThreadBoardPost]
    ) {
        sortedPosts = preSortedPosts

        var byID: [String: Int] = [:]
        byID.reserveCapacity(preSortedPosts.count)
        var bySeq: [Int: ThreadBoardPost] = [:]
        bySeq.reserveCapacity(preSortedPosts.count)
        var urgentsAsc: [ThreadBoardPost] = []
        var actionable = 0

        for (index, post) in preSortedPosts.enumerated() {
            byID[post.id] = index
            bySeq[post.seq] = post
            if Self.isUnresolvedUrgent(post) {
                urgentsAsc.append(post)
            }
            if Self.isActionableAttention(post) {
                actionable += 1
            }
        }
        postIndexByID = byID
        postBySeq = bySeq
        urgentEscalations = urgentsAsc.reversed()
        actionableAttentionCount = actionable
        staleAttention = preSortedPosts.filter(\.isStaleAttention)

        // Prioritize active members: needsYou -> working -> remaining active (preserving relative order).
        var needsYouMembers: [ThreadBoardMember] = []
        var workingMembers: [ThreadBoardMember] = []
        var otherActiveMembers: [ThreadBoardMember] = []
        var activeMap: [String: ThreadBoardMember] = [:]
        activeMap.reserveCapacity(snapshot.members.count)
        for member in snapshot.members where member.isActive {
            activeMap[member.id] = member
            switch member.status {
            case .needsYou: needsYouMembers.append(member)
            case .working: workingMembers.append(member)
            case .waiting, .done, .muted, .departed: otherActiveMembers.append(member)
            }
        }
        var orderedMembers: [ThreadBoardMember] = []
        orderedMembers.reserveCapacity(needsYouMembers.count + workingMembers.count + otherActiveMembers.count)
        orderedMembers.append(contentsOf: needsYouMembers)
        orderedMembers.append(contentsOf: workingMembers)
        orderedMembers.append(contentsOf: otherActiveMembers)
        activeMemberByID = activeMap
        activeMembers = orderedMembers

        var seenChannels: Set<String> = ["main", "all"]
        var extraChannels: [String] = []
        for channel in snapshot.channels where !channel.isEmpty {
            if seenChannels.insert(channel).inserted {
                extraChannels.append(channel)
            }
        }
        channelTabs = extraChannels.isEmpty ? [] : (["all", "main"] + extraChannels)

        rebuildOutcomeProjection(outcomes: snapshot.outcomes)
        rebuildVisibleMembersProjection()
        rebuildComposerRecipientsProjection()
        rebuildChannelAndFilterProjections()
    }

    func rebuildOutcomeProjection(outcomes: [ThreadBoardOutcome]? = nil) {
        let source = outcomes ?? snapshot?.outcomes ?? []
        visibleOutcomes = isOutcomesExpanded ? source : Array(source.prefix(Self.defaultVisibleOutcomeLimit))
    }

    func rebuildVisibleMembersProjection() {
        let limit = max(Self.defaultVisibleMemberLimit, visibleMemberLimit)
        if activeMembers.count <= limit {
            visibleMembers = activeMembers
        } else {
            visibleMembers = Array(activeMembers.prefix(limit))
        }
    }

    func rebuildComposerRecipientsProjection() {
        let limit = max(Self.defaultComposerRecipientLimit, composerRecipientLimit)
        if activeMembers.count <= limit {
            visibleComposerRecipients = activeMembers
            return
        }
        var result = Array(activeMembers.prefix(limit))
        if let targetID = draft.targetMemberID,
           let target = activeMemberByID[targetID],
           !result.contains(where: { $0.id == targetID }) {
            result.append(target)
        }
        visibleComposerRecipients = result
    }

    func rebuildChannelAndFilterProjections() {
        var counts: [ThreadBoardFilter: Int] = [.all: 0, .urgent: 0, .unresolved: 0, .resolved: 0]
        var filtered: [ThreadBoardPost] = []
        var filteredByID: [String: Int] = [:]
        filtered.reserveCapacity(sortedPosts.count)
        filteredByID.reserveCapacity(sortedPosts.count)

        let channel = selectedChannel
        let filter = selectedFilter
        for post in sortedPosts {
            guard channel == "all" || post.channel == channel else { continue }
            counts[.all, default: 0] += 1
            if Self.matches(post, filter: .urgent) { counts[.urgent, default: 0] += 1 }
            if Self.matches(post, filter: .unresolved) { counts[.unresolved, default: 0] += 1 }
            if Self.matches(post, filter: .resolved) { counts[.resolved, default: 0] += 1 }
            if Self.matches(post, filter: filter) {
                filteredByID[post.id] = filtered.count
                filtered.append(post)
            }
        }
        cachedFilterCounts = counts
        filteredPosts = filtered
        filteredIndexByID = filteredByID
        rebuildVisiblePostsSlice()
    }

    func rebuildFilteredPostsProjection() {
        let channel = selectedChannel
        let filter = selectedFilter
        var filtered: [ThreadBoardPost] = []
        var filteredByID: [String: Int] = [:]
        filtered.reserveCapacity(cachedFilterCounts[filter] ?? 0)
        for post in sortedPosts {
            guard channel == "all" || post.channel == channel else { continue }
            if Self.matches(post, filter: filter) {
                filteredByID[post.id] = filtered.count
                filtered.append(post)
            }
        }
        filteredPosts = filtered
        filteredIndexByID = filteredByID
        rebuildVisiblePostsSlice()
    }

    func rebuildVisiblePostsSlice() {
        let limit = max(Self.defaultVisiblePostLimit, visiblePostLimit)
        if filteredPosts.count <= limit {
            visiblePosts = filteredPosts
        } else {
            visiblePosts = Array(filteredPosts.suffix(limit))
        }
    }

    // MARK: - Incremental O(1) Post Upsert

    /// Adds or replaces a post. A done post, a question or an urgent post can change what other posts of the board mean,
    /// so those are judged again.
    func upsertPost(_ incoming: ThreadBoardPost) {
        var post = incoming
        if let parent = post.replyToEventID.flatMap({ postIndexByID[$0] }) { post.replyToSeq = sortedPosts[parent].seq }
        insertPost(post)
        guard ThreadBoardAttention.affectsOthers(post), postIndexByID[post.id] != nil,
              let current = snapshot ?? lastLoadedSnapshot, current.threadID == threadID else { return }
        let linked = ThreadBoardAttention.linked(sortedPosts, members: current.members)
        guard linked != sortedPosts else {
            staleAttention = sortedPosts.filter(\.isStaleAttention)
            return
        }
        let updated = current.with(posts: linked)
        lastLoadedSnapshot = updated
        if case .loaded = loadState { loadState = .loaded(updated) }
        rebuildAllProjections(from: updated, preSortedPosts: linked)
    }

    private func insertPost(_ post: ThreadBoardPost) {
        switch loadState {
        case .idle, .failed:
            return
        case .loading, .loaded:
            break
        }
        guard let current = snapshot ?? lastLoadedSnapshot, current.threadID == threadID else { return }

        if let existingIndex = postIndexByID[post.id], existingIndex < sortedPosts.count {
            let oldPost = sortedPosts[existingIndex]
            if oldPost == post {
                return
            }
            if oldPost.seq == post.seq {
                // O(1) in-place replacement (most common mutation: resolve/edit).
                sortedPosts[existingIndex] = post
                postBySeq[post.seq] = post
                applyCounterDeltas(removing: oldPost, adding: post)
                updateUrgentEscalations(removing: oldPost, adding: post)
                updateFilteredPostsInPlace(removing: oldPost, adding: post)
                commitSnapshotAfterPostMutation(base: current, newHighWater: max(current.highWaterSeq, post.seq))
                return
            }
            // Rare sequence reassignment: remove old and reinsert cleanly.
            var rebuilt = sortedPosts
            rebuilt.remove(at: existingIndex)
            let insertAt = Self.insertionIndex(in: rebuilt, for: post)
            rebuilt.insert(post, at: insertAt)
            let updated = current.with(posts: rebuilt, highWaterSeq: max(current.highWaterSeq, post.seq))
            lastLoadedSnapshot = updated
            if case .loaded = loadState {
                loadState = .loaded(updated)
            }
            rebuildAllProjections(from: updated, preSortedPosts: rebuilt)
            return
        }

        // New post insertion: O(1) tail append when monotonic, O(log N) binary insert if out-of-order.
        let isMonotonicTail = sortedPosts.last.map { Self.isPostOrderedBefore($0, post) } ?? true
        if isMonotonicTail {
            postIndexByID[post.id] = sortedPosts.count
            sortedPosts.append(post)
        } else {
            let insertAt = Self.insertionIndex(in: sortedPosts, for: post)
            sortedPosts.insert(post, at: insertAt)
            for idx in insertAt..<sortedPosts.count {
                postIndexByID[sortedPosts[idx].id] = idx
            }
        }
        postBySeq[post.seq] = post
        applyCounterDeltas(removing: nil, adding: post)
        updateUrgentEscalations(removing: nil, adding: post)

        if selectedChannel == "all" || post.channel == selectedChannel,
           Self.matches(post, filter: selectedFilter) {
            if isMonotonicTail || (filteredPosts.last.map { Self.isPostOrderedBefore($0, post) } ?? true) {
                filteredIndexByID[post.id] = filteredPosts.count
                filteredPosts.append(post)
            } else {
                let insertAt = Self.insertionIndex(in: filteredPosts, for: post)
                filteredPosts.insert(post, at: insertAt)
                for idx in insertAt..<filteredPosts.count {
                    filteredIndexByID[filteredPosts[idx].id] = idx
                }
            }
            rebuildVisiblePostsSlice()
        }

        commitSnapshotAfterPostMutation(base: current, newHighWater: max(current.highWaterSeq, post.seq))
    }

    private func commitSnapshotAfterPostMutation(base: ThreadBoardSnapshot, newHighWater: Int) {
        let updated = base.with(posts: sortedPosts, highWaterSeq: newHighWater)
        lastLoadedSnapshot = updated
        if case .loaded = loadState {
            loadState = .loaded(updated)
        }
    }

    private func applyCounterDeltas(removing oldPost: ThreadBoardPost?, adding newPost: ThreadBoardPost) {
        if let oldPost, Self.isActionableAttention(oldPost) {
            actionableAttentionCount = max(0, actionableAttentionCount - 1)
        }
        if Self.isActionableAttention(newPost) {
            actionableAttentionCount += 1
        }

        let channel = selectedChannel
        if let oldPost, channel == "all" || oldPost.channel == channel {
            cachedFilterCounts[.all, default: 0] = max(0, (cachedFilterCounts[.all] ?? 0) - 1)
            if Self.matches(oldPost, filter: .urgent) {
                cachedFilterCounts[.urgent, default: 0] = max(0, (cachedFilterCounts[.urgent] ?? 0) - 1)
            }
            if Self.matches(oldPost, filter: .unresolved) {
                cachedFilterCounts[.unresolved, default: 0] = max(0, (cachedFilterCounts[.unresolved] ?? 0) - 1)
            }
            if Self.matches(oldPost, filter: .resolved) {
                cachedFilterCounts[.resolved, default: 0] = max(0, (cachedFilterCounts[.resolved] ?? 0) - 1)
            }
        }
        if channel == "all" || newPost.channel == channel {
            cachedFilterCounts[.all, default: 0] += 1
            if Self.matches(newPost, filter: .urgent) { cachedFilterCounts[.urgent, default: 0] += 1 }
            if Self.matches(newPost, filter: .unresolved) { cachedFilterCounts[.unresolved, default: 0] += 1 }
            if Self.matches(newPost, filter: .resolved) { cachedFilterCounts[.resolved, default: 0] += 1 }
        }
    }

    private func updateUrgentEscalations(removing oldPost: ThreadBoardPost?, adding newPost: ThreadBoardPost) {
        let wasUrgent = oldPost.map(Self.isUnresolvedUrgent) ?? false
        let isUrgent = Self.isUnresolvedUrgent(newPost)
        guard wasUrgent || isUrgent else { return }

        if wasUrgent, let oldID = oldPost?.id, let idx = urgentEscalations.firstIndex(where: { $0.id == oldID }) {
            if isUrgent, oldPost?.seq == newPost.seq {
                urgentEscalations[idx] = newPost
                return
            }
            urgentEscalations.remove(at: idx)
        }
        if isUrgent {
            if let first = urgentEscalations.first,
               newPost.seq > first.seq || (newPost.seq == first.seq && newPost.id > first.id) {
                urgentEscalations.insert(newPost, at: 0)
            } else {
                let insertAt = Self.descendingInsertionIndex(in: urgentEscalations, for: newPost)
                urgentEscalations.insert(newPost, at: insertAt)
            }
        }
    }

    private func updateFilteredPostsInPlace(removing oldPost: ThreadBoardPost, adding newPost: ThreadBoardPost) {
        let channel = selectedChannel
        let wasIncluded = (channel == "all" || oldPost.channel == channel) && Self.matches(oldPost, filter: selectedFilter)
        let isIncluded = (channel == "all" || newPost.channel == channel) && Self.matches(newPost, filter: selectedFilter)

        switch (wasIncluded, isIncluded) {
        case (false, false):
            return
        case (true, true):
            if let idx = filteredIndexByID[newPost.id], idx < filteredPosts.count {
                filteredPosts[idx] = newPost
                rebuildVisiblePostsSlice()
            }
        case (true, false):
            if let idx = filteredIndexByID.removeValue(forKey: oldPost.id), idx < filteredPosts.count {
                filteredPosts.remove(at: idx)
                for i in idx..<filteredPosts.count {
                    filteredIndexByID[filteredPosts[i].id] = i
                }
                rebuildVisiblePostsSlice()
            }
        case (false, true):
            let insertAt = Self.insertionIndex(in: filteredPosts, for: newPost)
            filteredPosts.insert(newPost, at: insertAt)
            for i in insertAt..<filteredPosts.count {
                filteredIndexByID[filteredPosts[i].id] = i
            }
            rebuildVisiblePostsSlice()
        }
    }

    // MARK: - Pure Ordering & Filter Helpers

    func matches(_ post: ThreadBoardPost, filter: ThreadBoardFilter) -> Bool {
        Self.matches(post, filter: filter)
    }

    static func matches(_ post: ThreadBoardPost, filter: ThreadBoardFilter) -> Bool {
        switch filter {
        case .all:
            return true
        case .urgent:
            return post.isUrgent || post.kind == .urgent
        case .unresolved:
            return post.needsAttention && !post.isStaleAttention
        case .resolved:
            return post.isResolved
        }
    }

    static func isUnresolvedUrgent(_ post: ThreadBoardPost) -> Bool {
        !post.isResolved && (post.isUrgent || post.kind == .urgent) && !post.isStaleAttention
    }

    static func isActionableAttention(_ post: ThreadBoardPost) -> Bool {
        post.needsAttention && !post.isStaleAttention
    }

    nonisolated static func deduplicateLatest<T: Identifiable>(_ items: [T]) -> [T] {
        guard items.count > 1 else { return items }
        var lastIndexByID: [T.ID: Int] = [:]
        lastIndexByID.reserveCapacity(items.count)
        var hasDuplicate = false
        for (idx, item) in items.enumerated() {
            if lastIndexByID.updateValue(idx, forKey: item.id) != nil {
                hasDuplicate = true
            }
        }
        guard hasDuplicate else { return items }
        var unique: [T] = []
        unique.reserveCapacity(lastIndexByID.count)
        for (idx, item) in items.enumerated() where lastIndexByID[item.id] == idx {
            unique.append(item)
        }
        return unique
    }

    static func isPostOrderedBefore(_ lhs: ThreadBoardPost, _ rhs: ThreadBoardPost) -> Bool {
        lhs.seq != rhs.seq ? lhs.seq < rhs.seq : lhs.id < rhs.id
    }

    static func isSortedAscending(_ posts: [ThreadBoardPost]) -> Bool {
        guard posts.count > 1 else { return true }
        for idx in 1..<posts.count {
            if isPostOrderedBefore(posts[idx], posts[idx - 1]) {
                return false
            }
        }
        return true
    }

    static func insertionIndex(in posts: [ThreadBoardPost], for target: ThreadBoardPost) -> Int {
        var low = 0
        var high = posts.count
        while low < high {
            let mid = low + (high - low) / 2
            if isPostOrderedBefore(posts[mid], target) {
                low = mid + 1
            } else {
                high = mid
            }
        }
        return low
    }

    static func descendingInsertionIndex(in posts: [ThreadBoardPost], for target: ThreadBoardPost) -> Int {
        var low = 0
        var high = posts.count
        while low < high {
            let mid = low + (high - low) / 2
            let current = posts[mid]
            let currentComesFirst = current.seq != target.seq ? current.seq > target.seq : current.id > target.id
            if currentComesFirst {
                low = mid + 1
            } else {
                high = mid
            }
        }
        return low
    }

    func lowerBoundIndex(in posts: [ThreadBoardPost], forSeq seq: Int) -> Int? {
        guard !posts.isEmpty else { return nil }
        var low = 0
        var high = posts.count
        while low < high {
            let mid = low + (high - low) / 2
            if posts[mid].seq < seq {
                low = mid + 1
            } else {
                high = mid
            }
        }
        return low
    }
}
