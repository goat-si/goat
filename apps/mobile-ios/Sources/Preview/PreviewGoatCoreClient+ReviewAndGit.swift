import Foundation

/// In-memory backing store for RN Review & Git surfaces on `PreviewGoatCoreClient`.
final class PreviewReviewAndGitBacking: @unchecked Sendable {
    var statusByThread: [String: ThreadGitStatusSnapshot] = [:]
    var branchesByThread: [String: [ThreadGitBranchEntry]] = [:]
    var reviewSectionsByThread: [String: [ThreadReviewSectionPayload]] = [:]
    var appendedReviewCommentsByThread: [String: [String]] = [:]
    var appendedReviewCommentAttachmentsByThread: [String: [ThreadReviewCommentImageAttachment]] = [:]

    init() {
        let defaultStatus = Self.sampleDirtyGitStatus()
        statusByThread["thr-ios-scaffold"] = defaultStatus
        branchesByThread["thr-ios-scaffold"] = Self.sampleBranches()
        reviewSectionsByThread["thr-ios-scaffold"] = Self.sampleReviewSections()
        seedPullRequestDemoThreads()
    }

    func branches(for threadId: String) -> [ThreadGitBranchEntry] {
        branchesByThread[threadId] ?? Self.sampleBranches()
    }

    func reviewSections(for threadId: String) -> [ThreadReviewSectionPayload] {
        reviewSectionsByThread[threadId] ?? Self.sampleReviewSections()
    }
}

extension PreviewGoatCoreClient {
    public func configurePreviewGitStatus(_ status: ThreadGitStatusSnapshot, for threadId: String) {
        lock.withLock {
            reviewAndGit.statusByThread[threadId] = status
        }
    }

    public func configurePreviewGitBranches(_ branches: [ThreadGitBranchEntry], for threadId: String) {
        lock.withLock {
            reviewAndGit.branchesByThread[threadId] = branches
        }
    }

    public func configurePreviewReviewSections(_ sections: [ThreadReviewSectionPayload], for threadId: String) {
        lock.withLock {
            reviewAndGit.reviewSectionsByThread[threadId] = sections
        }
    }

    public func previewAppendedReviewComments(for threadId: String) -> [String] {
        lock.withLock {
            reviewAndGit.appendedReviewCommentsByThread[threadId] ?? []
        }
    }

    func resolvedPreviewProjectIDUnsafe(for threadID: String) -> String? {
        let allThreads = snapshot.threads + page2Threads + Array(sideChatChildByParentID.values) + agentChildren.all
        guard let projectID = allThreads.first(where: { $0.id == threadID })?.projectID,
              !projectID.isEmpty else {
            return nil
        }
        return projectID
    }

    func previewGitStatusUnsafe(for threadID: String) -> ThreadGitStatusSnapshot {
        if demoMode != nil {
            return ThreadGitStatusSnapshot(isRepo: false, refName: nil, hasPrimaryRemote: false, hasUpstream: false, sourceControlProviderKind: nil)
        }
        if let stored = reviewAndGit.statusByThread[threadID] {
            return stored
        }
        let threadProjectID = resolvedPreviewProjectIDUnsafe(for: threadID)
        let repo = threadProjectID == PreviewGoatCoreFixtures.penProjectID ? "goat-si/pen" : "goat-si/goat"
        return PreviewReviewAndGitBacking.sampleUnseededGitStatus(
            projectId: threadProjectID,
            repository: repo
        )
    }

    public func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot {
        try checkForcedError()
        return lock.withLock {
            let offline = simulateOfflineForThreadIDsUnsafe.contains(thread.threadId)
            let status = previewGitStatusUnsafe(for: thread.threadId)
            let comments = reviewAndGit.appendedReviewCommentsByThread[thread.threadId] ?? []
            return ThreadReviewSnapshot(
                thread: thread,
                sections: reviewAndGit.reviewSections(for: thread.threadId),
                pendingReviewCommentCount: comments.count,
                isEnvironmentConnected: !offline,
                environmentLabel: snapshot.activeMachine?.name ?? thread.environmentId,
                gitStatus: status
            )
        }
    }

    public func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String) async throws {
        try await appendReviewCommentDraft(thread: thread, formattedComment: formattedComment, attachments: [])
    }

    public func appendReviewCommentDraft(
        thread: GoatThreadRef,
        formattedComment: String,
        attachments: [ThreadReviewCommentImageAttachment]
    ) async throws {
        try checkForcedError()
        lock.withLock {
            reviewAndGit.appendedReviewCommentsByThread[thread.threadId, default: []].append(formattedComment)
            if !attachments.isEmpty {
                reviewAndGit.appendedReviewCommentAttachmentsByThread[thread.threadId, default: []]
                    .append(contentsOf: attachments)
            }
        }
    }

    public func previewReviewDraftAttachments(for threadId: String) -> [ThreadReviewCommentImageAttachment] {
        lock.withLock {
            reviewAndGit.appendedReviewCommentAttachmentsByThread[threadId] ?? []
        }
    }

    public func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            previewGitStatusUnsafe(for: thread.threadId)
        }
    }

    public func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage {
        try checkForcedError()
        return lock.withLock {
            let all = reviewAndGit.branches(for: thread.threadId)
            let pageSize = 20
            let offset = cursor.flatMap(Int.init) ?? 0
            let slice = Array(all.dropFirst(offset).prefix(pageSize))
            let next = offset + slice.count < all.count ? String(offset + slice.count) : nil
            return ThreadGitBranchPage(branches: slice, nextCursor: next)
        }
    }

    public func runThreadGitAction(
        thread: GoatThreadRef,
        input: ThreadGitActionRequest
    ) async throws -> ThreadGitActionOutcome {
        try await previewGitActionPause()
        return try lock.withLock {
            let current = previewGitStatusUnsafe(for: thread.threadId)
            guard current.capabilities.canWriteSourceControl else {
                throw GoatCoreError.rpcFailure(message: "This connection cannot change source control.")
            }
            if let demoFailure = reviewAndGit.demoActionFailure(for: thread.threadId, action: input.action) {
                throw demoFailure
            }
            var refName = current.refName
            var isDefaultRef = current.isDefaultRef
            if input.featureBranch {
                refName = "feature/update"
                isDefaultRef = false
            }
            var remainingFiles = current.workingTreeFiles
            var ahead = current.aheadCount
            var aheadOfDefault = current.aheadOfDefaultCount ?? current.aheadCount
            var pr = current.pr
            var hasUpstream = current.hasUpstream
            var linkedPRs = current.linkedPullRequests
            let resolvedProjectID = current.projectId ?? resolvedPreviewProjectIDUnsafe(for: thread.threadId)
            let resolvedRepo = current.repository ?? "goat-si/goat"
            let prAdditions = current.workingTreeFiles.reduce(0) { $0 + $1.insertions }
            let prDeletions = current.workingTreeFiles.reduce(0) { $0 + $1.deletions }

            switch input.action {
            case .commit:
                if let paths = input.filePaths {
                    let chosen = Set(paths)
                    remainingFiles.removeAll { chosen.contains($0.path) }
                } else {
                    remainingFiles = []
                }
                ahead += 1
                aheadOfDefault += 1
            case .push:
                ahead = 0
                hasUpstream = true
            case .createPR:
                ahead = 0
                hasUpstream = true
                let createdPR = ThreadGitPullRequestInfo(
                    number: 6599,
                    state: "open",
                    url: "https://github.com/\(resolvedRepo)/pull/6599",
                    title: input.commitMessage ?? "Updates on \(refName ?? "branch")",
                    repository: resolvedRepo,
                    projectId: resolvedProjectID
                )
                pr = createdPR
                linkedPRs = reviewAndGit.linkingCreatedPullRequest(
                    createdPR,
                    additions: prAdditions,
                    deletions: prDeletions,
                    to: linkedPRs
                )
            case .commitPush:
                remainingFiles = []
                ahead = 0
                aheadOfDefault += 1
                hasUpstream = true
            case .commitPushPR:
                remainingFiles = []
                ahead = 0
                aheadOfDefault += 1
                hasUpstream = true
                let createdPR = ThreadGitPullRequestInfo(
                    number: 6599,
                    state: "open",
                    url: "https://github.com/\(resolvedRepo)/pull/6599",
                    title: input.commitMessage ?? "Updates on \(refName ?? "branch")",
                    repository: resolvedRepo,
                    projectId: resolvedProjectID
                )
                pr = createdPR
                linkedPRs = reviewAndGit.linkingCreatedPullRequest(
                    createdPR,
                    additions: prAdditions,
                    deletions: prDeletions,
                    to: linkedPRs
                )
            }

            let updated = reviewAndGit.updatingStatus(
                current,
                refName: refName,
                isDefaultRef: isDefaultRef,
                hasUpstream: hasUpstream,
                workingTreeFiles: remainingFiles,
                aheadCount: ahead,
                behindCount: current.behindCount,
                aheadOfDefaultCount: aheadOfDefault,
                pr: pr,
                projectId: resolvedProjectID,
                repository: resolvedRepo,
                linkedPullRequests: linkedPRs
            )
            reviewAndGit.statusByThread[thread.threadId] = updated
            return ThreadGitActionOutcome(summary: Self.previewGitToastTitle(input.action, hadPullRequest: current.pr != nil), updatedStatus: updated, prURL: Self.previewGitResultPRURL(input.action, pr: pr))
        }
    }

    public func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome {
        try await previewGitActionPause()
        return lock.withLock {
            let current = previewGitStatusUnsafe(for: thread.threadId)
            let updated = reviewAndGit.updatingStatus(
                current,
                refName: current.refName,
                isDefaultRef: current.isDefaultRef,
                hasUpstream: current.hasUpstream,
                hasWorkingTreeChanges: current.hasWorkingTreeChanges,
                workingTreeFiles: current.workingTreeFiles,
                aheadCount: current.aheadCount,
                behindCount: 0,
                aheadOfDefaultCount: current.aheadOfDefaultCount,
                pr: current.pr
            )
            reviewAndGit.statusByThread[thread.threadId] = updated
            return ThreadGitActionOutcome(summary: "Pulled latest changes", updatedStatus: updated)
        }
    }

    public func createThreadGitBranch(
        thread: GoatThreadRef,
        branchName: String
    ) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = previewGitStatusUnsafe(for: thread.threadId)
            var branches = reviewAndGit.branches(for: thread.threadId).map {
                ThreadGitBranchEntry(
                    name: $0.name,
                    current: false,
                    isDefault: $0.isDefault,
                    isRemote: $0.isRemote,
                    worktreePath: $0.worktreePath == current.worktreePath ? nil : $0.worktreePath
                )
            }
            branches.insert(
                ThreadGitBranchEntry(
                    name: branchName,
                    current: true,
                    isDefault: false,
                    isRemote: false,
                    worktreePath: current.worktreePath
                ),
                at: 0
            )
            reviewAndGit.branchesByThread[thread.threadId] = branches
            let updated = reviewAndGit.updatingStatus(
                current,
                refName: branchName,
                isDefaultRef: false,
                hasUpstream: false,
                hasWorkingTreeChanges: current.hasWorkingTreeChanges,
                workingTreeFiles: current.workingTreeFiles,
                aheadCount: current.aheadCount,
                behindCount: 0,
                aheadOfDefaultCount: current.aheadOfDefaultCount,
                pr: nil
            )
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    public func checkoutThreadGitBranch(
        thread: GoatThreadRef,
        branchName: String
    ) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = previewGitStatusUnsafe(for: thread.threadId)
            let branches = reviewAndGit.branches(for: thread.threadId).map { entry in
                let isTarget = entry.name == branchName
                return ThreadGitBranchEntry(
                    name: entry.name,
                    current: isTarget,
                    isDefault: entry.isDefault,
                    isRemote: entry.isRemote,
                    worktreePath: isTarget ? current.worktreePath : (entry.worktreePath == current.worktreePath ? nil : entry.worktreePath)
                )
            }
            let targetIsDefault = branches.first(where: { $0.name == branchName })?.isDefault ?? (branchName == "main")
            reviewAndGit.branchesByThread[thread.threadId] = branches
            let updated = reviewAndGit.updatingStatus(
                current,
                refName: branchName,
                isDefaultRef: targetIsDefault,
                hasUpstream: current.hasUpstream,
                hasWorkingTreeChanges: current.hasWorkingTreeChanges,
                workingTreeFiles: current.workingTreeFiles,
                aheadCount: current.aheadCount,
                behindCount: current.behindCount,
                aheadOfDefaultCount: current.aheadOfDefaultCount,
                pr: current.pr
            )
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    public func createThreadGitWorktree(
        thread: GoatThreadRef,
        input: ThreadGitCreateWorktreeInput
    ) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = previewGitStatusUnsafe(for: thread.threadId)
            let newPath = "/Users/dev/goat/worktrees/\(input.newBranch.replacingOccurrences(of: "/", with: "-"))"
            var branches = reviewAndGit.branches(for: thread.threadId).map {
                ThreadGitBranchEntry(
                    name: $0.name,
                    current: false,
                    isDefault: $0.isDefault,
                    isRemote: $0.isRemote,
                    worktreePath: $0.worktreePath
                )
            }
            branches.insert(
                ThreadGitBranchEntry(
                    name: input.newBranch,
                    current: true,
                    isDefault: false,
                    isRemote: false,
                    worktreePath: newPath
                ),
                at: 0
            )
            reviewAndGit.branchesByThread[thread.threadId] = branches
            let updated = reviewAndGit.updatingStatus(
                current,
                refName: input.newBranch,
                isDefaultRef: false,
                hasUpstream: false,
                hasWorkingTreeChanges: false,
                workingTreeFiles: [],
                aheadCount: 0,
                behindCount: 0,
                aheadOfDefaultCount: 0,
                pr: nil,
                worktreePath: newPath
            )
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, reference: String) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = previewGitStatusUnsafe(for: thread.threadId)
            let repo = current.repository ?? "goat-si/goat"
            let trimmed = reference.trimmingCharacters(in: .whitespacesAndNewlines)
            let parsed = ThreadGitPullRequestRouting.parseChangeRequestURL(trimmed)
            let numStr = trimmed.hasPrefix("#") ? String(trimmed.dropFirst()) : trimmed
            let number = parsed?.number ?? Int(numStr) ?? 1
            let resolvedRepo = parsed?.repository ?? repo
            let url = parsed != nil ? trimmed : "https://github.com/\(resolvedRepo)/pull/\(number)"
            var links = current.linkedPullRequests
            if !links.contains(where: { $0.url == url }) {
                links.insert(
                    ThreadGitLinkedPullRequest(
                        repository: resolvedRepo,
                        number: number,
                        url: url,
                        title: "Linked pull request #\(number)",
                        state: "open",
                        source: "manual",
                        projectId: current.projectId
                    ),
                    at: 0
                )
            }
            let updated = Self.replacingLinkedPullRequests(links, in: current)
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    public func unlinkThreadPullRequest(thread: GoatThreadRef, url: String) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = previewGitStatusUnsafe(for: thread.threadId)
            let links = current.linkedPullRequests.filter { $0.url != url }
            let updated = Self.replacingLinkedPullRequests(links, in: current)
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    public func setThreadPullRequestWatch(
        thread: GoatThreadRef,
        url: String,
        watching: Bool
    ) async throws -> ThreadGitStatusSnapshot {
        try checkForcedError()
        return lock.withLock {
            let current = previewGitStatusUnsafe(for: thread.threadId)
            let links = current.linkedPullRequests.map { link -> ThreadGitLinkedPullRequest in
                guard link.url == url else { return link }
                return ThreadGitLinkedPullRequest(
                    repository: link.repository, number: link.number, url: link.url,
                    title: link.title, state: link.state, isDraft: link.isDraft,
                    checksState: link.checksState, additions: link.additions, deletions: link.deletions,
                    isWatching: watching, hasConflicts: link.hasConflicts, source: link.source,
                    stackSize: link.stackSize, depth: link.depth, projectId: link.projectId
                )
            }
            let updated = Self.replacingLinkedPullRequests(links, in: current)
            reviewAndGit.statusByThread[thread.threadId] = updated
            return updated
        }
    }

    private static func replacingLinkedPullRequests(
        _ links: [ThreadGitLinkedPullRequest],
        in status: ThreadGitStatusSnapshot
    ) -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: status.isRepo, refName: status.refName, isDefaultRef: status.isDefaultRef,
            hasPrimaryRemote: status.hasPrimaryRemote, hasUpstream: status.hasUpstream,
            hasWorkingTreeChanges: status.hasWorkingTreeChanges, workingTreeFiles: status.workingTreeFiles,
            aheadCount: status.aheadCount, behindCount: status.behindCount,
            aheadOfDefaultCount: status.aheadOfDefaultCount, pr: status.pr,
            sourceControlProviderKind: status.sourceControlProviderKind, worktreePath: status.worktreePath,
            projectId: status.projectId, repository: status.repository,
            linkedPullRequests: links, capabilities: status.capabilities
        )
    }

    /// The demo launch lets a header Git action run for a few seconds so its running toast can be seen; tests and
    /// previews run without the launch argument and return at once.
    func previewGitActionPause(arguments: [String] = ProcessInfo.processInfo.arguments) async throws {
        try checkForcedError()
        try await previewDemoPause(.seconds(3), arguments: arguments)
    }

    /// The host's toast titles for a stacked action (RN `client-runtime/src/goat2/gitMethods.ts:197-209`).
    static func previewGitToastTitle(_ action: ThreadGitStackedAction, hadPullRequest: Bool) -> String {
        switch action {
        case .createPR, .commitPushPR: return hadPullRequest ? "Pull request updated" : "Pull request created"
        case .push, .commitPush: return "Changes pushed"
        case .commit: return "Changes committed"
        }
    }

    /// The host reports only the pull request the action created or updated (RN `gitMethods.ts:197-199,235-239`),
    /// so a commit or push on a branch that already has one offers no Open PR.
    static func previewGitResultPRURL(_ action: ThreadGitStackedAction, pr: ThreadGitPullRequestInfo?) -> String? {
        switch action {
        case .createPR, .commitPushPR: return pr?.url
        case .commit, .commitPush, .push: return nil
        }
    }
}
