package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiGitFileStatus as NativeGitFileStatus
import expo.modules.goatpenrs.core.FfiGitRepoSnapshot as NativeGitRepoSnapshot
import expo.modules.goatpenrs.core.FfiGitWorkingFile as NativeGitWorkingFile
import expo.modules.goatpenrs.core.FfiGitWorktreeSummary as NativeGitWorktreeSummary
import expo.modules.goatpenrs.core.FfiGitWriteAction as NativeGitWriteAction
import expo.modules.goatpenrs.core.FfiGitWriteChange as NativeGitWriteChange
import expo.modules.goatpenrs.core.FfiPrChange as NativePrChange
import expo.modules.goatpenrs.core.FfiPrCheckConclusion as NativePrCheckConclusion
import expo.modules.goatpenrs.core.FfiPrCheckRollup as NativePrCheckRollup
import expo.modules.goatpenrs.core.FfiPrCheckRollupState as NativePrCheckRollupState
import expo.modules.goatpenrs.core.FfiPrCheckRun as NativePrCheckRun
import expo.modules.goatpenrs.core.FfiPrCheckStatus as NativePrCheckStatus
import expo.modules.goatpenrs.core.FfiPrDetail as NativePrDetail
import expo.modules.goatpenrs.core.FfiPrDetailInput as NativePrDetailInput
import expo.modules.goatpenrs.core.FfiPrFilter as NativePrFilter
import expo.modules.goatpenrs.core.FfiPrMergeableState as NativePrMergeableState
import expo.modules.goatpenrs.core.FfiPrReviewComment as NativePrReviewComment
import expo.modules.goatpenrs.core.FfiPrReviewEvent as NativePrReviewEvent
import expo.modules.goatpenrs.core.FfiPrState as NativePrState
import expo.modules.goatpenrs.core.FfiPrSummary as NativePrSummary
import expo.modules.goatpenrs.core.FfiRpcRequestSpec
import expo.modules.goatpenrs.core.GitWriteStoreHandle
import expo.modules.goatpenrs.core.PrStoreHandle
import si.goat.mobile.features.git.FfiGitCommitDraft
import si.goat.mobile.features.git.FfiGitConfirmationChallenge
import si.goat.mobile.features.git.FfiGitRepoSnapshot
import si.goat.mobile.features.git.FfiGitRpcRequestSpec
import si.goat.mobile.features.git.FfiGitWriteAction
import si.goat.mobile.features.git.FfiGitWriteChange
import si.goat.mobile.features.git.FfiGitWriteChangeBatch
import si.goat.mobile.features.git.RustGitWriteStoreBinding
import si.goat.mobile.features.prs.data.FfiPrChange
import si.goat.mobile.features.prs.data.FfiPrChangeBatch
import si.goat.mobile.features.prs.data.FfiPrCheckConclusion
import si.goat.mobile.features.prs.data.FfiPrCheckRollup
import si.goat.mobile.features.prs.data.FfiPrCheckRollupState
import si.goat.mobile.features.prs.data.FfiPrCheckRun
import si.goat.mobile.features.prs.data.FfiPrCheckStatus
import si.goat.mobile.features.prs.data.FfiPrDetail
import si.goat.mobile.features.prs.data.FfiPrDetailInput
import si.goat.mobile.features.prs.data.FfiPrFilter
import si.goat.mobile.features.prs.data.FfiPrMergeableState
import si.goat.mobile.features.prs.data.FfiPrReviewComment
import si.goat.mobile.features.prs.data.FfiPrReviewEvent
import si.goat.mobile.features.prs.data.FfiPrSnapshot
import si.goat.mobile.features.prs.data.FfiPrState
import si.goat.mobile.features.prs.data.FfiPrSummary
import si.goat.mobile.features.prs.data.RustPrStoreBinding

/**
 * Direct compile-time UniFFI bindings (zero reflection, 100% R8-safe) for `GitWriteStoreHandle`
 * and `PrStoreHandle`.
 */
internal object Wave2DirectGitAndPrUniFfi {
    fun createGitWriteStore(environmentId: String, repoPath: String): RustGitWriteStoreBinding? =
        try { DirectGitWriteStoreBinding(GitWriteStoreHandle(environmentId, repoPath)) } catch (_: LinkageError) { null }

    fun createPrStore(): RustPrStoreBinding? =
        try { DirectPrStoreBinding(PrStoreHandle()) } catch (_: LinkageError) { null }
}

private class DirectGitWriteStoreBinding(private val handle: GitWriteStoreHandle) : RustGitWriteStoreBinding {
    private fun FfiRpcRequestSpec.toDomain() = FfiGitRpcRequestSpec(
        environmentId = environmentId,
        method = method,
        paramsJson = paramsJson,
        timeoutMs = timeoutMs?.toLong(),
    )

    override fun applySnapshot(snapshot: FfiGitRepoSnapshot): Result<Unit> = runCatching {
        handle.applySnapshot(
            NativeGitRepoSnapshot(
                environmentId = snapshot.environmentId,
                repoPath = snapshot.repoPath,
                currentBranch = snapshot.currentBranch,
                hasMergeConflicts = snapshot.hasMergeConflicts,
                files = snapshot.files.map { f ->
                    NativeGitWorkingFile(
                        path = f.path,
                        status = NativeGitFileStatus.valueOf(f.status.name),
                        staged = f.staged,
                        unstaged = f.unstaged,
                        untracked = f.untracked,
                        conflicted = f.conflicted,
                    )
                },
                branches = snapshot.branches,
                worktrees = snapshot.worktrees.map { w ->
                    NativeGitWorktreeSummary(w.path, w.branch, w.headSha, w.isCurrent)
                },
            ),
        )
    }

    override fun selectForStage(paths: List<String>) = runCatching { handle.selectForStage(paths) }
    override fun selectForUnstage(paths: List<String>) = runCatching { handle.selectForUnstage(paths) }
    override fun toggleStageSelection(path: String) = runCatching { handle.toggleStageSelection(path) }
    override fun clearSelections() = runCatching { handle.clearSelections() }

    override fun setCommitDraft(subject: String, body: String, amend: Boolean) =
        runCatching { handle.setCommitDraft(subject, body, amend) }

    override fun commitDraft(): Result<FfiGitCommitDraft> = runCatching {
        val d = handle.commitDraft()
        FfiGitCommitDraft(d.subject, d.body, d.amend)
    }

    override fun buildStageRequest() = runCatching { handle.buildStageRequest().toDomain() }
    override fun buildUnstageRequest() = runCatching { handle.buildUnstageRequest().toDomain() }
    override fun buildCommitRequest() = runCatching { handle.buildCommitRequest().toDomain() }

    override fun buildCreateBranchRequest(branch: String, baseRef: String?, checkout: Boolean) =
        runCatching { handle.buildCreateBranchRequest(branch, baseRef, checkout).toDomain() }

    override fun buildCheckoutBranchRequest(branch: String) =
        runCatching { handle.buildCheckoutBranchRequest(branch).toDomain() }

    override fun buildCreateWorktreeRequest(branch: String, worktreePath: String, baseRef: String?) =
        runCatching { handle.buildCreateWorktreeRequest(branch, worktreePath, baseRef).toDomain() }

    override fun buildSwitchWorktreeRequest(worktreePath: String) =
        runCatching { handle.buildSwitchWorktreeRequest(worktreePath).toDomain() }

    override fun requestConfirmation(
        action: FfiGitWriteAction,
        targets: List<String>,
        nowMs: Long,
    ): Result<FfiGitConfirmationChallenge> = runCatching {
        val c = handle.requestConfirmation(NativeGitWriteAction.valueOf(action.name), targets, nowMs.coerceAtLeast(0L).toULong())
        FfiGitConfirmationChallenge(
            token = c.token,
            action = FfiGitWriteAction.valueOf(c.action.name),
            targetSummary = c.targetSummary,
            issuedAtMs = c.issuedAtMs.toLong(),
            expiresAtMs = c.expiresAtMs.toLong(),
        )
    }

    override fun buildDiscardRequest(paths: List<String>, confirmationToken: String?, nowMs: Long) =
        runCatching { handle.buildDiscardRequest(paths, confirmationToken, nowMs.coerceAtLeast(0L).toULong()).toDomain() }

    override fun buildStashRequest(
        message: String?,
        includeUntracked: Boolean,
        confirmationToken: String?,
        nowMs: Long,
    ) = runCatching {
        handle.buildStashRequest(message, includeUntracked, confirmationToken, nowMs.coerceAtLeast(0L).toULong()).toDomain()
    }

    override fun drainChanges(byteBudget: Long): Result<FfiGitWriteChangeBatch> = runCatching {
        val b = handle.drainChanges(byteBudget.coerceAtLeast(0L).toULong())
        FfiGitWriteChangeBatch(
            fromRevision = b.fromRevision.toLong(),
            revision = b.revision.toLong(),
            changes = b.changes.map { c ->
                when (c) {
                    is NativeGitWriteChange.SnapshotHydrated ->
                        FfiGitWriteChange.SnapshotHydrated(c.currentBranch, c.fileCount.toLong(), c.hasMergeConflicts)
                    is NativeGitWriteChange.SelectionUpdated ->
                        FfiGitWriteChange.SelectionUpdated(c.stageCount.toLong(), c.unstageCount.toLong())
                    is NativeGitWriteChange.CommitDraftUpdated ->
                        FfiGitWriteChange.CommitDraftUpdated(c.hasSubject, c.amend)
                    is NativeGitWriteChange.ConfirmationIssued ->
                        FfiGitWriteChange.ConfirmationIssued(
                            FfiGitWriteAction.valueOf(c.action.name), c.targetSummary, c.expiresAtMs.toLong(),
                        )
                    is NativeGitWriteChange.ConfirmationConsumed ->
                        FfiGitWriteChange.ConfirmationConsumed(FfiGitWriteAction.valueOf(c.action.name))
                    is NativeGitWriteChange.RequestBuilt ->
                        FfiGitWriteChange.RequestBuilt(FfiGitWriteAction.valueOf(c.action.name), c.method)
                }
            },
            hasMore = b.hasMore,
        )
    }
}

private class DirectPrStoreBinding(private val handle: PrStoreHandle) : RustPrStoreBinding {
    private fun FfiPrCheckRun.toNative() = NativePrCheckRun(
        checkId = checkId,
        name = name,
        status = NativePrCheckStatus.valueOf(status.name),
        conclusion = NativePrCheckConclusion.valueOf(conclusion.name),
        detailsUrl = detailsUrl,
        updatedAtMs = updatedAtMs?.coerceAtLeast(0L)?.toULong(),
    )

    private fun NativePrCheckRun.toDomain() = FfiPrCheckRun(
        checkId = checkId,
        name = name,
        status = FfiPrCheckStatus.valueOf(status.name),
        conclusion = FfiPrCheckConclusion.valueOf(conclusion.name),
        detailsUrl = detailsUrl,
        updatedAtMs = updatedAtMs?.toLong(),
    )

    private fun NativePrCheckRollup.toDomain() = FfiPrCheckRollup(
        state = FfiPrCheckRollupState.valueOf(state.name),
        total = total.toInt(),
        passed = passed.toInt(),
        failed = failed.toInt(),
        pending = pending.toInt(),
        skipped = skipped.toInt(),
        neutral = neutral.toInt(),
        cancelled = cancelled.toInt(),
    )

    private fun FfiPrReviewComment.toNative() = NativePrReviewComment(
        commentId = commentId,
        author = author,
        body = body,
        path = path,
        line = line?.coerceAtLeast(0)?.toUInt(),
        resolved = resolved,
        createdAtMs = createdAtMs.coerceAtLeast(0L).toULong(),
        event = event?.let { NativePrReviewEvent.valueOf(it.name) },
    )

    private fun NativePrReviewComment.toDomain() = FfiPrReviewComment(
        commentId = commentId,
        author = author,
        body = body,
        path = path,
        line = line?.toInt(),
        resolved = resolved,
        createdAtMs = createdAtMs.toLong(),
        event = event?.let { FfiPrReviewEvent.valueOf(it.name) },
    )

    private fun NativePrSummary.toDomain() = FfiPrSummary(
        prId = prId,
        repo = repo,
        number = number.toLong(),
        title = title,
        author = author,
        state = FfiPrState.valueOf(state.name),
        mergeable = FfiPrMergeableState.valueOf(mergeable.name),
        headRef = headRef,
        baseRef = baseRef,
        headSha = headSha,
        observedSeq = observedSeq.toLong(),
        watched = watched,
        checkRollup = checkRollup.toDomain(),
        commentCount = commentCount.toInt(),
        unresolvedCommentCount = unresolvedCommentCount.toInt(),
        updatedAtMs = updatedAtMs.toLong(),
    )

    private fun NativePrDetail.toDomain() = FfiPrDetail(
        summary = summary.toDomain(),
        body = body,
        url = url,
        checks = checks.map { it.toDomain() },
        reviewComments = reviewComments.map { it.toDomain() },
    )

    private fun FfiPrFilter.toNative() = NativePrFilter(
        state = state?.let { NativePrState.valueOf(it.name) },
        repo = repo,
        watchedOnly = watchedOnly,
        searchQuery = searchQuery,
    )

    private fun NativePrFilter.toDomain() = FfiPrFilter(
        state = state?.let { FfiPrState.valueOf(it.name) },
        repo = repo,
        watchedOnly = watchedOnly,
        searchQuery = searchQuery,
    )

    override fun upsertPr(input: FfiPrDetailInput): Result<FfiPrDetail> = runCatching {
        handle.upsertPr(
            NativePrDetailInput(
                prId = input.prId,
                repo = input.repo,
                number = input.number.coerceAtLeast(0L).toULong(),
                title = input.title,
                body = input.body,
                author = input.author,
                url = input.url,
                state = NativePrState.valueOf(input.state.name),
                mergeable = NativePrMergeableState.valueOf(input.mergeable.name),
                headRef = input.headRef,
                baseRef = input.baseRef,
                headSha = input.headSha,
                observedSeq = input.observedSeq.coerceAtLeast(0L).toULong(),
                watched = input.watched,
                checks = input.checks.map { it.toNative() },
                reviewComments = input.reviewComments.map { it.toNative() },
                updatedAtMs = input.updatedAtMs.coerceAtLeast(0L).toULong(),
            ),
        ).toDomain()
    }

    override fun upsertChecks(prId: String, expectedHeadSha: String, checks: List<FfiPrCheckRun>): Result<FfiPrCheckRollup> =
        runCatching { handle.upsertChecks(prId, expectedHeadSha, checks.map { it.toNative() }).toDomain() }

    override fun upsertReviewComments(prId: String, comments: List<FfiPrReviewComment>): Result<Int> =
        runCatching { handle.upsertReviewComments(prId, comments.map { it.toNative() }).toInt() }

    override fun setMergeableState(prId: String, expectedHeadSha: String, mergeable: FfiPrMergeableState): Result<Unit> =
        runCatching { handle.setMergeableState(prId, expectedHeadSha, NativePrMergeableState.valueOf(mergeable.name)) }

    override fun setWatched(prId: String, watched: Boolean): Result<Boolean> =
        runCatching { handle.setWatched(prId, watched) }

    override fun removePr(prId: String): Result<Boolean> = runCatching { handle.removePr(prId) }

    override fun setFilter(filter: FfiPrFilter): Result<List<FfiPrSummary>> =
        runCatching { handle.setFilter(filter.toNative()).map { it.toDomain() } }

    override fun filteredList(filter: FfiPrFilter): Result<List<FfiPrSummary>> =
        runCatching { handle.filteredList(filter.toNative()).map { it.toDomain() } }

    override fun detail(prId: String): Result<FfiPrDetail> = runCatching { handle.detail(prId).toDomain() }

    override fun snapshot(): Result<FfiPrSnapshot> = runCatching {
        val s = handle.snapshot()
        FfiPrSnapshot(
            revision = s.revision.toLong(),
            filter = s.filter.toDomain(),
            totalCount = s.totalCount.toInt(),
            watchedCount = s.watchedCount.toInt(),
            items = s.items.map { it.toDomain() },
        )
    }

    override fun revision(): Result<Long> = runCatching { handle.revision().toLong() }
    override fun pendingChanges(): Result<Long> = runCatching { handle.pendingChanges().toLong() }

    override fun drainChanges(byteBudget: Long): Result<FfiPrChangeBatch> = runCatching {
        val b = handle.drainChanges(byteBudget.coerceAtLeast(0L).toULong())
        FfiPrChangeBatch(
            fromRevision = b.fromRevision.toLong(),
            revision = b.revision.toLong(),
            changes = b.changes.map { c ->
                when (c) {
                    is NativePrChange.PrUpserted -> FfiPrChange.PrUpserted(
                        c.prId, c.repo, FfiPrState.valueOf(c.state.name),
                        FfiPrMergeableState.valueOf(c.mergeable.name), FfiPrCheckRollupState.valueOf(c.rollupState.name),
                    )
                    is NativePrChange.ChecksUpdated -> FfiPrChange.ChecksUpdated(c.prId, c.headSha, c.rollup.toDomain())
                    is NativePrChange.CommentsUpdated ->
                        FfiPrChange.CommentsUpdated(c.prId, c.commentCount.toInt(), c.unresolvedCount.toInt())
                    is NativePrChange.MergeableChanged ->
                        FfiPrChange.MergeableChanged(c.prId, c.headSha, FfiPrMergeableState.valueOf(c.mergeable.name))
                    is NativePrChange.WatchChanged -> FfiPrChange.WatchChanged(c.prId, c.watched)
                    is NativePrChange.PrRemoved -> FfiPrChange.PrRemoved(c.prId)
                    is NativePrChange.FilterChanged -> FfiPrChange.FilterChanged
                }
            },
            hasMore = b.hasMore,
        )
    }
}
