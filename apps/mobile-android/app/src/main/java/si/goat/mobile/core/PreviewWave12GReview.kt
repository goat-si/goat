package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.features.reviewdecisions.DecisionEnvironment
import si.goat.mobile.features.reviewdecisions.DecisionHistoryPage
import si.goat.mobile.features.reviewdecisions.DecisionHistoryQuery
import si.goat.mobile.features.reviewdecisions.DecisionProjectScope
import si.goat.mobile.features.reviewdecisions.DecisionStatus
import si.goat.mobile.features.reviewdecisions.PreviewReviewDecisionsRepository
import si.goat.mobile.features.reviewdecisions.ReviewDiffParser

/**
 * Preview/Demo implementation of [Wave12GReviewCoreCalls] reusing
 * [PreviewReviewDecisionsRepository] sample data. Never used in live production builds.
 */
internal class PreviewWave12GReview(
    private val previewRepository: PreviewReviewDecisionsRepository = PreviewReviewDecisionsRepository(),
) : Wave12GReviewCoreCalls {
    private val environments = listOf(
        DecisionEnvironment(
            environmentId = "env-studio",
            label = "Mac Studio",
            connected = true,
        ),
    )

    private val projects = listOf(
        DecisionProjectScope(
            key = "proj-goat",
            label = "goat",
            environmentIds = setOf("env-studio"),
        ),
    )

    private val _liveDecisionInbox = MutableStateFlow<CoreValueResult<LiveDecisionInboxSnapshot>>(
        CoreValueResult.Success(buildSampleLiveSnapshot()),
    )

    private val _decisionInboxSummary = MutableStateFlow(summarizeLiveInbox(_liveDecisionInbox.value))

    private fun summarizeLiveInbox(
        result: CoreValueResult<LiveDecisionInboxSnapshot>,
    ): DecisionInboxSummary = when (result) {
        is CoreValueResult.Success -> DecisionInboxSummary(
            count = result.value.items.count { !it.routedToParent },
            total = result.value.items.size,
        )
        is CoreValueResult.Failure -> DecisionInboxSummary()
    }

    private fun setLiveDecisionInbox(result: CoreValueResult<LiveDecisionInboxSnapshot>) {
        _liveDecisionInbox.value = result
        _decisionInboxSummary.value = summarizeLiveInbox(result)
    }

    private fun buildSampleLiveSnapshot(): LiveDecisionInboxSnapshot {
        val sample = PreviewReviewDecisionsRepository.samplePage().items
            .filter { it.status == DecisionStatus.OPEN }
            .map { record ->
                LiveDecisionItem(
                    id = record.id,
                    environmentId = record.environmentId ?: "env-studio",
                    environmentLabel = "Mac Studio",
                    threadId = "thread-m3b",
                    threadTitle = "Release cut review",
                    kind = LiveDecisionKind.DECISION,
                    title = record.title,
                    body = record.context,
                    record = record,
                    canOperate = true,
                )
            }
        return LiveDecisionInboxSnapshot(items = sample)
    }

    /** Pushes a new snapshot onto the preview live decision stream (for demos and tests). */
    fun updateLiveDecisionInbox(snapshot: LiveDecisionInboxSnapshot) {
        setLiveDecisionInbox(CoreValueResult.Success(snapshot))
    }

    /** Pushes any [CoreValueResult] onto the preview live decision stream (for demos and tests). */
    fun publishLiveDecisionInbox(result: CoreValueResult<LiveDecisionInboxSnapshot>) {
        setLiveDecisionInbox(result)
    }

    private fun removeLiveItem(idOrRequestId: String) {
        _liveDecisionInbox.update { current ->
            val next = when (current) {
                is CoreValueResult.Success -> CoreValueResult.Success(
                    current.value.copy(
                        items = current.value.items.filterNot { item ->
                            item.id == idOrRequestId ||
                                item.requestId == idOrRequestId ||
                                item.record?.id == idOrRequestId
                        },
                    ),
                )
                is CoreValueResult.Failure -> current
            }
            _decisionInboxSummary.value = summarizeLiveInbox(next)
            next
        }
    }

    override suspend fun loadDecisionHistoryEnvironments(): CoreValueResult<List<DecisionEnvironment>> =
        CoreValueResult.Success(environments)

    override suspend fun loadDecisionHistoryProjects(): CoreValueResult<List<DecisionProjectScope>> =
        CoreValueResult.Success(projects)

    override suspend fun loadDecisionHistory(query: DecisionHistoryQuery): CoreValueResult<DecisionHistoryPage> =
        previewRepository.loadDecisions(query).fold(
            onSuccess = { CoreValueResult.Success(it) },
            onFailure = { CoreValueResult.Failure(it.message ?: "Could not load decisions.") },
        )

    override suspend fun loadLiveDecisionInbox(): CoreValueResult<LiveDecisionInboxSnapshot> =
        _liveDecisionInbox.value

    override fun observeLiveDecisionInbox(): StateFlow<CoreValueResult<LiveDecisionInboxSnapshot>> =
        _liveDecisionInbox.asStateFlow()

    override fun observeDecisionInboxSummary(): StateFlow<DecisionInboxSummary> =
        _decisionInboxSummary.asStateFlow()

    override suspend fun answerLiveDecision(
        environmentId: String,
        decisionId: String,
        answer: String,
    ): CoreActionResult {
        if (answer.isBlank()) return CoreActionResult.Rejected("Select or enter an answer.")
        removeLiveItem(decisionId)
        return CoreActionResult.Accepted
    }

    override suspend fun respondLiveApproval(
        environmentId: String,
        threadId: String,
        requestId: String,
        decision: String,
    ): CoreActionResult {
        removeLiveItem(requestId)
        return CoreActionResult.Accepted
    }

    override suspend fun submitLiveUserInput(
        environmentId: String,
        threadId: String,
        requestId: String,
        answers: Map<String, String>,
    ): CoreActionResult {
        if (answers.isEmpty()) return CoreActionResult.Rejected("Fill in the pending answers.")
        removeLiveItem(requestId)
        return CoreActionResult.Accepted
    }

    override suspend fun loadThreadReviewSections(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<List<ThreadReviewSection>> {
        val patch = """
            @@ -1,3 +1,4 @@ fun render()
             val ready = true
            -val count = 1
            +val count = 2
            +val verified = true
        """.trimIndent()
        val file = ReviewDiffParser.parseFilePatch(
            fileId = "preview-file-1",
            path = "apps/mobile-android/src/ReviewSample.kt",
            patch = patch,
        )
        return CoreValueResult.Success(
            listOf(
                ThreadReviewSection(
                    id = "working-tree",
                    title = "Working tree",
                    files = listOf(file),
                ),
            ),
        )
    }
}
