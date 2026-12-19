package si.goat.mobile.features.git

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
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
import si.goat.mobile.core.GitPullOutcome
import si.goat.mobile.core.GitPullOutcomeStatus
import si.goat.mobile.core.GitRefKind
import si.goat.mobile.core.GitStackedAction
import si.goat.mobile.core.GitStackedActionOutcome
import si.goat.mobile.core.GitStackedActionRequest
import si.goat.mobile.core.GitThreadCapabilities
import si.goat.mobile.core.GitThreadStatusSnapshot
import si.goat.mobile.core.GitWorktreeMutationOutcome
import si.goat.mobile.core.HOST_CALL_NOT_ATTACHED
import si.goat.mobile.features.pullrequests.data.PullRequestCoreCalls
import si.goat.mobile.navigation.GoatThreadRef

@OptIn(ExperimentalCoroutinesApi::class)
class GitSheetsStateTest {
    private val testDispatcher = StandardTestDispatcher()
    private val ref = GoatThreadRef("env-1", "thread-1")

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
    fun defaultGitHostCallsFailHonestlyAsNotAttached() = runTest(testDispatcher) {
        val unattached = object : GitHostCalls {}
        val controller = GitOverviewController(ref, unattached, this, prCalls = object : PullRequestCoreCalls {})
        controller.load()
        advanceUntilIdle()

        assertEquals(HOST_CALL_NOT_ATTACHED, controller.uiState.value.loadError)
        val notification = GitActionStateStore.notificationFor(ref)
        assertNotNull(notification)
        assertTrue(notification!!.isError)
        assertEquals(HOST_CALL_NOT_ATTACHED, notification.description?.resolveEnglish())
    }

    @Test
    fun overviewPullUpdatesStatusAndClearsBehindCount() = runTest(testDispatcher) {
        val fake = FakeGitHostCalls(
            status = GitThreadStatusSnapshot(
                refName = "feat/sync",
                behindCount = 2,
                aheadCount = 1,
                capabilities = GitThreadCapabilities(gitPullSupported = true),
            ),
        )
        val controller = GitOverviewController(ref, fake, this, prCalls = object : PullRequestCoreCalls {})
        controller.load()
        advanceUntilIdle()
        assertEquals(2, controller.uiState.value.status?.behindCount)

        controller.pullLatest()
        advanceUntilIdle()
        assertEquals(1, fake.pullCalls)
        assertEquals(0, controller.uiState.value.status?.behindCount)
        assertEquals("Pulled latest on feat/sync", GitActionStateStore.notificationFor(ref)?.title?.resolveEnglish())
    }

    @Test
    fun commitRequiresMessageWithoutTextGenKeepsTypedMessageOnFailureAndRespectsFocus() = runTest(testDispatcher) {
        val files = listOf(
            GitChangedFile("src/include.kt", 12, 3),
            GitChangedFile("src/later.kt", 4, 1),
        )
        val fake = FakeGitHostCalls(
            status = GitThreadStatusSnapshot(
                refName = "feat/commit",
                hasWorkingTreeChanges = true,
                workingTreeFiles = files,
                capabilities = GitThreadCapabilities(gitTextGenerationSupported = false),
            ),
            failStackedAction = "Pre-commit hook failed",
        )
        val controller = GitCommitController(ref, fake, this)
        controller.load()
        advanceUntilIdle()

        assertFalse(controller.uiState.value.canCommit(busy = false, featureBranch = false))
        controller.updateMessage("fix: keep what I typed")
        assertTrue(controller.uiState.value.canCommit(busy = false, featureBranch = false))

        // Exclude second file so filePaths is sent.
        controller.toggleFile("src/later.kt")
        var closedCount = 0
        controller.submitCommit(featureBranch = false, isStillFocused = { true }) { closedCount += 1 }
        advanceUntilIdle()

        assertEquals(0, closedCount)
        assertEquals("fix: keep what I typed", controller.uiState.value.commitMessage)
        assertEquals("Pre-commit hook failed", GitActionStateStore.notificationFor(ref)?.description?.resolveEnglish())
        assertEquals(listOf("src/include.kt"), fake.stackedRequests.last().filePaths)

        // Succeed while unfocused -> should NOT close.
        fake.failStackedAction = null
        controller.submitCommit(featureBranch = false, isStillFocused = { false }) { closedCount += 1 }
        advanceUntilIdle()
        assertEquals(0, closedCount)

        // Succeed while focused -> closes once.
        controller.submitCommit(featureBranch = true, isStillFocused = { true }) { closedCount += 1 }
        advanceUntilIdle()
        assertEquals(1, closedCount)
        assertTrue(fake.stackedRequests.last().featureBranch)
    }

    @Test
    fun commitToggleSelectAllHandlesDisappearingExcludedFilesLikeRn() = runTest(testDispatcher) {
        val fake = FakeGitHostCalls(
            status = GitThreadStatusSnapshot(
                refName = "feat/toggle",
                hasWorkingTreeChanges = true,
                workingTreeFiles = listOf(
                    GitChangedFile("include.ts", 1, 0),
                    GitChangedFile("later.ts", 1, 0),
                ),
                capabilities = GitThreadCapabilities(gitTextGenerationSupported = true),
            ),
        )
        val controller = GitCommitController(ref, fake, this)
        controller.load()
        advanceUntilIdle()

        controller.toggleFile("later.ts")
        assertFalse(controller.uiState.value.allSelected)
        controller.toggleSelectAll()
        assertTrue(controller.uiState.value.allSelected)
        controller.toggleSelectAll()
        assertTrue(controller.uiState.value.noneSelected)
    }

    @Test
    fun branchesOccupancyPaginationBasePreservationAndRunningTurnGuardMatchRn() = runTest(testDispatcher) {
        val pageOne = listOf(
            GitBranchRef("main", current = true, isDefault = true, worktreePath = "/repo"),
            GitBranchRef("feat/other-wt", worktreePath = "/repo-other"),
            GitBranchRef("origin/main", isRemote = true, remoteName = "origin"),
        )
        val pageTwo = listOf(
            GitBranchRef("feat/page-two", worktreePath = null),
        )
        val fake = FakeGitHostCalls(
            status = GitThreadStatusSnapshot(
                refName = "release/stable",
                cwd = "/repo",
                hasRunningTurn = true,
            ),
            pages = mapOf(
                null to GitBranchPage(pageOne, nextCursor = 2, totalCount = 3),
                2 to GitBranchPage(pageTwo, nextCursor = null, totalCount = 3),
            ),
        )
        val controller = GitBranchesController(ref, fake, this)
        // Edit base branch BEFORE status arrives -> edited empty string must be preserved.
        controller.updateWorktreeBaseBranch("")
        controller.load()
        advanceUntilIdle()

        assertEquals("", controller.uiState.value.worktreeBaseBranch)
        assertEquals(listOf("main", "feat/other-wt"), controller.uiState.value.localBranches.map { it.name })
        assertEquals("Checked out in this thread", controller.uiState.value.branchSubtitle(pageOne[0]).resolveEnglish())
        assertEquals("Checked out in another worktree", controller.uiState.value.branchSubtitle(pageOne[1]).resolveEnglish())
        assertFalse(controller.uiState.value.isBranchOccupiedElsewhere(pageOne[0]))
        assertTrue(controller.uiState.value.isBranchOccupiedElsewhere(pageOne[1]))

        // Pagination appends local branches without duplicates.
        controller.loadNextPage()
        advanceUntilIdle()
        assertEquals(
            listOf("main", "feat/other-wt", "feat/page-two"),
            controller.uiState.value.localBranches.map { it.name },
        )
        assertNull(controller.uiState.value.nextCursor)

        // Running turn blocks worktree creation before hitting host.
        controller.updateWorktreeBaseBranch("main")
        controller.updateWorktreeBranchName("new wt")
        var closed = 0
        controller.createWorktree(isStillFocused = { true }) { closed += 1 }
        advanceUntilIdle()
        assertEquals(0, closed)
        assertEquals(0, fake.worktreeRequests.size)
        assertEquals(WORKTREE_MOVE_BUSY_MESSAGE, GitActionStateStore.notificationFor(ref)?.description)
        assertEquals(
            "This thread has a turn running, and moving it to another worktree would end it. Wait for the turn to finish, or press Stop, then try again.",
            GitActionStateStore.notificationFor(ref)?.description?.resolveEnglish(),
        )

        // Checkout occupied branch does nothing; checkout available branch succeeds.
        controller.checkoutBranch(pageOne[1], isStillFocused = { true }) { closed += 1 }
        advanceUntilIdle()
        assertEquals(0, fake.switchedBranches.size)

        controller.checkoutBranch(pageTwo[0], isStillFocused = { true }) { closed += 1 }
        advanceUntilIdle()
        assertEquals(listOf("feat/page-two"), fake.switchedBranches)
        assertEquals(1, closed)
    }

    @Test
    fun confirmHonorsRouteActionAndHandlesFeatureBranchFlow() = runTest(testDispatcher) {
        val fake = FakeGitHostCalls(
            status = GitThreadStatusSnapshot(
                refName = "main",
                isDefaultRef = true,
                capabilities = GitThreadCapabilities(
                    canWriteSourceControl = true,
                    canChangeThreadBranch = true,
                    canManageBranchRefs = true,
                ),
            ),
            pages = mapOf(
                null to GitBranchPage(
                    listOf(
                        GitBranchRef("main", current = true, isDefault = true),
                        GitBranchRef("feature/update"),
                    ),
                ),
            ),
        )

        // Non-confirmable action ("commit") leaves copy null and runs nothing.
        val invalid = GitConfirmController(ref, "commit", fake, this)
        invalid.load()
        advanceUntilIdle()
        assertNull(invalid.uiState.value.copy)
        invalid.continueOnDefaultBranch {}
        advanceUntilIdle()
        assertTrue(fake.stackedRequests.isEmpty())

        // Standalone push -> feature branch creates feature/update-2 then pushes.
        val pushConfirm = GitConfirmController(ref, "push", fake, this)
        pushConfirm.load()
        advanceUntilIdle()
        assertEquals("Push to default branch?", pushConfirm.uiState.value.copy?.title?.resolveEnglish())
        assertEquals("Push to main", pushConfirm.uiState.value.copy?.continueLabel?.resolveEnglish())
        var returned = 0
        pushConfirm.moveToFeatureBranchAndContinue { returned += 1 }
        advanceUntilIdle()
        assertEquals(1, returned)
        assertEquals(listOf("feature/update-2"), fake.createdBranches)
        assertEquals(GitStackedAction.PUSH, fake.stackedRequests.last().action)
        assertFalse(fake.stackedRequests.last().featureBranch)

        // Commit+push -> passes featureBranch=true directly without standalone createGitBranch.
        val commitPushConfirm = GitConfirmController(ref, "commit_push", fake, this)
        commitPushConfirm.load()
        advanceUntilIdle()
        assertEquals("Commit & push to default branch?", commitPushConfirm.uiState.value.copy?.title?.resolveEnglish())
        commitPushConfirm.moveToFeatureBranchAndContinue { returned += 1 }
        advanceUntilIdle()
        assertEquals(2, returned)
        assertEquals(1, fake.createdBranches.size)
        assertEquals(GitStackedAction.COMMIT_PUSH, fake.stackedRequests.last().action)
        assertTrue(fake.stackedRequests.last().featureBranch)
    }

    @Test
    fun confirmDisablesStandaloneFeatureBranchPushWhenManageBranchRefsIsFalse() = runTest(testDispatcher) {
        val fake = FakeGitHostCalls(
            status = GitThreadStatusSnapshot(
                refName = "main",
                isDefaultRef = true,
                capabilities = GitThreadCapabilities(
                    canWriteSourceControl = true,
                    canChangeThreadBranch = true,
                    canManageBranchRefs = false,
                ),
            ),
        )
        val commitPushPr = GitConfirmController(ref, "commit_push_pr", fake, this)
        commitPushPr.load()
        advanceUntilIdle()
        assertTrue(commitPushPr.uiState.value.canFeatureBranchContinue)

        val push = GitConfirmController(ref, "push", fake, this)
        push.load()
        advanceUntilIdle()
        assertFalse(push.uiState.value.canFeatureBranchContinue)
    }
}

private class FakeGitHostCalls(
    var status: GitThreadStatusSnapshot,
    val pages: Map<Int?, GitBranchPage> = mapOf(null to GitBranchPage(emptyList())),
    var failStackedAction: String? = null,
) : GitHostCalls {
    var pullCalls = 0
    val stackedRequests = mutableListOf<GitStackedActionRequest>()
    val switchedBranches = mutableListOf<String>()
    val createdBranches = mutableListOf<String>()
    val worktreeRequests = mutableListOf<Pair<String, String>>()

    override suspend fun loadGitStatus(
        environmentId: String,
        threadId: String,
        refresh: Boolean,
    ): CoreValueResult<GitThreadStatusSnapshot> = CoreValueResult.Success(status)

    override suspend fun listGitBranches(
        environmentId: String,
        threadId: String,
        cursor: Int?,
        limit: Int,
        refKind: GitRefKind,
        refresh: Boolean,
    ): CoreValueResult<GitBranchPage> =
        CoreValueResult.Success(pages[cursor] ?: GitBranchPage(emptyList()))

    override suspend fun runGitStackedAction(
        environmentId: String,
        threadId: String,
        request: GitStackedActionRequest,
    ): CoreValueResult<GitStackedActionOutcome> {
        stackedRequests += request
        failStackedAction?.let { return CoreValueResult.Failure(it) }
        return CoreValueResult.Success(GitStackedActionOutcome(toastTitle = "Done", updatedStatus = status))
    }

    override suspend fun pullGitBranch(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<GitPullOutcome> {
        pullCalls += 1
        status = status.copy(behindCount = 0)
        return CoreValueResult.Success(
            GitPullOutcome(GitPullOutcomeStatus.PULLED, status.refName ?: "main", status),
        )
    }

    override suspend fun switchGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
    ): CoreValueResult<GitBranchMutationOutcome> {
        switchedBranches += branchName
        status = status.copy(refName = branchName)
        return CoreValueResult.Success(GitBranchMutationOutcome(branchName, status))
    }

    override suspend fun createGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
        switchRef: Boolean,
    ): CoreValueResult<GitBranchMutationOutcome> {
        createdBranches += branchName
        status = status.copy(refName = branchName, isDefaultRef = false)
        return CoreValueResult.Success(GitBranchMutationOutcome(branchName, status))
    }

    override suspend fun createGitWorktree(
        environmentId: String,
        threadId: String,
        baseBranch: String,
        newBranch: String,
    ): CoreValueResult<GitWorktreeMutationOutcome> {
        worktreeRequests += baseBranch to newBranch
        return CoreValueResult.Success(GitWorktreeMutationOutcome(newBranch, "/wt/$newBranch", status))
    }
}
