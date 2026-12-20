package si.goat.mobile.features.pullrequests.detail

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import org.junit.After
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.CoroutineScope
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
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
import si.goat.mobile.features.prs.data.PullRequestCheck
import si.goat.mobile.features.prs.data.PullRequestCheckStatus
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestUpdateInput
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.prs.detail.PullRequestAgentTask
import si.goat.mobile.features.prs.detail.PullRequestChecksLogic
import si.goat.mobile.features.prs.detail.PullRequestDetailTab
import si.goat.mobile.features.prs.detail.PullRequestDetailViewModel
import si.goat.mobile.features.prs.detail.PullRequestHeaderActionId
import si.goat.mobile.features.prs.detail.PullRequestMarkdownBlock
import si.goat.mobile.features.prs.detail.PullRequestMarkdownLogic

@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestDetailViewModelTest {
    // The view model listens for refresh signals for as long as it lives, so tests give it a scope on the test
    // scheduler that is not a child of runTest (runTest would wait for that listener) and cancel it afterwards.
    private val vmScopes = mutableListOf<CoroutineScope>()

    private fun TestScope.vmScope(): CoroutineScope =
        CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler)).also { vmScopes += it }

    @After
    fun cancelViewModelScopes() {
        vmScopes.forEach { it.cancel() }
    }

    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val target6550 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6550)
    private val offlineTarget = PullRequestTarget("host-cc03-ts", "proj-goat", "goat-si/goat", 6537)

    @Test
    fun loadsPreviewDetailEnvironmentsActivityAndLinkedThreads() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val vm = PullRequestDetailViewModel(
            target = target6537,
            coreClient = previewClientWithOfflineMachine(),
            draftStore = ThreadDraftStore(),
            scope = vmScope(),
            dispatcher = dispatcher,
        )
        advanceUntilIdle()

        val state = vm.state.value
        assertFalse(state.isLoading)
        assertNull(state.errorMessage)
        assertEquals(6537, state.detail?.number)
        assertEquals(true, state.environment?.connected)
        assertTrue(state.guidesEnabled)
        assertEquals(1, state.linkedThreads.size)
        assertNotNull(state.activity)
        assertEquals("#6537", state.headerTitle)
        assertEquals("goat-si/goat", state.headerSubtitle)
    }

    @Test
    fun offlineEnvironmentShowsOfflineHeaderTitleAndErrorState() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val vm = PullRequestDetailViewModel(
            target = offlineTarget,
            coreClient = previewClientWithOfflineMachine(),
            draftStore = ThreadDraftStore(),
            scope = vmScope(),
            dispatcher = dispatcher,
        )
        advanceUntilIdle()

        val state = vm.state.value
        assertFalse(state.isLoading)
        assertFalse(state.connected)
        assertEquals("#6537 \u00B7 Offline", state.headerTitle)
        assertTrue(state.isUnavailable)
        assertNotNull(state.errorMessage)
    }

    @Test
    fun pullToRefreshInvalidatesAndBumpsRefreshGeneration() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        var invalidatedRef: PullRequestRef? = null
        val preview = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by preview {
            override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> {
                invalidatedRef = ref
                return preview.invalidatePullRequests(environmentId, ref)
            }
        }
        val vm = PullRequestDetailViewModel(target6537, client, ThreadDraftStore(), vmScope(), dispatcher)
        advanceUntilIdle()
        assertEquals(0, vm.state.value.refreshGeneration)

        vm.refresh()
        advanceUntilIdle()

        assertEquals(target6537.ref, invalidatedRef)
        assertEquals(1, vm.state.value.refreshGeneration)
        assertFalse(vm.state.value.isRefreshing)
    }

    @Test
    fun confirmCloseActionUpdatesDetailState() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val vm = PullRequestDetailViewModel(target6537, previewClientWithOfflineMachine(), ThreadDraftStore(), vmScope(), dispatcher)
        advanceUntilIdle()

        vm.requestConfirmClose()
        val confirm = vm.state.value.pendingConfirmation
        assertNotNull(confirm)
        assertEquals("Close pull request", confirm?.title)
        assertTrue(confirm?.destructive == true)

        vm.confirmPendingAction()
        advanceUntilIdle()

        assertNull(vm.state.value.pendingConfirmation)
        assertEquals(PullRequestState.CLOSED, vm.state.value.detail?.state)
    }

    @Test
    fun agentTaskWithLinkedThreadAppendsToDraftStoreAndOpensExistingThread() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val draftStore = ThreadDraftStore()
        val vm = PullRequestDetailViewModel(target6537, previewClientWithOfflineMachine(), draftStore, vmScope(), dispatcher)
        advanceUntilIdle()

        val navTarget = vm.runAgentTask(PullRequestAgentTask.WATCH)
        assertTrue(navTarget is GoatThreadTarget.Existing)
        val existing = navTarget as GoatThreadTarget.Existing
        assertEquals("thread-review-6537", existing.ref.threadId)
        assertEquals("host-mac-lan", existing.ref.environmentId)
        assertTrue(draftStore.get("thread-review-6537").draftText.contains("GOAT's pull request watch"))
    }

    @Test
    fun agentTaskWithoutLinkedThreadOpensDraftWithTitleAndPromptExtras() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val draftStore = ThreadDraftStore()
        val vm = PullRequestDetailViewModel(target6550, previewClientWithOfflineMachine(), draftStore, vmScope(), dispatcher)
        advanceUntilIdle()
        vm.setCanStartNewThread(true)

        val navTarget = vm.runAgentTask(PullRequestAgentTask.EXPLAIN)
        assertTrue(navTarget is GoatThreadTarget.Draft)
        val draft = (navTarget as GoatThreadTarget.Draft).draft
        assertEquals("host-mac-lan", draft.environmentId)
        assertEquals("proj-goat", draft.projectId)
        assertEquals("Ask about #6550", draft.extras["title"])
        assertTrue(draft.extras["prompt"].orEmpty().contains("Explain this pull request"))
    }

    @Test
    fun guideTabResetsToOverviewWhenGuidesDisabled() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        var guidesOn = true
        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> {
                val base = (preview.loadPullRequestEnvironments() as CoreValueResult.Success).value
                return CoreValueResult.Success(base.map { it.copy(reviewGuidesEnabled = guidesOn) })
            }
        }
        val vm = PullRequestDetailViewModel(target6537, client, ThreadDraftStore(), vmScope(), dispatcher)
        advanceUntilIdle()

        vm.selectTab(PullRequestDetailTab.GUIDE)
        assertEquals(PullRequestDetailTab.GUIDE, vm.state.value.selectedTab)

        guidesOn = false
        vm.refresh()
        advanceUntilIdle()

        assertFalse(vm.state.value.guidesEnabled)
        assertEquals(PullRequestDetailTab.OVERVIEW, vm.state.value.selectedTab)
    }

    @Test
    fun headerActionsOrderMatchesRnAndRespectsPermissionsAndCanDraw() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val vm = PullRequestDetailViewModel(target6537, previewClientWithOfflineMachine(), ThreadDraftStore(), vmScope(), dispatcher)
        advanceUntilIdle()

        val allEnabled = vm.buildHeaderActions(canDrawReview = true, canDrawEdit = true)
        assertEquals(
            listOf(
                "Submit review",
                "Add comment",
                "Edit title",
                "Edit description",
                "Open on GitHub",
                "Copy link",
                "Share\u2026",
                "Close pull request",
            ),
            allEnabled.map { it.title },
        )

        val noEditOrReview = vm.buildHeaderActions(canDrawReview = false, canDrawEdit = false)
        assertFalse(noEditOrReview.any { it.title == "Submit review" || it.title == "Add comment" || it.title == "Edit title" })
    }

    @Test
    fun descriptionTaskToggleMarksEditDescriptionAsSavingUntilReload() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        var holdUpdate = true
        val gate = CompletableDeferred<Unit>()
        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                val base = preview.loadPullRequestDetail(ref) as CoreValueResult.Success
                return CoreValueResult.Success(base.value.copy(body = "- [ ] Check item\n"))
            }

            override suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> {
                if (holdUpdate) gate.await()
                return preview.updatePullRequest(input)
            }
        }
        val vm = PullRequestDetailViewModel(target6537, client, ThreadDraftStore(), vmScope(), dispatcher)
        advanceUntilIdle()

        val blocks = PullRequestMarkdownLogic.parseBlocks(vm.state.value.effectiveDescriptionBody)
        val task = blocks.filterIsInstance<PullRequestMarkdownBlock.TaskItem>().single()
        assertTrue(vm.toggleDescriptionTask(task.markerOffset, checked = true))
        assertTrue(vm.state.value.descriptionPending)
        val actionsWhileSaving = vm.buildHeaderActions(canDrawReview = true, canDrawEdit = true)
        val editDesc = actionsWhileSaving.first { it.id == PullRequestHeaderActionId.EDIT_DESCRIPTION }
        assertEquals("Saving\u2026", editDesc.subtitle)
        assertFalse(editDesc.enabled)

        holdUpdate = false
        gate.complete(Unit)
        advanceUntilIdle()
        assertFalse(vm.state.value.descriptionPending)
    }

    @Test
    fun maintainerEditsFailureRollsBackAndShowsAlert() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                val base = preview.loadPullRequestDetail(ref) as CoreValueResult.Success
                return CoreValueResult.Success(
                    base.value.copy(
                        viewerPermissions = base.value.viewerPermissions.copy(maintainerEdits = true),
                        maintainerCanModify = true,
                    ),
                )
            }

            override suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> =
                CoreValueResult.Failure("Permission denied")
        }
        val vm = PullRequestDetailViewModel(target6537, client, ThreadDraftStore(), vmScope(), dispatcher)
        advanceUntilIdle()
        assertTrue(vm.state.value.maintainerEditsValue)

        vm.toggleMaintainerEdits()
        advanceUntilIdle()

        assertTrue(vm.state.value.maintainerEditsValue)
        assertEquals("Could not save maintainer access", vm.state.value.alert?.title)
        assertEquals("Permission denied", vm.state.value.alert?.message)
    }

    @Test
    fun liveChecksPollingUpdatesChecksAfterInterval() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = previewClientWithOfflineMachine()
        var liveChecks = listOf(PullRequestCheck("ci / build", PullRequestCheckStatus.PENDING, "Running"))
        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                val base = preview.loadPullRequestDetail(ref) as CoreValueResult.Success
                return CoreValueResult.Success(base.value.copy(checks = liveChecks))
            }

            override suspend fun loadPullRequestChecks(ref: PullRequestRef): CoreValueResult<List<PullRequestCheck>> =
                CoreValueResult.Success(liveChecks)
        }
        val vm = PullRequestDetailViewModel(target6537, client, ThreadDraftStore(), vmScope(), dispatcher)
        runCurrent()
        assertEquals(PullRequestCheckStatus.PENDING, vm.state.value.detail?.checks?.single()?.status)

        vm.startLiveChecksPolling()
        liveChecks = listOf(PullRequestCheck("ci / build", PullRequestCheckStatus.SUCCESS, "Passed"))
        advanceTimeBy(PullRequestChecksLogic.ACTIVE_POLL_MS)
        runCurrent()

        assertEquals(PullRequestCheckStatus.SUCCESS, vm.state.value.detail?.checks?.single()?.status)
        vm.stopLiveChecksPolling()
    }

    @Test
    fun detailSliceFilesRespectLineLimitAndTypographyFloor() {
        val dir = File("src/main/java/si/goat/mobile/features/prs/detail")
        val files = dir.listFiles { f -> f.extension == "kt" }.orEmpty()
        assertTrue("Expected detail slice Kotlin files", files.isNotEmpty())
        val subFloor = Regex("""\blabelSmall\b|\b(11|10|9|8)\.sp\b""")
        files.forEach { file ->
            val lines = file.readLines()
            assertTrue("${file.name} has ${lines.size} lines (max 600)", lines.size <= 600)
            val text = lines.joinToString("\n")
            assertFalse("${file.name} violates 12.sp typography floor", subFloor.containsMatchIn(text))
        }
    }
}
