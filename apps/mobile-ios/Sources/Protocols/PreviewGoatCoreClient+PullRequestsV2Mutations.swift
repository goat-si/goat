import Foundation

extension PreviewGoatCoreClient {
    public func runPullRequestAction(target: GoatPullRequestTarget, action: PullRequestMutationAction) async throws -> PullRequestDetailRecord {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return try lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            guard let detail = prV2State.detailsByKey[key] else {
                throw GoatCoreError.rpcFailure(message: "Pull request #\(target.number) not found.")
            }
            let e = detail.entry
            var nextState = e.state
            var nextDraft = e.isDraft
            var nextAuto = detail.autoMergeMethod
            switch action {
            case .merge, .mergeStack: nextState = .merged; nextDraft = false
            case .enableAutoMerge(let method): nextAuto = method
            case .disableAutoMerge: nextAuto = nil
            case .close: nextState = .closed
            case .reopen: nextState = .open
            case .ready: nextDraft = false
            case .draft: nextDraft = true
            case .revert, .deleteBranch, .approveWorkflows, .updateBranch: break
            }
            let updatedEntry = PullRequestListEntry(
                environmentId: e.environmentId, environmentLabel: e.environmentLabel, projectId: e.projectId, projectName: e.projectName,
                repository: e.repository, number: e.number, host: e.host, providerName: e.providerName,
                changeRequestSingular: e.changeRequestSingular, changeRequestPlural: e.changeRequestPlural, shortLabel: e.shortLabel,
                title: e.title, url: e.url, state: nextState, isDraft: nextDraft, mergeability: e.mergeability,
                author: e.author, headBranch: e.headBranch, baseBranch: e.baseBranch, headSha: e.headSha,
                labels: e.labels, checksState: e.checksState, reviewDecision: e.reviewDecision,
                viewerReviewRequested: e.viewerReviewRequested, viewerIsAuthor: e.viewerIsAuthor,
                additions: e.additions, deletions: e.deletions, changedFiles: e.changedFiles, stack: e.stack,
                createdAtMs: e.createdAtMs, updatedAtMs: e.updatedAtMs + 1, canWrite: e.canWrite
            )
            let updated = PullRequestDetailRecord(
                entry: updatedEntry, body: detail.body, checks: detail.checks, checksUrl: detail.checksUrl,
                reviewers: detail.reviewers, maintainerCanModify: detail.maintainerCanModify,
                autoMergeMethod: nextAuto, mergeBlockedReason: detail.mergeBlockedReason,
                behindBy: detail.behindBy, reactions: detail.reactions, capabilities: detail.capabilities, isConnected: detail.isConnected
            )
            prV2State.detailsByKey[key] = updated
            if let idx = prV2State.entries.firstIndex(where: { $0.target.storageKey == key }) {
                prV2State.entries[idx] = updatedEntry
            }
            return updated
        }
    }

    public func updatePullRequest(target: GoatPullRequestTarget, update: PullRequestFieldUpdate) async throws -> PullRequestDetailRecord {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return try lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            guard let detail = prV2State.detailsByKey[key] else {
                throw GoatCoreError.rpcFailure(message: "Pull request #\(target.number) not found.")
            }
            let e = detail.entry
            let updatedEntry = PullRequestListEntry(
                environmentId: e.environmentId, environmentLabel: e.environmentLabel, projectId: e.projectId, projectName: e.projectName,
                repository: e.repository, number: e.number, host: e.host, providerName: e.providerName,
                changeRequestSingular: e.changeRequestSingular, changeRequestPlural: e.changeRequestPlural, shortLabel: e.shortLabel,
                title: update.title ?? e.title, url: e.url, state: e.state, isDraft: e.isDraft, mergeability: e.mergeability,
                author: e.author, headBranch: e.headBranch, baseBranch: e.baseBranch, headSha: e.headSha,
                labels: e.labels, checksState: e.checksState, reviewDecision: e.reviewDecision,
                viewerReviewRequested: e.viewerReviewRequested, viewerIsAuthor: e.viewerIsAuthor,
                additions: e.additions, deletions: e.deletions, changedFiles: e.changedFiles, stack: e.stack,
                createdAtMs: e.createdAtMs, updatedAtMs: e.updatedAtMs + 1, canWrite: e.canWrite
            )
            let updated = PullRequestDetailRecord(
                entry: updatedEntry, body: update.body ?? detail.body, checks: detail.checks, checksUrl: detail.checksUrl,
                reviewers: detail.reviewers, maintainerCanModify: update.maintainerCanModify ?? detail.maintainerCanModify,
                autoMergeMethod: detail.autoMergeMethod, mergeBlockedReason: detail.mergeBlockedReason,
                behindBy: detail.behindBy, reactions: detail.reactions, capabilities: detail.capabilities, isConnected: detail.isConnected
            )
            prV2State.detailsByKey[key] = updated
            if let idx = prV2State.entries.firstIndex(where: { $0.target.storageKey == key }) {
                prV2State.entries[idx] = updatedEntry
            }
            return updated
        }
    }

    public func submitPullRequestReview(target: GoatPullRequestTarget, submission: PRReviewSubmission) async throws {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            var activity = prV2State.activitiesByKey[key] ?? PullRequestActivityRecord()
            prV2State.nextIDCounter += 1
            let stateText: String = switch submission.verdict {
            case .approve: "APPROVED"
            case .requestChanges: "CHANGES_REQUESTED"
            case .comment: "COMMENTED"
            }
            var comments = activity.comments
            if !submission.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || submission.verdict != .comment {
                comments.append(PullRequestActivityComment(
                    id: "rev-\(prV2State.nextIDCounter)",
                    kind: .reviewSummary,
                    author: PullRequestActor(login: "you", name: "You"),
                    body: submission.body.isEmpty ? submission.verdict.title : submission.body,
                    reviewState: stateText,
                    createdAtMs: 1_766_100_000_000,
                    canEdit: true
                ))
            }
            var discussions = activity.discussions
            for item in submission.comments {
                prV2State.nextIDCounter += 1
                let id = "thr-\(prV2State.nextIDCounter)"
                let comment = ReviewThreadComment(id: "c-\(prV2State.nextIDCounter)", authorLogin: "you", body: item.body, createdAtMs: 1_766_100_000_000)
                let thread = ReviewThread(id: id, path: item.path, line: item.position.line, side: item.position.side, comments: [comment])
                discussions.append(PullRequestActivityThread(id: id, thread: thread, starter: PullRequestActor(login: "you"), createdAtMs: 1_766_100_000_000))
            }
            activity = PullRequestActivityRecord(comments: comments, discussions: discussions, commits: activity.commits, prReactions: activity.prReactions, truncated: activity.truncated)
            prV2State.activitiesByKey[key] = activity
        }
    }

    public func postPullRequestComment(target: GoatPullRequestTarget, body: String) async throws {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            let activity = prV2State.activitiesByKey[key] ?? PullRequestActivityRecord()
            prV2State.nextIDCounter += 1
            var comments = activity.comments
            comments.append(PullRequestActivityComment(
                id: "cmt-\(prV2State.nextIDCounter)",
                kind: .issueComment,
                author: PullRequestActor(login: "you", name: "You"),
                body: body,
                createdAtMs: 1_766_100_000_000,
                canEdit: true
            ))
            prV2State.activitiesByKey[key] = PullRequestActivityRecord(
                comments: comments, discussions: activity.discussions, commits: activity.commits,
                prReactions: activity.prReactions, truncated: activity.truncated
            )
        }
    }

    public func updatePullRequestComment(target: GoatPullRequestTarget, commentID: String, kind: PullRequestCommentKind, body: String) async throws {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            let activity = prV2State.activitiesByKey[key] ?? PullRequestActivityRecord()
            let updatedComments = activity.comments.map { item in
                item.id == commentID ? PullRequestActivityComment(
                    id: item.id, kind: item.kind, author: item.author, body: body, path: item.path,
                    reviewState: item.reviewState, createdAtMs: item.createdAtMs, canEdit: item.canEdit, reactions: item.reactions
                ) : item
            }
            let updatedDiscussions = activity.discussions.map { disc -> PullRequestActivityThread in
                var thread = disc.thread
                thread.comments = thread.comments.map { c in
                    c.id == commentID ? ReviewThreadComment(id: c.id, authorLogin: c.authorLogin, body: body, createdAtMs: c.createdAtMs) : c
                }
                return PullRequestActivityThread(
                    id: disc.id, thread: thread, starter: disc.starter, createdAtMs: disc.createdAtMs,
                    nextCommentsCursor: disc.nextCommentsCursor, commentMetadataByID: disc.commentMetadataByID
                )
            }
            prV2State.activitiesByKey[key] = PullRequestActivityRecord(
                comments: updatedComments, discussions: updatedDiscussions, commits: activity.commits,
                prReactions: activity.prReactions, truncated: activity.truncated
            )
        }
    }

    public func replyToPullRequestThread(target: GoatPullRequestTarget, threadID: String, body: String) async throws -> ReviewThreadComment {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            prV2State.nextIDCounter += 1
            let reply = ReviewThreadComment(id: "rep-\(prV2State.nextIDCounter)", authorLogin: "you", body: body, createdAtMs: 1_766_100_000_000)
            let activity = prV2State.activitiesByKey[key] ?? PullRequestActivityRecord()
            let updated = activity.discussions.map { disc -> PullRequestActivityThread in
                guard disc.id == threadID else { return disc }
                var thread = disc.thread
                thread.comments.append(reply)
                var meta = disc.commentMetadataByID
                meta[reply.id] = PullRequestThreadCommentMeta(canEdit: true)
                return PullRequestActivityThread(
                    id: disc.id, thread: thread, starter: disc.starter, createdAtMs: disc.createdAtMs,
                    nextCommentsCursor: disc.nextCommentsCursor, commentMetadataByID: meta
                )
            }
            prV2State.activitiesByKey[key] = PullRequestActivityRecord(
                comments: activity.comments, discussions: updated, commits: activity.commits,
                prReactions: activity.prReactions, truncated: activity.truncated
            )
            return reply
        }
    }

    public func setPullRequestThreadResolution(target: GoatPullRequestTarget, threadID: String, resolved: Bool) async throws -> ReviewThread {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return try lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            let activity = prV2State.activitiesByKey[key] ?? PullRequestActivityRecord()
            var found: ReviewThread?
            let updated = activity.discussions.map { disc -> PullRequestActivityThread in
                guard disc.id == threadID else { return disc }
                var thread = disc.thread
                thread.isResolved = resolved
                found = thread
                return PullRequestActivityThread(
                    id: disc.id, thread: thread, starter: disc.starter, createdAtMs: disc.createdAtMs,
                    nextCommentsCursor: disc.nextCommentsCursor, commentMetadataByID: disc.commentMetadataByID
                )
            }
            guard let found else { throw GoatCoreError.rpcFailure(message: "This discussion is no longer available.") }
            prV2State.activitiesByKey[key] = PullRequestActivityRecord(
                comments: activity.comments, discussions: updated, commits: activity.commits,
                prReactions: activity.prReactions, truncated: activity.truncated
            )
            return found
        }
    }

    public func loadPullRequestThreadComments(target: GoatPullRequestTarget, threadID: String, cursor: String) async throws -> PullRequestThreadCommentsPage {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return PullRequestThreadCommentsPage(
            comments: [
                ReviewThreadComment(id: "extra-1", authorLogin: "alex", body: "Verified with the concurrency stress test.", createdAtMs: 1_766_050_000_000),
            ],
            metadataByID: ["extra-1": PullRequestThreadCommentMeta(canEdit: false)],
            nextCursor: nil
        )
    }

    public func setPullRequestReaction(target: GoatPullRequestTarget, subjectID: String?, content: PullRequestReactionKind, reacted: Bool) async throws {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        lock.withLock {
            func toggled(_ list: [PullRequestReactionSummary]) -> [PullRequestReactionSummary] {
                var next = list
                if let idx = next.firstIndex(where: { $0.content == content }) {
                    let delta = reacted ? (next[idx].viewerHasReacted ? 0 : 1) : (next[idx].viewerHasReacted ? -1 : 0)
                    let count = max(0, next[idx].count + delta)
                    if count == 0 { next.remove(at: idx) } else { next[idx] = PullRequestReactionSummary(content: content, count: count, viewerHasReacted: reacted) }
                } else if reacted {
                    next.append(PullRequestReactionSummary(content: content, count: 1, viewerHasReacted: true))
                }
                return next
            }
            let key = prV2State.canonicalKey(for: target)
            if subjectID == nil, let detail = prV2State.detailsByKey[key] {
                prV2State.detailsByKey[key] = PullRequestDetailRecord(
                    entry: detail.entry, body: detail.body, checks: detail.checks, checksUrl: detail.checksUrl,
                    reviewers: detail.reviewers, maintainerCanModify: detail.maintainerCanModify,
                    autoMergeMethod: detail.autoMergeMethod, mergeBlockedReason: detail.mergeBlockedReason,
                    behindBy: detail.behindBy, reactions: toggled(detail.reactions), capabilities: detail.capabilities, isConnected: detail.isConnected
                )
            }
        }
    }

    public func loadPullRequestLabelCandidates(target: GoatPullRequestTarget) async throws -> PullRequestLabelCandidatesResult {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            let applied = Set(prV2State.detailsByKey[key]?.entry.labels.map(\.name) ?? [])
            let list = prV2State.labelCatalog.map {
                PullRequestLabelItem(name: $0.name, color: $0.color, description: $0.description, isApplied: applied.contains($0.name))
            }
            return PullRequestLabelCandidatesResult(labels: list, truncated: false)
        }
    }

    public func setPullRequestLabels(target: GoatPullRequestTarget, labels: [String], applied: Bool) async throws -> [PullRequestLabelItem] {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            guard let detail = prV2State.detailsByKey[key] else { return [] }
            var current = detail.entry.labels
            for name in labels {
                if applied {
                    if !current.contains(where: { $0.name == name }) {
                        let catalogItem = prV2State.labelCatalog.first(where: { $0.name == name }) ?? PullRequestLabelItem(name: name)
                        current.append(PullRequestLabelItem(name: catalogItem.name, color: catalogItem.color, description: catalogItem.description, isApplied: true))
                    }
                } else {
                    current.removeAll { $0.name == name }
                }
            }
            let e = detail.entry
            let nextEntry = PullRequestListEntry(
                environmentId: e.environmentId, environmentLabel: e.environmentLabel, projectId: e.projectId, projectName: e.projectName,
                repository: e.repository, number: e.number, host: e.host, providerName: e.providerName,
                changeRequestSingular: e.changeRequestSingular, changeRequestPlural: e.changeRequestPlural, shortLabel: e.shortLabel,
                title: e.title, url: e.url, state: e.state, isDraft: e.isDraft, mergeability: e.mergeability,
                author: e.author, headBranch: e.headBranch, baseBranch: e.baseBranch, headSha: e.headSha,
                labels: current, checksState: e.checksState, reviewDecision: e.reviewDecision,
                viewerReviewRequested: e.viewerReviewRequested, viewerIsAuthor: e.viewerIsAuthor,
                additions: e.additions, deletions: e.deletions, changedFiles: e.changedFiles, stack: e.stack,
                createdAtMs: e.createdAtMs, updatedAtMs: e.updatedAtMs, canWrite: e.canWrite
            )
            prV2State.detailsByKey[key] = PullRequestDetailRecord(
                entry: nextEntry, body: detail.body, checks: detail.checks, checksUrl: detail.checksUrl,
                reviewers: detail.reviewers, maintainerCanModify: detail.maintainerCanModify,
                autoMergeMethod: detail.autoMergeMethod, mergeBlockedReason: detail.mergeBlockedReason,
                behindBy: detail.behindBy, reactions: detail.reactions, capabilities: detail.capabilities, isConnected: detail.isConnected
            )
            return current
        }
    }

    public func loadPullRequestReviewerCandidates(target: GoatPullRequestTarget, query: String?) async throws -> PullRequestReviewerCandidatesResult {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        return lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            let needle = query?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
            let current = prV2State.detailsByKey[key]?.reviewers ?? prV2State.reviewerCatalog
            let filtered = current.filter {
                needle.isEmpty || $0.login.lowercased().contains(needle) || ($0.name?.lowercased().contains(needle) ?? false)
            }
            return PullRequestReviewerCandidatesResult(reviewers: filtered, truncated: false)
        }
    }

    public func requestPullRequestReviewers(target: GoatPullRequestTarget, reviewers: [PullRequestReviewerInput], requested: Bool) async throws {
        try checkForcedError()
        try verifyPreviewExpectedAccount(for: target)
        lock.withLock {
            let key = prV2State.canonicalKey(for: target)
            guard let detail = prV2State.detailsByKey[key] else { return }
            let ids = Set(reviewers.map(\.id))
            let next = detail.reviewers.map { entry -> PullRequestReviewerEntry in
                guard ids.contains(entry.id) || ids.contains(entry.login) else { return entry }
                return PullRequestReviewerEntry(
                    id: entry.id, login: entry.login, name: entry.name, avatarUrl: entry.avatarUrl,
                    isTeam: entry.isTeam, reviewState: entry.reviewState, isOutdated: entry.isOutdated, isRequested: requested
                )
            }
            prV2State.detailsByKey[key] = PullRequestDetailRecord(
                entry: detail.entry, body: detail.body, checks: detail.checks, checksUrl: detail.checksUrl,
                reviewers: next, maintainerCanModify: detail.maintainerCanModify,
                autoMergeMethod: detail.autoMergeMethod, mergeBlockedReason: detail.mergeBlockedReason,
                behindBy: detail.behindBy, reactions: detail.reactions, capabilities: detail.capabilities, isConnected: detail.isConnected
            )
        }
    }

    public func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] {
        try checkForcedError()
        return lock.withLock {
            if let exact = prV2State.threadLinksByThread["\(thread.environmentId)|\(thread.threadId)"] {
                return exact
            }
            if let byThreadID = prV2State.threadLinksByThread.first(where: { $0.key.hasSuffix("|\(thread.threadId)") }) {
                return byThreadID.value
            }
            return []
        }
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, input: String) async throws -> [ThreadLinkedPullRequestRecord] {
        try checkForcedError()
        return try lock.withLock {
            let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Enter a pull request URL or number.")
            }
            let key = "\(thread.environmentId)|\(thread.threadId)"
            var list = prV2State.threadLinksByThread[key] ?? []
            let digits = trimmed.replacingOccurrences(of: "#", with: "")
            let number = Int(digits) ?? 6540
            let url = trimmed.hasPrefix("http") ? trimmed : "https://github.com/goat-si/goat/pull/\(number)"
            if !list.contains(where: { $0.url == url }) {
                list.append(ThreadLinkedPullRequestRecord(
                    environmentId: thread.environmentId, projectId: "proj-goat", repository: "goat-si/goat",
                    number: number, url: url, title: "Linked pull request #\(number)", state: .open, source: "manual"
                ))
            }
            prV2State.threadLinksByThread[key] = list
            return list
        }
    }

    public func unlinkThreadPullRequest(thread: GoatThreadRef, pullRequestURL: String) async throws -> [ThreadLinkedPullRequestRecord] {
        try checkForcedError()
        return lock.withLock {
            let key = "\(thread.environmentId)|\(thread.threadId)"
            var list = prV2State.threadLinksByThread[key] ?? []
            list.removeAll { $0.url == pullRequestURL }
            prV2State.threadLinksByThread[key] = list
            return list
        }
    }

    public func setThreadPullRequestWatch(thread: GoatThreadRef, pullRequestURL: String, watching: Bool) async throws -> [ThreadLinkedPullRequestRecord] {
        try checkForcedError()
        return lock.withLock {
            let key = "\(thread.environmentId)|\(thread.threadId)"
            let list = (prV2State.threadLinksByThread[key] ?? []).map { item -> ThreadLinkedPullRequestRecord in
                guard item.url == pullRequestURL else { return item }
                return ThreadLinkedPullRequestRecord(
                    environmentId: item.environmentId, projectId: item.projectId, repository: item.repository,
                    number: item.number, host: item.host, url: item.url, title: item.title, state: item.state,
                    isDraft: item.isDraft, mergeability: item.mergeability, author: item.author,
                    checksState: item.checksState, reviewDecision: item.reviewDecision,
                    additions: item.additions, deletions: item.deletions, updatedAtMs: item.updatedAtMs,
                    stack: item.stack, depth: item.depth, source: item.source, isWatching: watching,
                    canLink: item.canLink, canWatch: item.canWatch, canEdit: item.canEdit
                )
            }
            prV2State.threadLinksByThread[key] = list
            return list
        }
    }
}
