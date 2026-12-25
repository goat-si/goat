package si.goat.mobile.features.pullrequests.sheets

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.data.PendingReviewComment
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.ReviewDraft
import si.goat.mobile.features.prs.data.ReviewDraftPersistence
import si.goat.mobile.features.prs.sheets.PullRequestInlineCommentArgs
import si.goat.mobile.features.prs.sheets.PullRequestInlineCommentStateHolder
import si.goat.mobile.features.prs.sheets.reviewPositionLabel

@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestInlineCommentStateHolderTest {

    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)

    @Test
    fun reviewPositionLabelMatchesRnCopyForAllPositionTypes() {
        assertEquals("Line 12", reviewPositionLabel(PullRequestReviewPosition.Added(12)))
        assertEquals("Old line 7", reviewPositionLabel(PullRequestReviewPosition.Deleted(7)))
        assertEquals(
            "Old line 9",
            reviewPositionLabel(PullRequestReviewPosition.Context(oldLine = 9, newLine = 11, side = PullRequestDiffSide.LEFT)),
        )
        assertEquals(
            "Line 11",
            reviewPositionLabel(PullRequestReviewPosition.Context(oldLine = 9, newLine = 11, side = PullRequestDiffSide.RIGHT)),
        )
    }

    @Test
    fun addsDraftAndRetryAfterFlushFailureReplacesWithoutDuplicating() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        val detail = (client.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success).value
        var shouldFailSave = true
        val persistence = object : ReviewDraftPersistence {
            override fun load(): Map<String, ReviewDraft> = emptyMap()
            override fun save(drafts: Map<String, ReviewDraft>): Boolean = !shouldFailSave
        }
        val drafts = PullRequestReviewDraftStore(persistence)
        var dismissed = false
        val holder = PullRequestInlineCommentStateHolder(
            coreClient = client,
            drafts = drafts,
            params = PullRequestInlineCommentArgs(
                target = target6537,
                path = "app/ReviewWordDiff.kt",
                oldPath = null,
                position = PullRequestReviewPosition.Added(12),
                headSha = detail.headSha!!,
                code = "+val tokens = tokenize(new)",
                draftId = null,
            ),
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = { dismissed = true },
        )
        runCurrent()

        assertFalse(holder.uiState.value.canSave)
        assertFalse(holder.uiState.value.unsaved)
        holder.updateBody("First attempt")
        assertTrue(holder.uiState.value.canSave)
        assertTrue("Closing now would lose it", holder.uiState.value.unsaved)

        holder.save()
        runCurrent()
        assertFalse(dismissed)
        assertEquals(1, drafts.draft(target6537).comments.size)
        assertNotNull(holder.uiState.value.draftError)

        shouldFailSave = false
        holder.updateBody("Second attempt")
        holder.save()
        runCurrent()
        assertTrue(dismissed)
        assertEquals(1, drafts.draft(target6537).comments.size)
        assertEquals("Second attempt", drafts.draft(target6537).comments.single().body)
    }

    @Test
    fun editsAndDeletesExistingDraftAndBlocksStaleHeadSha() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        val detail = (client.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success).value
        val existing = PendingReviewComment(
            id = "draft-1",
            path = "app/ReviewWordDiff.kt",
            position = PullRequestReviewPosition.Added(12),
            body = "Initial note",
            headSha = detail.headSha!!,
            code = "+val tokens = tokenize(new)",
        )
        val drafts = PullRequestReviewDraftStore()
        drafts.update(target6537) { it.copy(comments = listOf(existing)) }

        var dismissed = false
        val holder = PullRequestInlineCommentStateHolder(
            coreClient = client,
            drafts = drafts,
            params = PullRequestInlineCommentArgs(
                target = target6537,
                path = existing.path,
                oldPath = null,
                position = existing.position,
                headSha = existing.headSha,
                code = existing.code,
                draftId = existing.id,
            ),
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = { dismissed = true },
        )
        runCurrent()

        assertTrue(holder.uiState.value.isEditing)
        assertEquals("Initial note", holder.uiState.value.body)

        holder.deleteDraft()
        runCurrent()
        assertTrue(dismissed)
        assertTrue(drafts.draft(target6537).comments.isEmpty())

        val staleHolder = PullRequestInlineCommentStateHolder(
            coreClient = client,
            drafts = drafts,
            params = PullRequestInlineCommentArgs(
                target = target6537,
                path = existing.path,
                oldPath = null,
                position = existing.position,
                headSha = "old-sha-000",
                code = existing.code,
                draftId = null,
            ),
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = {},
        )
        runCurrent()
        staleHolder.updateBody("Can't save on stale sha")
        assertTrue(staleHolder.uiState.value.stale)
        assertFalse(staleHolder.uiState.value.canSave)
    }

    @Test
    fun blocksSaveWhenInlineCommentPermissionIsAbsent() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val delegate = previewClientWithOfflineMachine()
        val client = object : si.goat.mobile.core.models.GoatCoreClient by delegate {
            override suspend fun loadPullRequestDetail(
                ref: si.goat.mobile.features.prs.data.PullRequestRef,
            ): CoreValueResult<si.goat.mobile.features.prs.data.PullRequestDetail> {
                val base = (delegate.loadPullRequestDetail(ref) as CoreValueResult.Success).value
                return CoreValueResult.Success(
                    base.copy(
                        capabilities = base.capabilities.copy(
                            review = base.capabilities.review.copy(inlineComment = false),
                        ),
                    ),
                )
            }
        }
        val detail = (client.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success).value
        val holder = PullRequestInlineCommentStateHolder(
            coreClient = client,
            drafts = PullRequestReviewDraftStore(),
            params = PullRequestInlineCommentArgs(
                target = target6537,
                path = "app/ReviewWordDiff.kt",
                oldPath = null,
                position = PullRequestReviewPosition.Added(12),
                headSha = detail.headSha!!,
                code = "+val tokens = tokenize(new)",
                draftId = null,
            ),
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = {},
        )
        runCurrent()
        holder.updateBody("Cannot submit without capability")
        assertFalse(holder.uiState.value.canInlineComment)
        assertFalse(holder.uiState.value.canSave)
    }
}
