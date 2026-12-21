package si.goat.mobile.features.prs.data

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.map

/**
 * Tells every screen showing a pull request that a write on it succeeded, so the detail card, its Activity tab and an
 * open discussion read it again, as RN refreshes the detail and activity queries after an edit or review
 * (PullRequestEditScreen.tsx:117, PullRequestReviewSheet.tsx:37).
 */
object PullRequestRefreshSignals {
    private val changes = MutableSharedFlow<String>(extraBufferCapacity = 64)

    private fun key(target: PullRequestTarget) =
        listOf(target.environmentId, target.repository, target.number.toString()).joinToString("\u001F")

    /** Call after a successful write on [target]. */
    fun changed(target: PullRequestTarget) {
        changes.tryEmit(key(target))
    }

    /** Emits once per successful write on any pull request (the list re-reads its rows). */
    val anyChange: Flow<Unit> get() = changes.map { }

    /** Emits once per successful write on [target]. */
    fun changes(target: PullRequestTarget): Flow<Unit> {
        val wanted = key(target)
        return changes.filter { it == wanted }.map { }
    }

    /** Emits once per successful write on any currently tracked target (e.g. initial or fallback). */
    fun changesFor(targets: () -> Collection<PullRequestTarget>): Flow<Unit> =
        changes.filter { emitted -> targets().any { key(it) == emitted } }.map { }
}
