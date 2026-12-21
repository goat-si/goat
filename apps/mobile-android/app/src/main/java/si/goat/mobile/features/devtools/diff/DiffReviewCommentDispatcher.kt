package si.goat.mobile.features.devtools.diff

import java.net.URI
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
import si.goat.mobile.features.prs.data.PullRequestReviewCommentDraft
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestReviewVerdict
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestSubmitReviewInput
import si.goat.mobile.features.prs.data.PullRequestTarget

sealed interface DiffInlinePrCommentOutcome {
    data class Posted(val ref: PullRequestRef) : DiffInlinePrCommentOutcome
    data object NoLinkedPr : DiffInlinePrCommentOutcome
    data class Skipped(val reason: String) : DiffInlinePrCommentOutcome
    data class Failed(val message: String) : DiffInlinePrCommentOutcome
}

data class DiffInlinePrCommentEvent(
    val threadKey: String,
    val outcome: DiffInlinePrCommentOutcome,
)

internal sealed interface LinkedPrLookupResult {
    data class Found(val ref: PullRequestRef) : LinkedPrLookupResult
    data object None : LinkedPrLookupResult
    data class Error(val message: String) : LinkedPrLookupResult
}

/**
 * Wires inline diff-line review comment submission from [DiffViewerScreen] / [DevToolsDestinations]
 * into canonical linked-PR review submission (`pull_request_submit_review`) and refresh signals.
 */
object DiffReviewCommentDispatcher {
    private val _outcomes = MutableSharedFlow<DiffInlinePrCommentEvent>(extraBufferCapacity = 32)
    val outcomes: SharedFlow<DiffInlinePrCommentEvent> = _outcomes.asSharedFlow()

    fun toPullRequestReviewPosition(target: DiffLineCommentTarget): PullRequestReviewPosition? {
        val line = target.line
        return when (line.kind) {
            DiffLineKind.ADDITION -> line.newLine?.takeIf { it > 0 }?.let { PullRequestReviewPosition.Added(it) }
            DiffLineKind.DELETION -> line.oldLine?.takeIf { it > 0 }?.let { PullRequestReviewPosition.Deleted(it) }
            DiffLineKind.CONTEXT -> {
                val oldLine = line.oldLine?.takeIf { it > 0 }
                val newLine = line.newLine?.takeIf { it > 0 }
                if (oldLine != null && newLine != null) {
                    PullRequestReviewPosition.Context(oldLine, newLine, PullRequestDiffSide.RIGHT)
                } else {
                    newLine?.let { PullRequestReviewPosition.Added(it) }
                        ?: oldLine?.let { PullRequestReviewPosition.Deleted(it) }
                }
            }
            DiffLineKind.NO_NEWLINE -> null
        }
    }

    internal suspend fun lookupLinkedPrRef(
        coreClient: GoatCoreClient,
        environmentId: String,
        threadId: String,
    ): LinkedPrLookupResult {
        val envId = environmentId.trim()
        val rawTid = HostScopedThreadId.parse(threadId, envId).threadId.trim()
        if (envId.isEmpty() || rawTid.isEmpty()) return LinkedPrLookupResult.None
        val result = try {
            coreClient.loadThreadPullRequests(envId, rawTid)
        } catch (ce: CancellationException) {
            throw ce
        } catch (ex: Exception) {
            return LinkedPrLookupResult.Error(ex.message ?: "Failed to load linked pull requests.")
        }
        val linked = when (result) {
            is CoreValueResult.Success -> result.value
            is CoreValueResult.Failure -> {
                return if (result.isUnavailable) LinkedPrLookupResult.None else LinkedPrLookupResult.Error(result.message)
            }
        }
        val valid = linked.filter { '/' in it.repository && it.number > 0 }
        val chosen = valid.firstOrNull { it.snapshot?.state == PullRequestState.OPEN }
            ?: valid.firstOrNull()
            ?: return LinkedPrLookupResult.None
        val host = runCatching { URI(chosen.url).host }.getOrNull()?.takeIf { it.isNotBlank() }
        return LinkedPrLookupResult.Found(
            PullRequestRef(
                environmentId = envId,
                projectId = chosen.projectId.orEmpty(),
                repository = chosen.repository,
                number = chosen.number,
                host = host,
            ),
        )
    }

    suspend fun resolveLinkedPrRef(
        coreClient: GoatCoreClient,
        environmentId: String,
        threadId: String,
    ): PullRequestRef? = (lookupLinkedPrRef(coreClient, environmentId, threadId) as? LinkedPrLookupResult.Found)?.ref

    suspend fun submitInlinePrReviewComment(
        coreClient: GoatCoreClient,
        environmentId: String,
        threadId: String,
        target: DiffLineCommentTarget,
        commentBody: String,
        emitOutcomeKey: String? = null,
        cachedPrRef: PullRequestRef? = null,
    ): DiffInlinePrCommentOutcome {
        val trimmed = commentBody.trim()
        if (trimmed.isEmpty()) {
            return DiffInlinePrCommentOutcome.Skipped("Comment is empty.")
        }
        val position = toPullRequestReviewPosition(target)
            ?: return DiffInlinePrCommentOutcome.Skipped("Selected diff line has no anchorable line number.")
        val prRef = cachedPrRef ?: when (val lookup = lookupLinkedPrRef(coreClient, environmentId, threadId)) {
            is LinkedPrLookupResult.Found -> lookup.ref
            is LinkedPrLookupResult.None -> return DiffInlinePrCommentOutcome.NoLinkedPr
            is LinkedPrLookupResult.Error -> {
                val failed = DiffInlinePrCommentOutcome.Failed(lookup.message)
                emitOutcomeKey?.takeIf { it.isNotBlank() }?.let { key ->
                    _outcomes.tryEmit(DiffInlinePrCommentEvent(threadKey = key, outcome = failed))
                }
                return failed
            }
        }
        val expectedHeadSha = try {
            (coreClient.loadPullRequestDetail(prRef) as? CoreValueResult.Success)?.value?.headSha
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Exception) {
            null
        }?.takeIf { it.isNotBlank() }

        val result = try {
            coreClient.submitPullRequestReview(
                PullRequestSubmitReviewInput(
                    ref = prRef,
                    verdict = PullRequestReviewVerdict.COMMENT,
                    body = "",
                    comments = listOf(
                        PullRequestReviewCommentDraft(
                            path = target.filePath,
                            position = position,
                            body = trimmed,
                        ),
                    ),
                    expectedHeadSha = expectedHeadSha,
                ),
            )
        } catch (ce: CancellationException) {
            throw ce
        } catch (ex: Exception) {
            CoreValueResult.Failure(ex.message ?: "Failed to submit inline PR review comment.")
        }

        val outcome = when (result) {
            is CoreValueResult.Success -> {
                PullRequestRefreshSignals.changed(
                    PullRequestTarget(
                        environmentId = prRef.environmentId,
                        projectId = prRef.projectId,
                        repository = prRef.repository,
                        number = prRef.number,
                    ),
                )
                DiffInlinePrCommentOutcome.Posted(prRef)
            }
            is CoreValueResult.Failure -> DiffInlinePrCommentOutcome.Failed(result.message)
        }
        emitOutcomeKey?.takeIf { it.isNotBlank() }?.let { key ->
            _outcomes.tryEmit(DiffInlinePrCommentEvent(threadKey = key, outcome = outcome))
        }
        return outcome
    }
}
