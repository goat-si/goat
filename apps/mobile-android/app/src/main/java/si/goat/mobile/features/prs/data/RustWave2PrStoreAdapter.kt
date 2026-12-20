package si.goat.mobile.features.prs.data

import java.util.TreeMap
import si.goat.mobile.core.ffi.Wave2DirectGitAndPrUniFfi

/** Exact UniFFI mirrors for `crates/goat2-client-ffi/src/domains_mvp_ffi/{prs,prs_types}.rs`. */
enum class FfiPrState { OPEN, DRAFT, MERGED, CLOSED }
enum class FfiPrMergeableState { MERGEABLE, CONFLICTING, BEHIND, BLOCKED, UNKNOWN }
enum class FfiPrCheckStatus { QUEUED, IN_PROGRESS, COMPLETED }
enum class FfiPrCheckConclusion { SUCCESS, FAILURE, NEUTRAL, CANCELLED, TIMED_OUT, SKIPPED, ACTION_REQUIRED, PENDING }
enum class FfiPrCheckRollupState { EMPTY, PASSING, PENDING, FAILING, CANCELLED }
enum class FfiPrReviewEvent { COMMENT, APPROVE, REQUEST_CHANGES }

data class FfiPrCheckRun(val checkId: String, val name: String, val status: FfiPrCheckStatus, val conclusion: FfiPrCheckConclusion, val detailsUrl: String? = null, val updatedAtMs: Long? = null)
data class FfiPrCheckRollup(val state: FfiPrCheckRollupState = FfiPrCheckRollupState.EMPTY, val total: Int = 0, val passed: Int = 0, val failed: Int = 0, val pending: Int = 0, val skipped: Int = 0, val neutral: Int = 0, val cancelled: Int = 0)
data class FfiPrReviewComment(val commentId: String, val author: String, val body: String, val path: String? = null, val line: Int? = null, val resolved: Boolean = false, val createdAtMs: Long = 0L, val event: FfiPrReviewEvent? = null)
data class FfiPrSummary(
    val prId: String, val repo: String, val number: Long, val title: String, val author: String, val state: FfiPrState,
    val mergeable: FfiPrMergeableState, val headRef: String, val baseRef: String, val headSha: String, val observedSeq: Long,
    val watched: Boolean, val checkRollup: FfiPrCheckRollup, val commentCount: Int, val unresolvedCommentCount: Int, val updatedAtMs: Long,
)
data class FfiPrDetail(val summary: FfiPrSummary, val body: String, val url: String?, val checks: List<FfiPrCheckRun>, val reviewComments: List<FfiPrReviewComment>)
data class FfiPrDetailInput(
    val prId: String, val repo: String, val number: Long, val title: String, val body: String, val author: String,
    val url: String?, val state: FfiPrState, val mergeable: FfiPrMergeableState, val headRef: String, val baseRef: String,
    val headSha: String, val observedSeq: Long, val watched: Boolean?, val checks: List<FfiPrCheckRun>,
    val reviewComments: List<FfiPrReviewComment>, val updatedAtMs: Long,
)
data class FfiPrFilter(val state: FfiPrState? = null, val repo: String? = null, val watchedOnly: Boolean = false, val searchQuery: String? = null)
data class FfiPrSnapshot(val revision: Long, val filter: FfiPrFilter, val totalCount: Int, val watchedCount: Int, val items: List<FfiPrSummary>)
data class FfiPrChangeBatch(val fromRevision: Long, val revision: Long, val changes: List<FfiPrChange>, val hasMore: Boolean)

sealed interface FfiPrChange {
    data class PrUpserted(val prId: String, val repo: String, val state: FfiPrState, val mergeable: FfiPrMergeableState, val rollupState: FfiPrCheckRollupState) : FfiPrChange
    data class ChecksUpdated(val prId: String, val headSha: String, val rollup: FfiPrCheckRollup) : FfiPrChange
    data class CommentsUpdated(val prId: String, val commentCount: Int, val unresolvedCount: Int) : FfiPrChange
    data class MergeableChanged(val prId: String, val headSha: String, val mergeable: FfiPrMergeableState) : FfiPrChange
    data class WatchChanged(val prId: String, val watched: Boolean) : FfiPrChange
    data class PrRemoved(val prId: String) : FfiPrChange
    data object FilterChanged : FfiPrChange
}

/** R8-safe, zero-reflection contract matching `expo.modules.goatpenrs.core.PrStoreHandle`. */
interface RustPrStoreBinding {
    fun upsertPr(input: FfiPrDetailInput): Result<FfiPrDetail>
    fun upsertChecks(prId: String, expectedHeadSha: String, checks: List<FfiPrCheckRun>): Result<FfiPrCheckRollup>
    fun upsertReviewComments(prId: String, comments: List<FfiPrReviewComment>): Result<Int>
    fun setMergeableState(prId: String, expectedHeadSha: String, mergeable: FfiPrMergeableState): Result<Unit>
    fun setWatched(prId: String, watched: Boolean): Result<Boolean>
    fun removePr(prId: String): Result<Boolean>
    fun setFilter(filter: FfiPrFilter): Result<List<FfiPrSummary>>
    fun filteredList(filter: FfiPrFilter): Result<List<FfiPrSummary>>
    fun detail(prId: String): Result<FfiPrDetail>
    fun snapshot(): Result<FfiPrSnapshot>
    fun revision(): Result<Long>
    fun pendingChanges(): Result<Long>
    fun drainChanges(byteBudget: Long): Result<FfiPrChangeBatch>
}

/**
 * Domain-local R8-safe adapter for Rust `PrStoreHandle` via direct compile-time UniFFI bindings
 * (`Wave2DirectGitAndPrUniFfi`) with JVM-only `LinkageError` fallback.
 */
class RustWave2PrStoreAdapter private constructor(
    private val binding: RustPrStoreBinding,
) : RustPrStoreBinding by binding {

    fun upsertListEntry(entry: PullRequestListEntry, observedSeq: Long, watched: Boolean? = null): Result<FfiPrDetail> = upsertPr(
        FfiPrDetailInput(
            prId = "${entry.host.lowercase()}:${entry.repository.lowercase()}:${entry.number}",
            repo = entry.repository, number = entry.number.toLong(), title = entry.title, body = "",
            author = entry.author?.login.orEmpty(), url = entry.url.takeIf { it.isNotBlank() },
            state = toFfiState(entry.state, entry.isDraft), mergeable = toFfiMergeable(entry.mergeability),
            headRef = entry.headBranch, baseRef = entry.baseBranch, headSha = "entry-${entry.number}-${entry.updatedAt.ifBlank { "0" }}",
            observedSeq = observedSeq, watched = watched, checks = emptyList(), reviewComments = emptyList(),
            updatedAtMs = PullRequestTime.epochMillis(entry.updatedAt),
        ),
    )

    fun upsertDetailModel(detail: PullRequestDetail, observedSeq: Long): Result<FfiPrDetail> = upsertPr(
        FfiPrDetailInput(
            prId = "${detail.repository.lowercase()}:${detail.number}",
            repo = detail.repository, number = detail.number.toLong(), title = detail.title, body = detail.body,
            author = detail.author?.login.orEmpty(), url = detail.url.takeIf { it.isNotBlank() },
            state = toFfiState(detail.state, detail.isDraft), mergeable = toFfiMergeable(detail.mergeability),
            headRef = detail.headBranch, baseRef = detail.baseBranch, headSha = detail.headSha?.takeIf { it.isNotBlank() } ?: "detail-${detail.number}",
            observedSeq = observedSeq, watched = null,
            checks = detail.checks.mapIndexed { idx, c -> toFfiCheckRun("chk-$idx-${c.name}", c) },
            reviewComments = emptyList(), updatedAtMs = PullRequestTime.epochMillis(detail.updatedAt),
        ),
    )

    companion object {
        private val defaultBindingFactory: () -> RustPrStoreBinding = {
            Wave2DirectGitAndPrUniFfi.createPrStore() ?: LocalPrStoreBinding()
        }

        @Volatile
        private var bindingFactory: () -> RustPrStoreBinding = defaultBindingFactory

        fun create(): RustWave2PrStoreAdapter = RustWave2PrStoreAdapter(bindingFactory())
        fun installDirectFactory(factory: () -> RustPrStoreBinding) { bindingFactory = factory }
        internal fun resetBindingFactoryForTests() { bindingFactory = defaultBindingFactory }

        fun toFfiState(state: PullRequestState, isDraft: Boolean): FfiPrState = when {
            state == PullRequestState.MERGED -> FfiPrState.MERGED
            state == PullRequestState.CLOSED -> FfiPrState.CLOSED
            isDraft -> FfiPrState.DRAFT
            else -> FfiPrState.OPEN
        }

        fun toFfiMergeable(mergeability: PullRequestMergeability): FfiPrMergeableState = when (mergeability) {
            PullRequestMergeability.MERGEABLE -> FfiPrMergeableState.MERGEABLE
            PullRequestMergeability.CONFLICTING -> FfiPrMergeableState.CONFLICTING
            PullRequestMergeability.UNKNOWN -> FfiPrMergeableState.UNKNOWN
        }

        fun toFfiCheckRun(checkId: String, check: PullRequestCheck): FfiPrCheckRun {
            val (status, conclusion) = when (check.status) {
                PullRequestCheckStatus.PENDING -> FfiPrCheckStatus.IN_PROGRESS to FfiPrCheckConclusion.PENDING
                PullRequestCheckStatus.SUCCESS -> FfiPrCheckStatus.COMPLETED to FfiPrCheckConclusion.SUCCESS
                PullRequestCheckStatus.FAILURE -> FfiPrCheckStatus.COMPLETED to FfiPrCheckConclusion.FAILURE
                PullRequestCheckStatus.ACTION_REQUIRED -> FfiPrCheckStatus.COMPLETED to FfiPrCheckConclusion.ACTION_REQUIRED
                PullRequestCheckStatus.SKIPPED -> FfiPrCheckStatus.COMPLETED to FfiPrCheckConclusion.SKIPPED
                PullRequestCheckStatus.NEUTRAL -> FfiPrCheckStatus.COMPLETED to FfiPrCheckConclusion.NEUTRAL
                PullRequestCheckStatus.CANCELLED -> FfiPrCheckStatus.COMPLETED to FfiPrCheckConclusion.CANCELLED
            }
            return FfiPrCheckRun(checkId, check.name, status, conclusion, check.url)
        }

        fun computeCheckRollup(checks: List<FfiPrCheckRun>): FfiPrCheckRollup {
            if (checks.isEmpty()) return FfiPrCheckRollup()
            var passed = 0; var failed = 0; var pending = 0; var skipped = 0; var neutral = 0; var cancelled = 0
            for (c in checks) {
                if (c.status != FfiPrCheckStatus.COMPLETED) { pending++; continue }
                when (c.conclusion) {
                    FfiPrCheckConclusion.SUCCESS -> passed++
                    FfiPrCheckConclusion.FAILURE, FfiPrCheckConclusion.TIMED_OUT, FfiPrCheckConclusion.ACTION_REQUIRED -> failed++
                    FfiPrCheckConclusion.PENDING -> pending++
                    FfiPrCheckConclusion.SKIPPED -> skipped++
                    FfiPrCheckConclusion.NEUTRAL -> neutral++
                    FfiPrCheckConclusion.CANCELLED -> cancelled++
                }
            }
            val state = when { failed > 0 -> FfiPrCheckRollupState.FAILING; pending > 0 -> FfiPrCheckRollupState.PENDING; cancelled > 0 -> FfiPrCheckRollupState.CANCELLED; else -> FfiPrCheckRollupState.PASSING }
            return FfiPrCheckRollup(state, checks.size, passed, failed, pending, skipped, neutral, cancelled)
        }
    }
}

private class LocalPrStoreBinding : RustPrStoreBinding {
    private val lock = Any()
    private val prs = TreeMap<String, FfiPrDetail>()
    private val pending = ArrayDeque<Pair<Long, FfiPrChange>>()
    private var activeFilter = FfiPrFilter()
    private var rev = 0L; private var deliveredRev = 0L

    override fun upsertPr(input: FfiPrDetailInput) = synchronized(lock) {
        runCatching {
            require(input.prId.isNotBlank() && input.repo.isNotBlank() && input.headSha.isNotBlank()) { "prId/repo/headSha must not be empty" }
            val existing = prs[input.prId]
            if (existing != null) {
                require(input.observedSeq >= existing.summary.observedSeq) { "StaleObservation for ${input.prId}" }
                if (input.observedSeq == existing.summary.observedSeq) require(input.headSha == existing.summary.headSha) { "StaleHeadSha for ${input.prId}" }
            }
            val watched = input.watched ?: existing?.summary?.watched ?: false
            val checks = input.checks.sortedWith(compareBy<FfiPrCheckRun> { it.name }.thenBy { it.checkId })
            val rollup = RustWave2PrStoreAdapter.computeCheckRollup(checks)
            val comments = input.reviewComments.sortedWith(compareBy<FfiPrReviewComment> { it.createdAtMs }.thenBy { it.commentId })
            val detail = FfiPrDetail(
                FfiPrSummary(
                    input.prId, input.repo, input.number, input.title, input.author, input.state, input.mergeable,
                    input.headRef, input.baseRef, input.headSha, input.observedSeq, watched, rollup,
                    comments.size, comments.count { !it.resolved }, input.updatedAtMs,
                ),
                input.body, input.url, checks, comments,
            )
            prs[input.prId] = detail
            pushChange(FfiPrChange.PrUpserted(input.prId, input.repo, input.state, input.mergeable, rollup.state))
            detail
        }
    }

    override fun upsertChecks(prId: String, expectedHeadSha: String, checks: List<FfiPrCheckRun>) = synchronized(lock) {
        runCatching {
            require(expectedHeadSha.isNotBlank()) { "expectedHeadSha must not be empty" }
            val pr = prs[prId] ?: error("NotFound: $prId")
            require(pr.summary.headSha == expectedHeadSha) { "StaleHeadSha: $prId" }
            val sorted = checks.sortedWith(compareBy<FfiPrCheckRun> { it.name }.thenBy { it.checkId })
            val rollup = RustWave2PrStoreAdapter.computeCheckRollup(sorted)
            prs[prId] = pr.copy(summary = pr.summary.copy(checkRollup = rollup), checks = sorted)
            pushChange(FfiPrChange.ChecksUpdated(prId, expectedHeadSha, rollup))
            rollup
        }
    }

    override fun upsertReviewComments(prId: String, comments: List<FfiPrReviewComment>) = synchronized(lock) {
        runCatching {
            val pr = prs[prId] ?: error("NotFound: $prId")
            val sorted = comments.sortedWith(compareBy<FfiPrReviewComment> { it.createdAtMs }.thenBy { it.commentId })
            val unresolved = sorted.count { !it.resolved }
            prs[prId] = pr.copy(summary = pr.summary.copy(commentCount = sorted.size, unresolvedCommentCount = unresolved), reviewComments = sorted)
            pushChange(FfiPrChange.CommentsUpdated(prId, sorted.size, unresolved))
            sorted.size
        }
    }

    override fun setMergeableState(prId: String, expectedHeadSha: String, mergeable: FfiPrMergeableState) = synchronized(lock) {
        runCatching {
            val pr = prs[prId] ?: error("NotFound: $prId")
            require(pr.summary.headSha == expectedHeadSha) { "StaleHeadSha: $prId" }
            if (pr.summary.mergeable != mergeable) {
                prs[prId] = pr.copy(summary = pr.summary.copy(mergeable = mergeable))
                pushChange(FfiPrChange.MergeableChanged(prId, expectedHeadSha, mergeable))
            }
        }
    }

    override fun setWatched(prId: String, watched: Boolean) = synchronized(lock) {
        runCatching {
            val pr = prs[prId] ?: error("NotFound: $prId")
            if (pr.summary.watched != watched) {
                prs[prId] = pr.copy(summary = pr.summary.copy(watched = watched))
                pushChange(FfiPrChange.WatchChanged(prId, watched))
            }
            watched
        }
    }

    override fun removePr(prId: String) = synchronized(lock) {
        if (prs.remove(prId) == null) Result.success(false) else { pushChange(FfiPrChange.PrRemoved(prId)); Result.success(true) }
    }

    override fun setFilter(filter: FfiPrFilter) = synchronized(lock) {
        if (activeFilter != filter) { activeFilter = filter; pushChange(FfiPrChange.FilterChanged) }
        Result.success(projectFiltered(activeFilter))
    }

    override fun filteredList(filter: FfiPrFilter) = synchronized(lock) { Result.success(projectFiltered(filter)) }
    override fun detail(prId: String) = synchronized(lock) { prs[prId]?.let { Result.success(it) } ?: Result.failure(IllegalArgumentException("NotFound: $prId")) }
    override fun snapshot() = synchronized(lock) { Result.success(FfiPrSnapshot(rev, activeFilter, prs.size, prs.values.count { it.summary.watched }, projectFiltered(activeFilter))) }
    override fun revision() = synchronized(lock) { Result.success(rev) }
    override fun pendingChanges() = synchronized(lock) { Result.success(pending.size.toLong()) }

    override fun drainChanges(byteBudget: Long) = synchronized(lock) {
        val from = deliveredRev; val out = mutableListOf<FfiPrChange>(); var used = 0L; var last = from
        while (pending.isNotEmpty() && (out.isEmpty() || used + 64L <= byteBudget)) {
            val (r, c) = pending.removeFirst(); used += 64L; last = r; out += c
        }
        deliveredRev = if (pending.isEmpty()) rev else last
        Result.success(FfiPrChangeBatch(from, deliveredRev, out, pending.isNotEmpty()))
    }

    private fun projectFiltered(filter: FfiPrFilter): List<FfiPrSummary> {
        val repoFilter = filter.repo?.trim()?.takeIf { it.isNotEmpty() }?.lowercase()
        val query = filter.searchQuery?.trim()?.takeIf { it.isNotEmpty() }?.lowercase()
        return prs.values.map { it.summary }.filter { s ->
            (filter.state == null || s.state == filter.state) && (!filter.watchedOnly || s.watched) &&
                (repoFilter == null || s.repo.lowercase() == repoFilter) &&
                (query == null || s.title.lowercase().contains(query) || s.repo.lowercase().contains(query) ||
                    s.author.lowercase().contains(query) || s.headRef.lowercase().contains(query) || "#${s.number}".contains(query))
        }.sortedWith(compareByDescending<FfiPrSummary> { it.updatedAtMs }.thenBy { it.prId })
    }

    private fun pushChange(c: FfiPrChange) { rev += 1L; pending.addLast(rev to c) }
}
