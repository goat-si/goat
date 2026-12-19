package si.goat.mobile.features.git

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GitBranchMutationOutcome
import si.goat.mobile.core.GitBranchPage
import si.goat.mobile.core.GitBranchRef
import si.goat.mobile.core.GitChangedFile
import si.goat.mobile.core.GitHostCalls
import si.goat.mobile.core.GitLinkedPullRequest
import si.goat.mobile.core.GitPullOutcome
import si.goat.mobile.core.GitPullOutcomeStatus
import si.goat.mobile.core.GitRefKind
import si.goat.mobile.core.GitStackedAction
import si.goat.mobile.core.GitStackedActionOutcome
import si.goat.mobile.core.GitStackedActionRequest
import si.goat.mobile.core.GitThreadCapabilities
import si.goat.mobile.core.GitThreadStatusSnapshot
import si.goat.mobile.core.GitWorktreeMutationOutcome
import si.goat.mobile.features.pullrequests.data.PullRequestCoreCalls
import si.goat.mobile.navigation.GoatThreadRef

@OptIn(ExperimentalCoroutinesApi::class)
class GitActionRunnerSurvivalTest {
    private val testDispatcher = StandardTestDispatcher()
    private val ref = GoatThreadRef("env-1", "thread-survival-1")

    @Before
    fun setUp() {
        Dispatchers.setMain(testDispatcher)
        GitActionStateStore.clearAllForTest()
        // These tests read the success an action recorded; RN's 5 s auto-dismiss is pinned in GitActionProgressTest.
        GitActionStateStore.resultDismissMs = Long.MAX_VALUE
    }

    @After
    fun tearDown() {
        GitActionStateStore.clearAllForTest()
        Dispatchers.resetMain()
    }

    @Test
    fun overviewPushSurvivesScreenScopeCancellationAndRecordsSuccess() = runTest(testDispatcher) {
        val pushGate = CompletableDeferred<CoreValueResult<GitStackedActionOutcome>>()
        val host = SuspendingGitHostCalls(
            status = defaultReadyStatus(),
            stackedActionGate = pushGate,
        )
        val screenScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val controller = GitOverviewController(ref, host, screenScope, prCalls = host)
        controller.load()
        advanceUntilIdle()

        controller.runDirectAction(GitStackedAction.PUSH)
        runCurrent()
        assertEquals(1, host.stackedCallsStarted)
        assertEquals("Running source control action", GitActionStateStore.operationLabelFor(ref)?.resolveEnglish())

        // Sheet closes while push is suspended on the host.
        screenScope.cancel()
        runCurrent()
        assertEquals("Running source control action", GitActionStateStore.operationLabelFor(ref)?.resolveEnglish())

        val updated = defaultReadyStatus().copy(aheadCount = 0)
        pushGate.complete(
            CoreValueResult.Success(
                GitStackedActionOutcome(toastTitle = "Pushed to feat/work", updatedStatus = updated),
            ),
        )
        advanceUntilIdle()

        assertEquals(1, host.stackedCallsCompleted)
        assertNull(GitActionStateStore.operationLabelFor(ref))
        val notification = GitActionStateStore.notificationFor(ref)
        assertNotNull(notification)
        assertFalse(notification!!.isError)
        assertEquals("Pushed to feat/work", notification.title.resolveEnglish())
        assertTrue((GitActionStateStore.state.value.statusRevisions[ref] ?: 0L) >= 1L)
    }

    @Test
    fun overviewCreatePrFailureSurvivesImmediateScreenScopeCancellation() = runTest(testDispatcher) {
        val prGate = CompletableDeferred<CoreValueResult<GitStackedActionOutcome>>()
        val host = SuspendingGitHostCalls(
            status = defaultReadyStatus(),
            stackedActionGate = prGate,
        )
        val screenScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val controller = GitOverviewController(ref, host, screenScope, prCalls = host)
        controller.load()
        advanceUntilIdle()

        // Mirrors GitOverviewScreen: navigator.goBack() cancels screenScope right before/as action launches.
        screenScope.cancel()
        controller.runDirectAction(GitStackedAction.CREATE_PR)
        runCurrent()
        assertEquals(1, host.stackedCallsStarted)

        prGate.complete(CoreValueResult.Failure("Remote rejected pull request creation"))
        advanceUntilIdle()

        assertEquals(1, host.stackedCallsCompleted)
        assertNull(GitActionStateStore.operationLabelFor(ref))
        val notification = GitActionStateStore.notificationFor(ref)
        assertNotNull(notification)
        assertTrue(notification!!.isError)
        assertEquals("Remote rejected pull request creation", notification.description?.resolveEnglish())
    }

    @Test
    fun overviewPullSurvivesScreenScopeCancellation() = runTest(testDispatcher) {
        val pullGate = CompletableDeferred<CoreValueResult<GitPullOutcome>>()
        val host = SuspendingGitHostCalls(
            status = defaultReadyStatus().copy(behindCount = 2),
            pullGate = pullGate,
        )
        val screenScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val controller = GitOverviewController(ref, host, screenScope, prCalls = host)
        controller.load()
        advanceUntilIdle()

        controller.pullLatest()
        runCurrent()
        assertEquals(1, host.pullCallsStarted)
        assertEquals("Pulling latest changes", GitActionStateStore.operationLabelFor(ref)?.resolveEnglish())

        screenScope.cancel()
        val updated = defaultReadyStatus().copy(behindCount = 0)
        pullGate.complete(
            CoreValueResult.Success(
                GitPullOutcome(GitPullOutcomeStatus.PULLED, "feat/work", updated),
            ),
        )
        advanceUntilIdle()

        assertEquals(1, host.pullCallsCompleted)
        assertNull(GitActionStateStore.operationLabelFor(ref))
        assertEquals("Pulled latest on feat/work", GitActionStateStore.notificationFor(ref)?.title?.resolveEnglish())
        assertTrue((GitActionStateStore.state.value.statusRevisions[ref] ?: 0L) >= 1L)
    }

    @Test
    fun overviewPullRequestMutationsSurviveScreenScopeCancellation() = runTest(testDispatcher) {
        val samplePr = GitLinkedPullRequest(
            host = "github.com",
            repository = "goat-si/goat",
            number = 42,
            url = "https://github.com/goat-si/goat/pull/42",
            title = "Sample PR",
            state = "open",
            isWatching = false,
        )

        // Link failure survives screen cancellation and records failure in store without invoking dead alert.
        val linkGate = CompletableDeferred<CoreValueResult<GitThreadStatusSnapshot>>()
        val host = SuspendingGitHostCalls(
            status = defaultReadyStatus().copy(linkedPullRequests = listOf(samplePr)),
            linkPrGate = linkGate,
        )
        val linkScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val linkController = GitOverviewController(ref, host, linkScope, prCalls = host)
        linkController.load()
        advanceUntilIdle()

        var alertCount = 0
        linkController.linkPullRequest("#99") { _, _ -> alertCount += 1 }
        runCurrent()
        assertEquals(1, host.linkPrCallsStarted)
        linkScope.cancel()
        linkGate.complete(CoreValueResult.Failure("PR #99 not found"))
        advanceUntilIdle()

        assertEquals(1, host.linkPrCallsCompleted)
        assertEquals(0, alertCount)
        assertNull(GitActionStateStore.operationLabelFor(ref))
        assertEquals("PR #99 not found", GitActionStateStore.notificationFor(ref)?.description?.resolveEnglish())
        assertTrue(GitActionStateStore.notificationFor(ref)?.isError == true)

        // Unlink success survives screen cancellation.
        val unlinkGate = CompletableDeferred<CoreValueResult<GitThreadStatusSnapshot>>()
        host.unlinkPrGate = unlinkGate
        val unlinkScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val unlinkController = GitOverviewController(ref, host, unlinkScope, prCalls = host)
        unlinkController.load()
        advanceUntilIdle()

        unlinkController.unlinkPullRequest(samplePr) { _, _ -> alertCount += 1 }
        runCurrent()
        assertEquals(1, host.unlinkPrCallsStarted)
        unlinkScope.cancel()
        unlinkGate.complete(CoreValueResult.Success(defaultReadyStatus().copy(linkedPullRequests = emptyList())))
        advanceUntilIdle()

        assertEquals(1, host.unlinkPrCallsCompleted)
        assertNull(GitActionStateStore.operationLabelFor(ref))

        // Watch toggle failure survives screen cancellation.
        val watchGate = CompletableDeferred<CoreValueResult<GitThreadStatusSnapshot>>()
        host.watchPrGate = watchGate
        val watchScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val watchController = GitOverviewController(ref, host, watchScope, prCalls = host)
        watchController.load()
        advanceUntilIdle()

        watchController.toggleWatchPullRequest(samplePr) { _, _ -> alertCount += 1 }
        runCurrent()
        assertEquals(1, host.watchPrCallsStarted)
        watchScope.cancel()
        watchGate.complete(CoreValueResult.Failure("Watch RPC unavailable"))
        advanceUntilIdle()

        assertEquals(1, host.watchPrCallsCompleted)
        assertEquals(0, alertCount)
        assertNull(GitActionStateStore.operationLabelFor(ref))
        assertEquals("Watch RPC unavailable", GitActionStateStore.notificationFor(ref)?.description?.resolveEnglish())
    }

    @Test
    fun commitSurvivesScreenScopeCancellationAndRecordsOutcome() = runTest(testDispatcher) {
        val commitFailGate = CompletableDeferred<CoreValueResult<GitStackedActionOutcome>>()
        val host = SuspendingGitHostCalls(
            status = defaultReadyStatus().copy(
                hasWorkingTreeChanges = true,
                workingTreeFiles = listOf(GitChangedFile("src/Main.kt", 10, 2)),
            ),
            stackedActionGate = commitFailGate,
        )
        val scopeA = CoroutineScope(SupervisorJob() + testDispatcher)
        val controllerA = GitCommitController(ref, host, scopeA)
        controllerA.load()
        advanceUntilIdle()
        controllerA.updateMessage("feat: commit message")

        var closed = 0
        controllerA.submitCommit(featureBranch = false, isStillFocused = { true }) { closed += 1 }
        runCurrent()
        assertEquals(1, host.stackedCallsStarted)

        scopeA.cancel()
        commitFailGate.complete(CoreValueResult.Failure("Pre-commit hook failed"))
        advanceUntilIdle()

        assertEquals(1, host.stackedCallsCompleted)
        assertEquals(0, closed)
        assertNull(GitActionStateStore.operationLabelFor(ref))
        assertEquals("Pre-commit hook failed", GitActionStateStore.notificationFor(ref)?.description?.resolveEnglish())

        // Also verify commit success survives screen cancellation without calling onCommitted.
        val commitSuccessGate = CompletableDeferred<CoreValueResult<GitStackedActionOutcome>>()
        host.stackedActionGate = commitSuccessGate
        val scopeB = CoroutineScope(SupervisorJob() + testDispatcher)
        val controllerB = GitCommitController(ref, host, scopeB)
        controllerB.load()
        advanceUntilIdle()
        controllerB.updateMessage("feat: second try")

        controllerB.submitCommit(featureBranch = false, isStillFocused = { true }) { closed += 1 }
        runCurrent()
        assertEquals(2, host.stackedCallsStarted)

        scopeB.cancel()
        commitSuccessGate.complete(
            CoreValueResult.Success(GitStackedActionOutcome(toastTitle = "Committed changes")),
        )
        advanceUntilIdle()

        assertEquals(2, host.stackedCallsCompleted)
        assertEquals(0, closed)
        assertNull(GitActionStateStore.operationLabelFor(ref))
        assertEquals("Committed changes", GitActionStateStore.notificationFor(ref)?.title?.resolveEnglish())
    }

    @Test
    fun branchesMutationsSurviveScreenScopeCancellation() = runTest(testDispatcher) {
        val createGate = CompletableDeferred<CoreValueResult<GitBranchMutationOutcome>>()
        val worktreeGate = CompletableDeferred<CoreValueResult<GitWorktreeMutationOutcome>>()
        val switchGate = CompletableDeferred<CoreValueResult<GitBranchMutationOutcome>>()
        val branchToCheckout = GitBranchRef("feat/other", worktreePath = null)
        val host = SuspendingGitHostCalls(
            status = defaultReadyStatus(),
            branches = listOf(
                GitBranchRef("feat/work", current = true, worktreePath = "/repo"),
                branchToCheckout,
            ),
            createBranchGate = createGate,
            createWorktreeGate = worktreeGate,
            switchBranchGate = switchGate,
        )

        // 1. Create branch fails after sheet closes -> failure recorded in store.
        val createScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val createController = GitBranchesController(ref, host, createScope)
        createController.load()
        advanceUntilIdle()
        createController.updateNewBranchName("new-branch")
        var closed = 0
        createController.createAndCheckoutBranch(isStillFocused = { true }) { closed += 1 }
        runCurrent()
        assertEquals(1, host.createBranchCallsStarted)
        createScope.cancel()
        createGate.complete(CoreValueResult.Failure("Branch already exists"))
        advanceUntilIdle()
        assertEquals(1, host.createBranchCallsCompleted)
        assertEquals(0, closed)
        assertEquals("Branch already exists", GitActionStateStore.notificationFor(ref)?.description?.resolveEnglish())

        // 2. Create worktree succeeds after sheet closes -> completes and bumps revision.
        val revBeforeWorktree = GitActionStateStore.state.value.statusRevisions[ref] ?: 0L
        val wtScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val wtController = GitBranchesController(ref, host, wtScope)
        wtController.load()
        advanceUntilIdle()
        wtController.updateWorktreeBaseBranch("main")
        wtController.updateWorktreeBranchName("wt-branch")
        wtController.createWorktree(isStillFocused = { true }) { closed += 1 }
        runCurrent()
        assertEquals(1, host.createWorktreeCallsStarted)
        wtScope.cancel()
        worktreeGate.complete(
            CoreValueResult.Success(GitWorktreeMutationOutcome("feature/wt-branch", "/wt/branch")),
        )
        advanceUntilIdle()
        assertEquals(1, host.createWorktreeCallsCompleted)
        assertEquals(0, closed)
        assertNull(GitActionStateStore.operationLabelFor(ref))
        assertTrue((GitActionStateStore.state.value.statusRevisions[ref] ?: 0L) > revBeforeWorktree)

        // 3. Switch branch fails after sheet closes -> failure recorded in store.
        val switchScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val switchController = GitBranchesController(ref, host, switchScope)
        switchController.load()
        advanceUntilIdle()
        switchController.checkoutBranch(branchToCheckout, isStillFocused = { true }) { closed += 1 }
        runCurrent()
        assertEquals(1, host.switchBranchCallsStarted)
        switchScope.cancel()
        switchGate.complete(CoreValueResult.Failure("Checkout conflict"))
        advanceUntilIdle()
        assertEquals(1, host.switchBranchCallsCompleted)
        assertEquals(0, closed)
        assertEquals("Checkout conflict", GitActionStateStore.notificationFor(ref)?.description?.resolveEnglish())
    }

    @Test
    fun confirmContinueAndFeatureBranchSurviveReturnToThreadCancellation() = runTest(testDispatcher) {
        val defaultStatus = defaultReadyStatus().copy(refName = "main", isDefaultRef = true)

        // 1. continueOnDefaultBranch: onReturnToThread cancels screenScope before action completes.
        val pushGate = CompletableDeferred<CoreValueResult<GitStackedActionOutcome>>()
        val host = SuspendingGitHostCalls(
            status = defaultStatus,
            branches = listOf(GitBranchRef("main", current = true, isDefault = true)),
            stackedActionGate = pushGate,
        )
        val continueScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val continueController = GitConfirmController(ref, "push", host, continueScope)
        continueController.load()
        advanceUntilIdle()

        continueController.continueOnDefaultBranch { continueScope.cancel() }
        runCurrent()
        assertEquals(1, host.stackedCallsStarted)
        pushGate.complete(CoreValueResult.Success(GitStackedActionOutcome(toastTitle = "Pushed to main")))
        advanceUntilIdle()

        assertEquals(1, host.stackedCallsCompleted)
        assertNull(GitActionStateStore.operationLabelFor(ref))
        assertEquals("Pushed to main", GitActionStateStore.notificationFor(ref)?.title?.resolveEnglish())

        // 2. moveToFeatureBranchAndContinue (standalone push): multi-step flow survives return-to-thread cancellation.
        val listGate = CompletableDeferred<CoreValueResult<GitBranchPage>>()
        val createGate = CompletableDeferred<CoreValueResult<GitBranchMutationOutcome>>()
        val secondPushGate = CompletableDeferred<CoreValueResult<GitStackedActionOutcome>>()
        host.listBranchesGate = listGate
        host.createBranchGate = createGate
        host.stackedActionGate = secondPushGate

        val featureScope = CoroutineScope(SupervisorJob() + testDispatcher)
        val featureController = GitConfirmController(ref, "push", host, featureScope)
        featureController.load()
        advanceUntilIdle()

        featureController.moveToFeatureBranchAndContinue { featureScope.cancel() }
        runCurrent()
        assertEquals(1, host.listBranchesCallsStarted)
        assertEquals("Creating branch", GitActionStateStore.operationLabelFor(ref)?.resolveEnglish())

        listGate.complete(
            CoreValueResult.Success(
                GitBranchPage(listOf(GitBranchRef("main", current = true, isDefault = true))),
            ),
        )
        runCurrent()
        assertEquals(1, host.createBranchCallsStarted)

        createGate.complete(CoreValueResult.Success(GitBranchMutationOutcome("feature/update")))
        runCurrent()
        assertEquals(2, host.stackedCallsStarted)
        assertEquals("Running source control action", GitActionStateStore.operationLabelFor(ref)?.resolveEnglish())

        secondPushGate.complete(CoreValueResult.Failure("Push rejected by hook"))
        advanceUntilIdle()

        assertEquals(2, host.stackedCallsCompleted)
        assertNull(GitActionStateStore.operationLabelFor(ref))
        assertEquals("Push rejected by hook", GitActionStateStore.notificationFor(ref)?.description?.resolveEnglish())
    }

    @Test
    fun perThreadRunnersIsolateProgressAndFailuresAcrossThreads() = runTest(testDispatcher) {
        val refA = GoatThreadRef("env-1", "thread-A")
        val refB = GoatThreadRef("env-1", "thread-B")
        val gateA = CompletableDeferred<CoreValueResult<GitStackedActionOutcome>>()
        val gateB = CompletableDeferred<CoreValueResult<GitStackedActionOutcome>>()
        val hostA = SuspendingGitHostCalls(status = defaultReadyStatus(), stackedActionGate = gateA)
        val hostB = SuspendingGitHostCalls(status = defaultReadyStatus(), stackedActionGate = gateB)

        val scopeA = CoroutineScope(SupervisorJob() + testDispatcher)
        val scopeB = CoroutineScope(SupervisorJob() + testDispatcher)
        val controllerA = GitOverviewController(refA, hostA, scopeA, prCalls = hostA)
        val controllerB = GitOverviewController(refB, hostB, scopeB, prCalls = hostB)
        controllerA.load()
        controllerB.load()
        advanceUntilIdle()

        controllerA.runDirectAction(GitStackedAction.PUSH)
        controllerB.runDirectAction(GitStackedAction.CREATE_PR)
        runCurrent()
        scopeA.cancel()
        scopeB.cancel()

        gateA.complete(CoreValueResult.Failure("Push failed on A"))
        runCurrent()
        assertNull(GitActionStateStore.operationLabelFor(refA))
        assertEquals("Running source control action", GitActionStateStore.operationLabelFor(refB)?.resolveEnglish())
        assertEquals("Push failed on A", GitActionStateStore.notificationFor(refA)?.description?.resolveEnglish())
        assertNull(GitActionStateStore.notificationFor(refB))

        gateB.complete(CoreValueResult.Success(GitStackedActionOutcome(toastTitle = "Created PR #10")))
        advanceUntilIdle()
        assertNull(GitActionStateStore.operationLabelFor(refB))
        assertEquals("Created PR #10", GitActionStateStore.notificationFor(refB)?.title?.resolveEnglish())
        assertEquals("Push failed on A", GitActionStateStore.notificationFor(refA)?.description?.resolveEnglish())
    }

    private fun defaultReadyStatus() = GitThreadStatusSnapshot(
        isRepo = true,
        refName = "feat/work",
        threadBranch = "feat/work",
        isDefaultRef = false,
        hasPrimaryRemote = true,
        hasUpstream = true,
        aheadCount = 1,
        behindCount = 0,
        cwd = "/repo",
        capabilities = GitThreadCapabilities(
            canWriteSourceControl = true,
            canChangeThreadBranch = true,
            canManageBranchRefs = true,
            canCreateWorktree = true,
            gitPullSupported = true,
            gitTextGenerationSupported = true,
            canLinkPullRequests = true,
            canWatchPullRequests = true,
            canStartWatchPullRequests = true,
        ),
    )
}

private class SuspendingGitHostCalls(
    var status: GitThreadStatusSnapshot,
    val branches: List<GitBranchRef> = emptyList(),
    var stackedActionGate: CompletableDeferred<CoreValueResult<GitStackedActionOutcome>>? = null,
    var pullGate: CompletableDeferred<CoreValueResult<GitPullOutcome>>? = null,
    var listBranchesGate: CompletableDeferred<CoreValueResult<GitBranchPage>>? = null,
    var createBranchGate: CompletableDeferred<CoreValueResult<GitBranchMutationOutcome>>? = null,
    var createWorktreeGate: CompletableDeferred<CoreValueResult<GitWorktreeMutationOutcome>>? = null,
    var switchBranchGate: CompletableDeferred<CoreValueResult<GitBranchMutationOutcome>>? = null,
    var linkPrGate: CompletableDeferred<CoreValueResult<GitThreadStatusSnapshot>>? = null,
    var unlinkPrGate: CompletableDeferred<CoreValueResult<GitThreadStatusSnapshot>>? = null,
    var watchPrGate: CompletableDeferred<CoreValueResult<GitThreadStatusSnapshot>>? = null,
) : GitHostCalls, PullRequestCoreCalls {
    var stackedCallsStarted = 0; var stackedCallsCompleted = 0
    var pullCallsStarted = 0; var pullCallsCompleted = 0
    var listBranchesCallsStarted = 0
    var createBranchCallsStarted = 0; var createBranchCallsCompleted = 0
    var createWorktreeCallsStarted = 0; var createWorktreeCallsCompleted = 0
    var switchBranchCallsStarted = 0; var switchBranchCallsCompleted = 0
    var linkPrCallsStarted = 0; var linkPrCallsCompleted = 0
    var unlinkPrCallsStarted = 0; var unlinkPrCallsCompleted = 0
    var watchPrCallsStarted = 0; var watchPrCallsCompleted = 0

    override suspend fun loadGitStatus(environmentId: String, threadId: String, refresh: Boolean) =
        CoreValueResult.Success(status)

    override suspend fun listGitBranches(
        environmentId: String, threadId: String, cursor: Int?, limit: Int, refKind: GitRefKind, refresh: Boolean,
    ): CoreValueResult<GitBranchPage> {
        val gate = listBranchesGate
        return if (gate != null && refresh) {
            listBranchesCallsStarted += 1
            gate.await()
        } else {
            CoreValueResult.Success(GitBranchPage(branches))
        }
    }

    override suspend fun runGitStackedAction(
        environmentId: String, threadId: String, request: GitStackedActionRequest,
    ): CoreValueResult<GitStackedActionOutcome> {
        stackedCallsStarted += 1
        val result = stackedActionGate?.await()
            ?: CoreValueResult.Success(GitStackedActionOutcome(toastTitle = "Done", updatedStatus = status))
        stackedCallsCompleted += 1
        return result
    }

    override suspend fun pullGitBranch(environmentId: String, threadId: String): CoreValueResult<GitPullOutcome> {
        pullCallsStarted += 1
        val result = pullGate?.await()
            ?: CoreValueResult.Success(GitPullOutcome(GitPullOutcomeStatus.PULLED, status.refName ?: "main", status))
        pullCallsCompleted += 1
        return result
    }

    override suspend fun switchGitBranch(
        environmentId: String, threadId: String, branchName: String,
    ): CoreValueResult<GitBranchMutationOutcome> {
        switchBranchCallsStarted += 1
        val result = switchBranchGate?.await()
            ?: CoreValueResult.Success(GitBranchMutationOutcome(branchName, status))
        switchBranchCallsCompleted += 1
        return result
    }

    override suspend fun createGitBranch(
        environmentId: String, threadId: String, branchName: String, switchRef: Boolean,
    ): CoreValueResult<GitBranchMutationOutcome> {
        createBranchCallsStarted += 1
        val result = createBranchGate?.await()
            ?: CoreValueResult.Success(GitBranchMutationOutcome(branchName, status))
        createBranchCallsCompleted += 1
        return result
    }

    override suspend fun createGitWorktree(
        environmentId: String, threadId: String, baseBranch: String, newBranch: String,
    ): CoreValueResult<GitWorktreeMutationOutcome> {
        createWorktreeCallsStarted += 1
        val result = createWorktreeGate?.await()
            ?: CoreValueResult.Success(GitWorktreeMutationOutcome(newBranch, "/wt/$newBranch", status))
        createWorktreeCallsCompleted += 1
        return result
    }

    /** A successful gate also becomes the status the follow-up refresh reads, as the host would report it. */
    private suspend fun awaitPrGate(gate: CompletableDeferred<CoreValueResult<GitThreadStatusSnapshot>>?): CoreValueResult<Unit> =
        when (val result = gate?.await() ?: CoreValueResult.Success(status)) {
            is CoreValueResult.Success -> { status = result.value; CoreValueResult.Success(Unit) }
            is CoreValueResult.Failure -> result
        }

    override suspend fun linkThreadPullRequest(environmentId: String, threadId: String, input: String): CoreValueResult<Unit> {
        linkPrCallsStarted += 1
        val result = awaitPrGate(linkPrGate)
        linkPrCallsCompleted += 1
        return result
    }

    override suspend fun unlinkThreadPullRequest(environmentId: String, threadId: String, url: String): CoreValueResult<Unit> {
        unlinkPrCallsStarted += 1
        val result = awaitPrGate(unlinkPrGate)
        unlinkPrCallsCompleted += 1
        return result
    }

    override suspend fun setThreadPullRequestWatch(
        environmentId: String, threadId: String, url: String, watching: Boolean,
    ): CoreValueResult<Unit> {
        watchPrCallsStarted += 1
        val result = awaitPrGate(watchPrGate)
        watchPrCallsCompleted += 1
        return result
    }
}
