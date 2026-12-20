package si.goat.mobile.features.pullrequests.activity

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestDiffInput
import si.goat.mobile.features.prs.data.PullRequestDiffResult
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestReactionInput
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewGuideResult
import si.goat.mobile.features.prs.data.PullRequestReviewGuideRun
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestThreadComment
import si.goat.mobile.features.prs.data.PullRequestThreadCommentsResult
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.prs.activity.ActivityVisibilityPreferenceStore
import si.goat.mobile.features.prs.activity.GuideNoticeKind
import si.goat.mobile.features.prs.activity.PullRequestActivityStateHolder
import si.goat.mobile.features.prs.activity.PullRequestDiscussionStateHolder
import si.goat.mobile.features.prs.activity.PullRequestGuideStateHolder
import si.goat.mobile.features.prs.activity.PullRequestGuideStopLoader
import si.goat.mobile.features.prs.activity.registerPullRequestActivityDestinations

@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestActivityStateHoldersTest {
    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val target6550 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6550)

    private val officeEnv = PullRequestEnvironment(
        id = "host-mac-lan",
        name = "Mac Studio (Office)",
        connected = true,
        canWriteSourceControl = true,
        canOperate = true,
        canWatch = true,
        linksThreads = true,
        reviewGuidesEnabled = true,
    )

    private val readOnlyEnv = officeEnv.copy(canOperate = false, canWriteSourceControl = false)

    @Test
    fun activityStateHolderLoadsFiltersAndTogglesReactionWithRevertOnFailure() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        var failReaction = false
        val client = object : GoatCoreClient by preview {
            override suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> =
                if (failReaction) CoreValueResult.Failure("boom") else preview.setPullRequestReaction(input)
        }
        val detail = (preview.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success<PullRequestDetail>).value
        val holder = PullRequestActivityStateHolder(
            target = target6537,
            detail = detail,
            environment = officeEnv,
            coreClient = client,
            scope = backgroundScope,
            dispatcher = dispatcher,
            visibilityStore = ActivityVisibilityPreferenceStore(),
        )

        holder.load()
        runCurrent()
        assertFalse(holder.uiState.value.pending)
        assertNull(holder.uiState.value.error)
        assertTrue(holder.uiState.value.rows.isNotEmpty())

        val firstCommentId = "c-6537-1"
        holder.toggleReaction(firstCommentId, PullRequestReactionContent.HEART, reacted = true)
        runCurrent()
        val updatedComment = holder.uiState.value.activity?.comments?.first { it.id == firstCommentId }
        assertTrue(updatedComment?.reactions?.any { it.content == PullRequestReactionContent.HEART && it.viewerHasReacted } == true)

        failReaction = true
        holder.toggleReaction(firstCommentId, PullRequestReactionContent.EYES, reacted = true)
        runCurrent()
        assertEquals("Couldn't save the reaction", holder.uiState.value.reactionErrorTitle)
        assertFalse(holder.uiState.value.pendingReactions.containsKey(firstCommentId))
    }

    @Test
    fun activityStateHolderReportsUnavailableWhenHostDoesNotSupportActivity() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        val detail = (preview.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success<PullRequestDetail>).value
        val unavailableClient = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestActivity(ref: PullRequestRef) =
                CoreValueResult.Failure("not attached", isUnavailable = true)
        }
        val holder = PullRequestActivityStateHolder(
            target = target6537,
            detail = detail,
            environment = officeEnv,
            coreClient = unavailableClient,
            scope = backgroundScope,
            dispatcher = dispatcher,
            visibilityStore = ActivityVisibilityPreferenceStore(),
        )

        holder.load()
        runCurrent()
        assertEquals("Activity isn't available on this host.", holder.uiState.value.unavailable)
        assertNull(holder.uiState.value.error)
    }

    @Test
    fun discussionStateHolderLoadsPagesRepliesResolvesAndDropsExtraAfterEdit() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        val olderComment = PullRequestThreadComment(
            id = "tc-older-1",
            author = PullRequestActor("mina", "Mina Choi"),
            body = "Earlier context",
            createdAt = "2026-12-18T11:00:00Z",
            url = null,
            canEdit = true,
        )
        var cursorReturned: String? = "cursor-1"
        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestActivity(ref: PullRequestRef) =
                when (val base = preview.loadPullRequestActivity(ref)) {
                    is CoreValueResult.Success -> CoreValueResult.Success(
                        base.value.copy(
                            reviewThreads = base.value.reviewThreads.map {
                                if (it.id == "thread-6537-1") it.copy(nextCommentsCursor = cursorReturned) else it
                            },
                        ),
                    )
                    is CoreValueResult.Failure -> base
                }

            override suspend fun loadPullRequestThreadComments(
                ref: PullRequestRef,
                threadId: String,
                cursor: String,
            ): CoreValueResult<PullRequestThreadCommentsResult> = CoreValueResult.Success(
                PullRequestThreadCommentsResult(
                    comments = listOf(olderComment),
                    nextCursor = null,
                ),
            )
        }
        val holder = PullRequestDiscussionStateHolder(
            target = target6537,
            discussionId = "thread-6537-1",
            coreClient = client,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )

        holder.load()
        runCurrent()
        assertEquals(2, holder.uiState.value.comments.size)
        assertEquals("cursor-1", holder.uiState.value.nextCursor)

        holder.loadMoreReplies()
        runCurrent()
        assertEquals(3, holder.uiState.value.comments.size)
        assertEquals("tc-older-1", holder.uiState.value.comments.first().id)
        assertNull(holder.uiState.value.nextCursor)

        holder.markExtraEditedIfNeeded("tc-older-1")
        holder.onReturnFromEdit()
        runCurrent()
        assertEquals(2, holder.uiState.value.comments.size)
        assertEquals("cursor-1", holder.uiState.value.nextCursor)

        holder.updateReplyBody("Looks good now!")
        holder.postReply()
        runCurrent()
        assertEquals("", holder.uiState.value.replyBody)
        assertEquals("Reply posted.", holder.uiState.value.notice)
        assertEquals(3, holder.uiState.value.comments.size)

        holder.toggleResolved()
        runCurrent()
        assertTrue(holder.uiState.value.thread?.isResolved == true)
    }

    @Test
    fun guideStateHolderGatesWriteOnCanOperateAndPollsWhileRunning() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        var loads = 0
        var runState: PullRequestReviewGuideRun? = PullRequestReviewGuideRun.Running("sha-1", "2026-12-19T00:00:00Z")
        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> {
                loads += 1
                if (loads >= 3) runState = null
                return CoreValueResult.Success(PullRequestReviewGuideResult(null, runState, "sha-1"))
            }
        }

        val readOnlyHolder = PullRequestGuideStateHolder(
            target = target6550,
            environment = readOnlyEnv,
            coreClient = preview,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        assertFalse(readOnlyHolder.uiState.value.canWrite)
        readOnlyHolder.write()
        runCurrent()
        assertFalse(readOnlyHolder.uiState.value.running)

        val pollingHolder = PullRequestGuideStateHolder(
            target = target6550,
            environment = officeEnv,
            coreClient = client,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        pollingHolder.load()
        runCurrent()
        assertTrue(pollingHolder.uiState.value.running)
        assertEquals(1, loads)

        pollingHolder.setPollingActive(true)
        advanceTimeBy(5_000)
        runCurrent()
        assertEquals(2, loads)

        advanceTimeBy(5_000)
        runCurrent()
        assertEquals(3, loads)
        assertFalse(pollingHolder.uiState.value.running)

        advanceTimeBy(15_000)
        runCurrent()
        assertEquals(3, loads)
    }

    @Test
    fun guideStateHolderStartsGenerationWhenPermitted() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        val holder = PullRequestGuideStateHolder(
            target = target6550,
            environment = officeEnv,
            coreClient = preview,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        holder.load()
        runCurrent()
        assertEquals(GuideNoticeKind.EMPTY, holder.uiState.value.notice.kind)

        holder.write()
        runCurrent()
        assertTrue(holder.uiState.value.running)
        assertEquals(GuideNoticeKind.WRITING, holder.uiState.value.notice.kind)
        assertNotNull(holder.uiState.value.data?.run)
    }

    @Test
    fun guideStateHolderPreservesPreviousGuideWhileRewriting() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        val holder = PullRequestGuideStateHolder(
            target = target6537,
            environment = officeEnv,
            coreClient = preview,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        holder.load()
        runCurrent()
        assertNotNull(holder.uiState.value.derived.guide)

        holder.write()
        runCurrent()
        assertTrue(holder.uiState.value.running)
        assertNotNull(holder.uiState.value.derived.guide)
        assertEquals("Rewriting…", holder.uiState.value.notice.action)
    }

    @Test
    fun activityStateHolderTogglesPullRequestLevelReactionWithNullSubjectId() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        val detail = (preview.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success<PullRequestDetail>).value
        val holder = PullRequestActivityStateHolder(
            target = target6537,
            detail = detail,
            environment = officeEnv,
            coreClient = preview,
            scope = backgroundScope,
            dispatcher = dispatcher,
            visibilityStore = ActivityVisibilityPreferenceStore(),
        )
        holder.load()
        runCurrent()
        holder.toggleReaction(null, PullRequestReactionContent.ROCKET, reacted = true)
        runCurrent()
        val rocket = holder.uiState.value.activity?.reactions?.firstOrNull {
            it.content == PullRequestReactionContent.ROCKET
        }
        assertNotNull(rocket)
        assertTrue(rocket!!.viewerHasReacted)
        assertEquals(2, rocket.count)
    }

    @Test
    fun guideStopLoaderPaginatesUntilWantedFilesAreLoaded() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        var pageCalls = 0
        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> {
                pageCalls += 1
                return if (input.cursor == null) {
                    CoreValueResult.Success(
                        PullRequestDiffResult(
                            patch = "diff --git a/a.kt b/a.kt\n--- a/a.kt\n+++ b/a.kt\n@@ -1,1 +1,1 @@\n-old\n+new\n",
                            truncated = true,
                            nextCursor = "page-2",
                        ),
                    )
                } else {
                    CoreValueResult.Success(
                        PullRequestDiffResult(
                            patch = "diff --git a/b.kt b/b.kt\n--- a/b.kt\n+++ b/b.kt\n@@ -1,1 +1,1 @@\n-x\n+y\n",
                            truncated = false,
                            nextCursor = null,
                        ),
                    )
                }
            }
        }
        val loader = PullRequestGuideStopLoader(
            target = target6537,
            coreClient = client,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        loader.ensureDiffLoadedFor(listOf("b.kt"))
        runCurrent()
        assertEquals(2, pageCalls)
        assertTrue("a.kt" in loader.state.value.filesByPath)
        assertTrue("b.kt" in loader.state.value.filesByPath)
        assertFalse(loader.state.value.loadingDiff)
    }

    @Test
    fun activityVisibilityStorePersistsBotsAndResolvedToggles() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        val detail = (preview.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success<PullRequestDetail>).value
        val store = ActivityVisibilityPreferenceStore()
        val first = PullRequestActivityStateHolder(
            target = target6537,
            detail = detail,
            environment = officeEnv,
            coreClient = preview,
            scope = backgroundScope,
            dispatcher = dispatcher,
            visibilityStore = store,
        )
        first.setFilter(first.uiState.value.filter.copy(bots = true, resolved = true))

        val second = PullRequestActivityStateHolder(
            target = target6550,
            detail = detail,
            environment = officeEnv,
            coreClient = preview,
            scope = backgroundScope,
            dispatcher = dispatcher,
            visibilityStore = store,
        )
        assertTrue(second.uiState.value.filter.bots)
        assertTrue(second.uiState.value.filter.resolved)
    }

    @Test
    fun registerPullRequestActivityDestinationsRegistersDiscussionAndGuideStop() {
        val registry = GoatDestinationRegistry()
        registry.registerPullRequestActivityDestinations(previewClientWithOfflineMachine())
        assertTrue(registry.isRegistered(GoatRouteName.PullRequestDiscussion))
        assertTrue(registry.isRegistered(GoatRouteName.PullRequestGuideStop))
        assertEquals(
            setOf(GoatRouteName.PullRequestDiscussion, GoatRouteName.PullRequestGuideStop),
            registry.registeredNames,
        )
    }
}
