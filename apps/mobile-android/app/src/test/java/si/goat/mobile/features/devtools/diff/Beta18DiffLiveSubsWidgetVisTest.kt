package si.goat.mobile.features.devtools.diff

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.git.GitBranchesController
import si.goat.mobile.features.git.GitLiveSubscriptionController
import si.goat.mobile.features.git.GitLiveSubscriptionStore
import si.goat.mobile.features.git.GitOverviewController
import si.goat.mobile.features.git.GitThreadStatusSnapshot
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.prs.data.PullRequestCapabilities
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestLiveSubscriptionController
import si.goat.mobile.features.prs.data.PullRequestLiveSubscriptionStore
import si.goat.mobile.features.prs.data.findMatchingLivePrChange
import si.goat.mobile.features.prs.data.recordChangedRefreshEpochs
import si.goat.mobile.features.prs.data.PullRequestMergeability
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
import si.goat.mobile.features.prs.data.PullRequestReviewCapabilities
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestReviewVerdict
import si.goat.mobile.features.prs.data.PullRequestReviewerCapabilities
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestSubmitReviewInput
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestViewerPermissions
import si.goat.mobile.features.prs.data.ThreadPullRequestLink
import si.goat.mobile.features.prs.data.ThreadPullRequestLinkSource
import si.goat.mobile.features.prs.data.ThreadPullRequestSnapshot
import si.goat.mobile.features.prs.detail.PullRequestDetailViewModel
import si.goat.mobile.features.prs.list.InMemoryPullRequestListPreferencesStore
import si.goat.mobile.features.prs.list.PullRequestListStateHolder
import si.goat.mobile.features.richcontent.livehtml.LocalThreadWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.MobileWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.ProvideThreadWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.ProvideViewportWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.WidgetWebViewLruPool
import si.goat.mobile.features.richcontent.livehtml.computeThreadWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.computeViewportVisibleHeightPx
import si.goat.mobile.features.richcontent.livehtml.mobileWidgetWebViewLru
import si.goat.mobile.features.richcontent.livehtml.rememberWidgetWebViewSlot
import si.goat.mobile.features.settings.SettingsLiveSubscriptionController
import si.goat.mobile.features.settings.SettingsLiveSubscriptionSnapshot
import si.goat.mobile.features.settings.SettingsLiveSubscriptionStore
import si.goat.mobile.features.settings.rememberSettingsLiveSubscriptionSnapshot
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.WorkspaceHomeBackRouter
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.WorkspaceTabPanes
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.time.Duration

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w480dp-h900dp")
class Beta18DiffLiveSubsWidgetVisTest {

    private class RecordingLiveViewRpc : LiveViewHostRpc {
        data class SubscriptionCall(val scopeId: String, val envId: String?, val topic: String, val params: JSONObject?, val subId: String)
        val subscriptions = mutableListOf<SubscriptionCall>()
        val unsubscriptions = mutableListOf<Pair<String?, String>>()
        private var nextId = 1

        override suspend fun performLiveViewRpc(
            environmentId: String?,
            method: String,
            params: JSONObject,
            clientRequestId: String?,
        ): CoreValueResult<String> = CoreValueResult.Failure("unused")

        override fun subscribeLiveViewTopicWithId(
            scopeId: String,
            environmentId: String?,
            topic: String,
            params: JSONObject?,
        ): String {
            val id = "sub-${nextId++}"
            subscriptions += SubscriptionCall(scopeId, environmentId, topic, params, id)
            return id
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) {
            unsubscriptions += environmentId to subId
        }
    }

    private class TestLifecycleOwner(initial: Lifecycle.State = Lifecycle.State.STARTED) : LifecycleOwner {
        val registry = LifecycleRegistry(this).apply { currentState = initial }
        override val lifecycle: Lifecycle get() = registry
    }

    @Before
    fun setUp() {
        GitLiveSubscriptionStore.resetForTesting()
        PullRequestLiveSubscriptionStore.resetForTesting()
        SettingsLiveSubscriptionStore.resetForTesting()
        ReviewCommentSelectionStore.clear()
        mobileWidgetWebViewLru.reset()
    }

    @After
    fun tearDown() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        GitLiveSubscriptionStore.resetForTesting()
        PullRequestLiveSubscriptionStore.resetForTesting()
        SettingsLiveSubscriptionStore.resetForTesting()
        ReviewCommentSelectionStore.clear()
        mobileWidgetWebViewLru.reset()
    }

    private fun samplePrDetail(ref: PullRequestRef, title: String, headSha: String): PullRequestDetail =
        PullRequestDetail(
            provider = "github",
            capabilities = PullRequestCapabilities(
                diff = true,
                comment = true,
                actions = emptyList(),
                mergeMethods = emptyList(),
                search = true,
                review = PullRequestReviewCapabilities(
                    inlineComment = true,
                    reply = true,
                    resolve = true,
                    verdicts = listOf(PullRequestReviewVerdict.COMMENT),
                ),
                reviewers = PullRequestReviewerCapabilities(request = false, listCandidates = false),
            ),
            viewerPermissions = PullRequestViewerPermissions(
                actions = emptyList(),
                comment = true,
                resolve = true,
                verdicts = listOf(PullRequestReviewVerdict.COMMENT),
                requestReviewers = false,
            ),
            projectId = ref.projectId,
            projectTitle = "goat",
            workspaceRoot = "/repo/goat",
            repository = ref.repository,
            number = ref.number,
            title = title,
            body = "",
            url = "https://github.com/goat-si/goat/pull/${ref.number}",
            author = null,
            state = PullRequestState.OPEN,
            isDraft = false,
            mergeability = PullRequestMergeability.UNKNOWN,
            additions = 10,
            deletions = 2,
            changedFiles = 1,
            headBranch = "feat/live",
            baseBranch = "goat2",
            createdAt = "2026-12-20T00:00:00Z",
            updatedAt = "2026-12-20T00:00:00Z",
            mergedAt = null,
            closedAt = null,
            reviewers = emptyList(),
            labels = emptyList(),
            checks = emptyList(),
            mergeMethodsAllowed = emptySet(),
            headSha = headSha,
        )

    // =========================================================================
    // AND P0-4: DiffViewer inline review comment submission wiring
    // =========================================================================

    @Test
    fun p0_4_diffViewerSubmitsInlinePrReviewCommentToLinkedPrAndEmitsRefreshSignal() =
        runTest(UnconfinedTestDispatcher()) {
            val sentMessages = mutableListOf<Pair<String, String>>()
            val submittedReviews = mutableListOf<PullRequestSubmitReviewInput>()
            val base = PreviewGoatCoreClient()
            val linked = ThreadPullRequestLink(
                url = "https://github.com/goat-si/goat/pull/701",
                provider = "github",
                repository = "goat-si/goat",
                number = 701,
                projectId = "proj-1",
                source = ThreadPullRequestLinkSource.MANUAL,
                watching = false,
                snapshot = ThreadPullRequestSnapshot(title = "PR 701", state = PullRequestState.OPEN, isDraft = false),
            )
            val spyClient = object : GoatCoreClient by base {
                override fun threadKey(environmentId: String, threadId: String): String = "$environmentId::$threadId"
                override suspend fun sendMessage(threadId: String, text: String): CoreActionResult {
                    sentMessages += threadId to text
                    return CoreActionResult.Accepted
                }
                override suspend fun loadThreadPullRequests(environmentId: String, threadId: String): CoreValueResult<List<ThreadPullRequestLink>> =
                    CoreValueResult.Success(listOf(linked))
                override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> =
                    CoreValueResult.Success(samplePrDetail(ref, "PR 701", "deadbeef"))
                override suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> {
                    submittedReviews += input
                    return CoreValueResult.Success(Unit)
                }
            }

            val prTarget = PullRequestTarget("env-1", "proj-1", "goat-si/goat", 701)
            val refreshReceived = async { PullRequestRefreshSignals.changes(prTarget).first() }

            val vm = DiffViewerViewModel(
                threadId = "env-1::thr-pr",
                coreClient = spyClient,
                scope = backgroundScope,
                environmentId = "env-1",
            )
            vm.load()
            val selectedPath = vm.uiState.value.selectedFilePath!!
            val lineTarget = DiffLineCommentTarget(
                filePath = selectedPath,
                line = DiffLineItem("l-1", DiffLineKind.ADDITION, oldLine = null, newLine = 42, content = "val x = 1"),
            )

            vm.submitReviewComment(lineTarget, "Please guard null")

            assertEquals(1, sentMessages.size)
            assertEquals("Expected inline PR review comment to be submitted to linked PR #701", 1, submittedReviews.size)
            val submitted = submittedReviews.single()
            assertEquals(PullRequestReviewVerdict.COMMENT, submitted.verdict)
            assertEquals(701, submitted.ref.number)
            assertEquals("goat-si/goat", submitted.ref.repository)
            assertEquals("deadbeef", submitted.expectedHeadSha)
            assertEquals(1, submitted.comments.size)
            assertEquals(selectedPath, submitted.comments.single().path)
            assertEquals(PullRequestReviewPosition.Added(42), submitted.comments.single().position)
            assertEquals("Please guard null", submitted.comments.single().body)
            assertEquals("Posted review comment & PR #701 inline comment.", vm.uiState.value.actionBannerMessage)
            refreshReceived.await()
        }

    @Test
    fun p0_4_diffReviewCommentPositionMappingAndDelegatedOutcomeWithoutDoublePost() =
        runTest(UnconfinedTestDispatcher()) {
            assertEquals(
                PullRequestReviewPosition.Added(12),
                DiffReviewCommentDispatcher.toPullRequestReviewPosition(
                    DiffLineCommentTarget("a.kt", DiffLineItem("1", DiffLineKind.ADDITION, null, 12, "x")),
                ),
            )
            assertEquals(
                PullRequestReviewPosition.Deleted(7),
                DiffReviewCommentDispatcher.toPullRequestReviewPosition(
                    DiffLineCommentTarget("a.kt", DiffLineItem("2", DiffLineKind.DELETION, 7, null, "x")),
                ),
            )
            assertEquals(
                PullRequestReviewPosition.Context(3, 4, PullRequestDiffSide.RIGHT),
                DiffReviewCommentDispatcher.toPullRequestReviewPosition(
                    DiffLineCommentTarget("a.kt", DiffLineItem("3", DiffLineKind.CONTEXT, 3, 4, "x")),
                ),
            )
            assertNull(
                DiffReviewCommentDispatcher.toPullRequestReviewPosition(
                    DiffLineCommentTarget("a.kt", DiffLineItem("4", DiffLineKind.NO_NEWLINE, null, null, "")),
                ),
            )

            // Verify delegated onSubmitReviewComment path (DevToolsDestinations -> DiffViewerScreen):
            // 1) Rejected sendMessage must NEVER invoke delegated PR post.
            // 2) Accepted sendMessage invokes delegated PR post AFTER banner update so PR errors are never overwritten.
            val submittedReviews = mutableListOf<PullRequestSubmitReviewInput>()
            var rejectThreadSend = true
            var failNextPr = true
            val base = PreviewGoatCoreClient()
            val linked = ThreadPullRequestLink(
                url = "https://github.com/goat-si/goat/pull/702",
                provider = "github",
                repository = "goat-si/goat",
                number = 702,
                projectId = "proj-1",
                source = ThreadPullRequestLinkSource.MANUAL,
                watching = false,
                snapshot = ThreadPullRequestSnapshot(title = "PR 702", state = PullRequestState.OPEN, isDraft = false),
            )
            val spyClient = object : GoatCoreClient by base {
                override fun threadKey(environmentId: String, threadId: String): String = "$environmentId::$threadId"
                override suspend fun sendMessage(threadId: String, text: String): CoreActionResult =
                    if (rejectThreadSend) CoreActionResult.Rejected("Thread is read-only") else CoreActionResult.Accepted
                override suspend fun loadThreadPullRequests(environmentId: String, threadId: String): CoreValueResult<List<ThreadPullRequestLink>> =
                    CoreValueResult.Success(listOf(linked))
                override suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> {
                    submittedReviews += input
                    return if (failNextPr) {
                        failNextPr = false
                        CoreValueResult.Failure("Review comments disabled")
                    } else {
                        CoreValueResult.Success(Unit)
                    }
                }
            }

            val vm = DiffViewerViewModel(
                threadId = "env-1::thr-delegated",
                coreClient = spyClient,
                scope = backgroundScope,
                environmentId = "env-1",
            )
            backgroundScope.launch { vm.collectInlinePrOutcomes() }
            vm.load()
            val path = vm.uiState.value.selectedFilePath!!
            val target = DiffLineCommentTarget(path, DiffLineItem("l-2", DiffLineKind.DELETION, 9, null, "old()"))

            val delegatedHandler: (DiffLineCommentTarget, String) -> Unit = { t, body ->
                backgroundScope.launch {
                    DiffReviewCommentDispatcher.submitInlinePrReviewComment(
                        coreClient = spyClient,
                        environmentId = "env-1",
                        threadId = "thr-delegated",
                        target = t,
                        commentBody = body,
                        emitOutcomeKey = "env-1::thr-delegated",
                    )
                }
            }

            // 1) Rejected sendMessage must gate delegatedHandler so PR is never posted.
            vm.submitReviewComment(target, "Should not post to PR", postToLinkedPr = false, onAcceptedInlineComment = delegatedHandler)
            assertEquals("Rejected thread send must not invoke PR review submit", 0, submittedReviews.size)
            assertEquals("Thread is read-only", vm.uiState.value.actionBannerMessage)

            // 2) Accepted sendMessage invokes delegatedHandler after state update; PR error is preserved.
            rejectThreadSend = false
            vm.submitReviewComment(target, "Check removal", postToLinkedPr = false, onAcceptedInlineComment = delegatedHandler)
            assertEquals(1, submittedReviews.size)
            assertTrue(
                "Failure banner must surface PR error instead of being overwritten",
                vm.uiState.value.actionBannerMessage?.contains("Review comments disabled") == true,
            )

            // 3) Retry succeeds and updates banner deterministically.
            vm.submitReviewComment(target, "Check removal again", postToLinkedPr = false, onAcceptedInlineComment = delegatedHandler)
            assertEquals(2, submittedReviews.size)
            assertEquals("Posted review comment & PR #702 inline comment.", vm.uiState.value.actionBannerMessage)
        }

    // =========================================================================
    // AND P0-5: Live subscription stores (Git, PullRequest, Settings) + lifecycle start/stop
    // =========================================================================

    @Test
    fun p0_5_gitLiveSubscriptionsWireOverviewAndBranchesAndPauseOnStop() = runTest(UnconfinedTestDispatcher()) {
        // Offline / null subId must NOT latch activeKey so retries succeed when host attaches.
        val offlineRpc = object : LiveViewHostRpc {
            override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
                CoreValueResult.Failure("offline")
            override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String? = null
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        }
        val subController = GitLiveSubscriptionController()
        subController.start(offlineRpc, environmentId = "env-1", cwd = "/repo/goat", threadId = "thr-git")
        assertFalse("Failed null subscriptions must not latch isRunning=true", subController.isRunning)

        val rpc = RecordingLiveViewRpc()
        subController.start(rpc, environmentId = "env-1", cwd = "/repo/goat", threadId = "thr-git")
        assertTrue(subController.isRunning)
        assertEquals(2, rpc.subscriptions.size)
        assertEquals(
            setOf(GitLiveSubscriptionController.TOPIC_SUBSCRIBE_VCS_BRANCH, GitLiveSubscriptionController.TOPIC_SUBSCRIBE_WORKSPACE),
            rpc.subscriptions.map { it.topic }.toSet(),
        )
        val wsCall = rpc.subscriptions.first { it.topic == GitLiveSubscriptionController.TOPIC_SUBSCRIBE_WORKSPACE }
        assertEquals("subscribe_workspace must watch root dir [\"\"]", 1, wsCall.params?.optJSONArray("directories")?.length())
        assertEquals("", wsCall.params?.optJSONArray("directories")?.optString(0))
        val activeWsSubId = subController.activeWorkspaceSubId!!

        val base = PreviewGoatCoreClient()
        var statusCalls = 0
        val spyClient = object : GoatCoreClient by base {
            override suspend fun loadGitStatus(
                environmentId: String,
                threadId: String,
                refresh: Boolean,
            ): CoreValueResult<GitThreadStatusSnapshot> {
                statusCalls += 1
                return CoreValueResult.Success(
                    GitThreadStatusSnapshot(
                        isRepo = true,
                        refName = if (statusCalls == 1) "main" else "feat/live-push",
                        cwd = "/repo/goat",
                    ),
                )
            }
        }
        val overview = GitOverviewController(GoatThreadRef("env-1", "thr-git"), spyClient, backgroundScope)
        val branches = GitBranchesController(GoatThreadRef("env-1", "thr-git"), spyClient, backgroundScope)
        overview.setActiveWorkspaceSubId(activeWsSubId)
        overview.startLiveSubscriptions()
        branches.startLiveSubscriptions()
        overview.load(refresh = false)
        branches.load()
        assertEquals("main", overview.uiState.value.status?.refName)

        // Live vcs_branch_changed updates both Overview and Branches controllers immediately.
        assertTrue(
            GitLiveSubscriptionStore.acceptFrame(
                JSONObject()
                    .put("type", "vcs_branch_changed")
                    .put("subId", "sub-1")
                    .put("cwd", "/repo/goat")
                    .put("refName", "feat/live-push")
                    .put("isRepo", true),
            ),
        )
        assertEquals("feat/live-push", overview.uiState.value.status?.refName)
        assertEquals("feat/live-push", branches.uiState.value.status?.refName)

        // Unrelated workspace subId must NOT trigger cross-workspace reload even with root "".
        val callsBeforeUnrelated = statusCalls
        assertTrue(
            GitLiveSubscriptionStore.acceptFrame(
                JSONObject()
                    .put("type", "workspace_changed")
                    .put("subId", "sub-other-repo")
                    .put("directories", JSONArray().put(""))
                    .put("overflow", false),
            ),
        )
        assertEquals("Unrelated subId must not reload this GitOverviewController", callsBeforeUnrelated, statusCalls)

        // Live workspace_changed for our active subId with relative dir triggers status refresh.
        assertTrue(
            GitLiveSubscriptionStore.acceptFrame(
                JSONObject()
                    .put("type", "workspace_changed")
                    .put("subId", activeWsSubId)
                    .put("directories", JSONArray().put("apps/mobile-android"))
                    .put("overflow", false),
            ),
        )
        assertTrue("workspace_changed with relative dir must refresh GitOverviewController", statusCalls > callsBeforeUnrelated)

        // Stop pauses both RPC subscriptions and controller collectors (hidden screens do zero work).
        subController.stop()
        overview.stopLiveSubscriptions()
        branches.stopLiveSubscriptions()
        assertFalse(subController.isRunning)
        assertEquals(2, rpc.unsubscriptions.size)

        val callsAfterStop = statusCalls
        GitLiveSubscriptionStore.acceptFrame(
            JSONObject()
                .put("type", "vcs_branch_changed")
                .put("subId", "sub-1")
                .put("cwd", "/repo/goat")
                .put("refName", "ignored-while-stopped")
                .put("isRepo", true),
        )
        GitLiveSubscriptionStore.acceptFrame(
            JSONObject()
                .put("type", "workspace_changed")
                .put("subId", activeWsSubId)
                .put("directories", JSONArray().put(""))
                .put("overflow", true),
        )
        assertEquals("Stopped overview controller must not update while paused", "feat/live-push", overview.uiState.value.status?.refName)
        assertEquals("Stopped overview controller must not refresh while paused", callsAfterStop, statusCalls)
        assertEquals("Stopped branches controller must not update while paused", "feat/live-push", branches.uiState.value.status?.refName)
    }

    @Test
    fun p0_5_pullRequestLiveSubscriptionsWireListAndDetailAndPauseOnStop() = runTest(UnconfinedTestDispatcher()) {
        val rpc = RecordingLiveViewRpc()
        val prSubController = PullRequestLiveSubscriptionController()
        prSubController.startRefreshes(rpc, listOf("env-1", "env-2"))
        assertEquals(2, rpc.subscriptions.size)
        // Shrinking env list unsubscribes removed environment cleanly.
        prSubController.startRefreshes(rpc, listOf("env-1"))
        assertEquals(1, rpc.unsubscriptions.size)
        val target = PullRequestTarget("env-1", "proj-1", "goat-si/goat", 88)
        prSubController.startDetail(rpc, target, cwd = "/repo/goat", host = "github.com")
        assertTrue(rpc.subscriptions.any { it.topic == PullRequestLiveSubscriptionController.TOPIC_SUBSCRIBE_PR })

        val base = PreviewGoatCoreClient()
        var listCalls = 0
        var detailCalls = 0
        val env = PullRequestEnvironment(
            id = "env-1",
            name = "Mac",
            connected = true,
            canWriteSourceControl = true,
            canOperate = true,
            canWatch = true,
            linksThreads = true,
            reviewGuidesEnabled = false,
        )
        val spyClient = object : GoatCoreClient by base {
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                CoreValueResult.Success(listOf(env))

            override suspend fun listPullRequests(
                environmentId: String,
                input: PullRequestListInput,
            ): CoreValueResult<PullRequestListResult> {
                listCalls += 1
                return CoreValueResult.Success(
                    PullRequestListResult(
                        viewers = emptyMap(),
                        providers = emptyList(),
                        entries = emptyList(),
                        errors = emptyList(),
                        truncated = false,
                        nextCursors = emptyMap(),
                    ),
                )
            }

            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                detailCalls += 1
                return CoreValueResult.Success(
                    samplePrDetail(
                        ref = ref,
                        title = if (detailCalls == 1) "Initial Title" else "Live Updated Title",
                        headSha = if (detailCalls == 1) "sha1" else "sha2",
                    ),
                )
            }
        }

        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val listHolder = PullRequestListStateHolder(
            coreClient = spyClient,
            preferencesStore = InMemoryPullRequestListPreferencesStore(),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        listHolder.start()
        val callsBefore = listCalls
        assertTrue(callsBefore >= 1)

        assertTrue(
            PullRequestLiveSubscriptionStore.acceptFrame(
                "env-1",
                JSONObject().put("type", "pull_request_refreshes").put("subId", "sub-pr-ref").put("epoch", 99L),
            ),
        )
        assertTrue("PullRequestListStateHolder must reload on new refresh epoch", listCalls > callsBefore)

        val detailVm = PullRequestDetailViewModel(
            target = target,
            coreClient = spyClient,
            draftStore = ThreadDraftStore(),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        val detailBefore = detailCalls
        assertTrue(
            PullRequestLiveSubscriptionStore.acceptFrame(
                "env-1",
                JSONObject()
                    .put("type", "pull_request_changed")
                    .put("subId", "sub-pr-88")
                    .put(
                        "detail",
                        JSONObject()
                            .put("headSha", "sha2")
                            .put(
                                "summary",
                                JSONObject()
                                    .put("host", "github.com")
                                    .put("repository", "goat-si/goat")
                                    .put("number", 88)
                                    .put("state", "open")
                                    .put("title", "Live Updated Title")
                                    .put("headBranch", "feat/live")
                                    .put("baseBranch", "goat2")
                                    .put("isDraft", false),
                            ),
                    ),
            ),
        )
        assertTrue(detailCalls > detailBefore)
        assertEquals("Live Updated Title", detailVm.state.value.detail?.title)
        assertEquals("sha2", detailVm.state.value.detail?.headSha)

        // Stop pauses subscriptions & collectors cleanly.
        prSubController.stop()
        listHolder.stopLiveSubscriptions()
        detailVm.stopLiveSubscriptions()
        assertFalse(prSubController.isRunning)
        assertEquals(3, rpc.unsubscriptions.size)

        val listAfterStop = listCalls
        val detailAfterStop = detailCalls
        PullRequestLiveSubscriptionStore.acceptFrame(
            "env-1",
            JSONObject().put("type", "pull_request_refreshes").put("subId", "sub-pr-ref").put("epoch", 100L),
        )
        PullRequestLiveSubscriptionStore.acceptFrame(
            "env-1",
            JSONObject()
                .put("type", "pull_request_changed")
                .put("subId", "sub-pr-88")
                .put(
                    "detail",
                    JSONObject()
                        .put("headSha", "sha3")
                        .put(
                            "summary",
                            JSONObject()
                                .put("host", "github.com")
                                .put("repository", "goat-si/goat")
                                .put("number", 88)
                                .put("state", "closed")
                                .put("title", "Should Not Apply While Paused")
                                .put("headBranch", "feat/live")
                                .put("baseBranch", "goat2")
                                .put("isDraft", false),
                        ),
                ),
        )
        assertEquals(listAfterStop, listCalls)
        assertEquals(detailAfterStop, detailCalls)
        assertEquals("Live Updated Title", detailVm.state.value.detail?.title)

        // Stale replay prevention: opening a fresh holder/VM when store already has cached values must NOT double-load.
        val listBeforeReopen = listCalls
        val reopenedList = PullRequestListStateHolder(
            coreClient = spyClient,
            preferencesStore = InMemoryPullRequestListPreferencesStore(),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        reopenedList.start()
        assertEquals("Reopened list must only run initial load, not replay stale epoch", listBeforeReopen + 1, listCalls)

        val detailBeforeReopen = detailCalls
        val reopenedDetail = PullRequestDetailViewModel(
            target = target,
            coreClient = spyClient,
            draftStore = ThreadDraftStore(),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        assertEquals("Reopened detail must only run initial load, not replay stale change", detailBeforeReopen + 1, detailCalls)
        reopenedList.stopLiveSubscriptions()
        reopenedDetail.stopLiveSubscriptions()

        // Multi-env epoch tracking must record ALL updated envs without short-circuiting.
        val seen = mutableMapOf<String, Long>()
        assertTrue(recordChangedRefreshEpochs(mapOf("env-1" to 5L, "env-2" to 7L), setOf("env-1", "env-2"), seen))
        assertEquals(mapOf("env-1" to 5L, "env-2" to 7L), seen)
        assertFalse("Second check with same epochs must not re-trigger", recordChangedRefreshEpochs(mapOf("env-1" to 5L, "env-2" to 7L), setOf("env-1", "env-2"), seen))

        // Cross-host PR lookup must not collide when detailUrl host is known.
        assertNull(
            findMatchingLivePrChange(
                byKey = PullRequestLiveSubscriptionStore.changesByKey.value,
                detailUrl = "https://ghe.example.com/goat-si/goat/pull/88",
                target = target,
            ),
        )
    }

    @Test
    fun p0_5_settingsLiveSubscriptionControllerAndStoreLifecycleStartStopAndUpdates() {
        val rpc = RecordingLiveViewRpc()
        val settingsController = SettingsLiveSubscriptionController()

        settingsController.start(rpc, listOf("env-1", "env-2"))
        assertTrue(settingsController.isRunning)
        assertEquals(setOf("env-1", "env-2"), settingsController.activeEnvironmentIds)
        assertEquals(4, rpc.subscriptions.size)
        assertEquals(
            setOf(
                SettingsLiveSubscriptionController.TOPIC_SUBSCRIBE_FLEET_USAGE,
                SettingsLiveSubscriptionController.TOPIC_SUBSCRIBE_PROJECT_CLONES,
            ),
            rpc.subscriptions.map { it.topic }.toSet(),
        )

        // Removing env-1 unsubscribes its 2 topics cleanly.
        settingsController.start(rpc, listOf("env-2"))
        assertEquals(setOf("env-2"), settingsController.activeEnvironmentIds)
        assertEquals(2, rpc.unsubscriptions.size)

        // Stop unsubscribes remaining 2 topics cleanly.
        settingsController.stop()
        assertFalse(settingsController.isRunning)
        assertEquals(4, rpc.unsubscriptions.size)

        // Verify live Compose observer reflects SettingsLiveSubscriptionStore updates.
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        var observedSnapshot: SettingsLiveSubscriptionSnapshot? = null
        val composeView = ComposeView(activity)
        activity.setContentView(composeView)
        composeView.setContent {
            GoatNativeTheme(darkTheme = false) {
                val snap by rememberSettingsLiveSubscriptionSnapshot()
                observedSnapshot = snap
                Box {}
            }
        }
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
        assertEquals(0, observedSnapshot?.liveMachineCount)
        assertTrue(observedSnapshot?.activeClones.orEmpty().isEmpty())

        assertTrue(
            SettingsLiveSubscriptionStore.acceptFrame(
                "env-1",
                JSONObject()
                    .put("type", "fleet_usage")
                    .put("subId", "sub-fu")
                    .put("seq", 1L)
                    .put(
                        "machines",
                        JSONArray().put(
                            JSONObject()
                                .put("machine", JSONObject().put("nodeId", "n-1").put("name", "Studio"))
                                .put("state", "online")
                                .put("providers", JSONArray().put("codex")),
                        ),
                    ),
            ),
        )
        assertTrue(
            SettingsLiveSubscriptionStore.acceptFrame(
                "env-1",
                JSONObject()
                    .put("type", "project_clones")
                    .put("subId", "sub-pc")
                    .put(
                        "clones",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("cloneId", "c-1")
                                    .put("remoteUrl", "https://github.com/goat-si/goat.git")
                                    .put("destinationPath", "/repo/goat")
                                    .put("phase", "running")
                                    .put("stage", "Receiving objects")
                                    .put("percent", 45),
                            )
                            .put(
                                JSONObject()
                                    .put("cloneId", "c-2")
                                    .put("remoteUrl", "https://github.com/goat-si/done.git")
                                    .put("destinationPath", "/repo/done")
                                    .put("phase", "completed")
                                    .put("percent", 100),
                            ),
                    ),
            ),
        )
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
        assertEquals(1, observedSnapshot?.liveMachineCount)
        assertEquals(1, observedSnapshot?.activeClones?.size)
        assertEquals("c-1", observedSnapshot?.activeClones?.single()?.cloneId)
    }

    // =========================================================================
    // AND P0-3: LocalThreadWidgetVisibility container + lifecycle + viewport providers
    // =========================================================================

    @Test
    fun p0_3_workspaceTabPanesProvidesLocalThreadWidgetVisibilityAndPausesWebViewSlot() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        var selectedTab by mutableStateOf(WorkspaceTab.BOTS)
        var observedBotsVisibility: MobileWidgetVisibility? = null
        var observedSlotActive = false
        val pool = WidgetWebViewLruPool(scheduleTimer = { _, action -> action(); {} })
        val router = WorkspaceHomeBackRouter()

        val composeView = ComposeView(activity)
        activity.setContentView(composeView)
        composeView.setContent {
            GoatNativeTheme(darkTheme = false) {
                WorkspaceTabPanes(
                    selected = selectedTab,
                    visited = setOf(WorkspaceTab.BOTS, WorkspaceTab.THREADS),
                    backRouter = router,
                ) { tab ->
                    if (tab == WorkspaceTab.BOTS) {
                        val vis = LocalThreadWidgetVisibility.current
                        observedBotsVisibility = vis
                        observedSlotActive = rememberWidgetWebViewSlot(
                            id = "bot-live-html-1",
                            visible = vis?.visible ?: true,
                            streaming = false,
                            sizeVisible = vis?.sizeVisible,
                            pool = pool,
                        )
                    }
                    Box {}
                }
            }
        }
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))

        assertNotNull("WorkspaceTabPanes must provide non-null LocalThreadWidgetVisibility", observedBotsVisibility)
        assertTrue("Selected tab must report visible=true", observedBotsVisibility!!.visible)
        assertTrue("WebView slot in selected tab must be active", observedSlotActive)
        assertTrue(pool.isActive("bot-live-html-1"))

        // Switching tabs away must pause widgets immediately.
        selectedTab = WorkspaceTab.THREADS
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))

        assertNotNull(observedBotsVisibility)
        assertFalse("Hidden tab must pause widgets by reporting visible=false", observedBotsVisibility!!.visible)
        assertEquals(0f, observedBotsVisibility!!.sizeVisible)
        assertFalse("WebView slot in hidden tab must be paused/evicted", observedSlotActive)
        assertFalse(pool.isActive("bot-live-html-1"))
    }

    @Test
    fun p0_3_provideThreadWidgetVisibilityPausesOnRouteCoverAndLifecycleStop() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        val lifecycleOwner = TestLifecycleOwner(Lifecycle.State.STARTED)
        var routeOnTop by mutableStateOf(true)
        var observed: MobileWidgetVisibility? = null

        val composeView = ComposeView(activity)
        activity.setContentView(composeView)
        composeView.setContent {
            GoatNativeTheme(darkTheme = false) {
                CompositionLocalProvider(LocalLifecycleOwner provides lifecycleOwner) {
                    ProvideThreadWidgetVisibility(hostVisible = routeOnTop) {
                        observed = LocalThreadWidgetVisibility.current
                        Box(Modifier.size(120.dp))
                    }
                }
            }
        }
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
        assertEquals(MobileWidgetVisibility(visible = true, sizeVisible = 2f), observed)

        // Pushing another screen over thread (routeOnTop = false) pauses immediately.
        routeOnTop = false
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
        assertEquals(MobileWidgetVisibility(visible = false, sizeVisible = 0f), observed)

        // Returning to thread resumes visibility.
        routeOnTop = true
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
        assertEquals(MobileWidgetVisibility(visible = true, sizeVisible = 2f), observed)

        // Lifecycle dropping to CREATED (ON_STOP / backgrounded) pauses immediately.
        lifecycleOwner.registry.currentState = Lifecycle.State.CREATED
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
        assertEquals(MobileWidgetVisibility(visible = false, sizeVisible = 0f), observed)
    }

    @Test
    fun p0_3_viewportVisibilityQuantizesOffscreenPartialFullAndPreservesStandaloneNull() {
        assertEquals(0f, computeViewportVisibleHeightPx(-200f, -10f, 900f))
        assertEquals(0f, computeViewportVisibleHeightPx(950f, 1200f, 900f))
        assertEquals(50f, computeViewportVisibleHeightPx(-150f, 50f, 900f))
        assertEquals(200f, computeViewportVisibleHeightPx(100f, 300f, 900f))

        assertEquals(
            MobileWidgetVisibility(visible = false, sizeVisible = 0f),
            computeThreadWidgetVisibility(hostVisible = true, sizeVisiblePx = 0f, itemSizePx = 300f),
        )
        assertEquals(
            MobileWidgetVisibility(visible = true, sizeVisible = 1f),
            computeThreadWidgetVisibility(hostVisible = true, sizeVisiblePx = 50f, itemSizePx = 300f),
        )
        assertEquals(
            MobileWidgetVisibility(visible = true, sizeVisible = 2f),
            computeThreadWidgetVisibility(hostVisible = true, sizeVisiblePx = 200f, itemSizePx = 300f),
        )
        assertEquals(
            MobileWidgetVisibility(visible = false, sizeVisible = 0f),
            computeThreadWidgetVisibility(
                hostVisible = true,
                sizeVisiblePx = 200f,
                itemSizePx = 300f,
                parent = MobileWidgetVisibility(visible = false, sizeVisible = 0f),
            ),
        )

        // Outside a feed container (null outer visibility), ProvideViewportWidgetVisibility preserves null.
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        var standaloneVisibility: MobileWidgetVisibility? = MobileWidgetVisibility(visible = false, sizeVisible = 0f)
        val composeView = ComposeView(activity)
        activity.setContentView(composeView)
        composeView.setContent {
            GoatNativeTheme(darkTheme = false) {
                ProvideViewportWidgetVisibility {
                    standaloneVisibility = LocalThreadWidgetVisibility.current
                    Box(Modifier.size(100.dp))
                }
            }
        }
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
        assertNull("Standalone ProvideViewportWidgetVisibility must keep null outside a feed", standaloneVisibility)
    }
}
