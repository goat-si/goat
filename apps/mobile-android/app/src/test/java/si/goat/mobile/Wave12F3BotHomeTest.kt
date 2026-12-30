package si.goat.mobile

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
import si.goat.mobile.features.bots.chat.GoatBotTaskSearchHit
import si.goat.mobile.features.bots.chat.peekTask
import si.goat.mobile.features.bots.chat.GoatBotFollowedThread
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotHomeWorkLogic
import si.goat.mobile.features.bots.chat.GoatBotRoutine
import si.goat.mobile.features.bots.chat.GoatBotSuggestionId
import si.goat.mobile.features.bots.chat.GoatBotTaskSearchUiState
import si.goat.mobile.features.bots.chat.GoatBotWorkKind
import si.goat.mobile.features.bots.chat.GoatBotWorkSection
import si.goat.mobile.features.bots.chat.GoatBotWorkTask
import si.goat.mobile.features.bots.chat.GoatBotWorkThreadRef
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.UnconfiguredGoatBotFullService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

/** Work rows and task search of GOAT Bot Home, and calls that fail closed without a client (N8-209). */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F3BotHomeTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun sampleTask(
        id: String,
        title: String,
        section: GoatBotWorkSection = GoatBotWorkSection.RUNNING,
        statusLabel: String = "Running",
        unread: Boolean = false,
        pinned: Boolean = false,
        threads: List<GoatBotWorkThreadRef> = emptyList(),
    ) = GoatBotWorkTask(
        taskId = id,
        title = title,
        section = section,
        statusLabel = statusLabel,
        lastActivityLabel = "2m ago",
        startedLabel = "Started Dec 19, 2:00 PM",
        unread = unread,
        pinned = pinned,
        workKind = GoatBotWorkKind.CODING,
        threads = threads,
    )

    private fun baseSnapshot(
        isMember: Boolean = false,
        isOnline: Boolean = true,
        environmentId: String? = "env-studio",
        computersCount: Int? = 1,
        routines: List<GoatBotRoutine> = emptyList(),
        routinesKnown: Boolean = true,
        canEditBot: Boolean = false,
        memberDeleted: Boolean = false,
        goatBotHomeSupported: Boolean = true,
        hiddenSuggestions: Set<GoatBotSuggestionId>? = emptySet(),
    ) = GoatBotFullSnapshot(
        botName = if (isMember) "Scout" else "GOAT Bot",
        machineName = "Mac Studio (Office)",
        isOnline = isOnline,
        entries = emptyList(),
        routines = routines,
        isMember = isMember,
        environmentId = environmentId,
        computersCount = computersCount,
        routinesKnown = routinesKnown,
        canEditBot = canEditBot,
        memberDeleted = memberDeleted,
        goatBotHomeSupported = goatBotHomeSupported,
        hiddenSuggestions = hiddenSuggestions,
    )

    @Test
    fun workRowsFollowedThreadsAndTaskSearchFilterFollowRnRules() {
        val followed = listOf(
            GoatBotFollowedThread(
                environmentId = "env-studio",
                threadId = "thr-1",
                title = "Release checklist",
                status = "Running",
                pullRequest = "PR #42",
                canStopFollowing = true,
            ),
        )
        val snap = baseSnapshot().copy(
            threadFollowsSupported = true,
            taskSearchSupported = true,
            taskThreadsSupported = true,
            followedThreads = followed,
        )
        assertTrue(GoatBotHomeWorkLogic.isWorkListEnabled(snap))
        assertTrue(GoatBotHomeWorkLogic.showTaskSearch(snap))
        assertEquals(followed, GoatBotHomeWorkLogic.visibleFollowedThreads(snap))

        // Capability gates hide followed threads and task search when unsupported or offline.
        assertTrue(GoatBotHomeWorkLogic.visibleFollowedThreads(snap.copy(threadFollowsSupported = false)).isEmpty())
        assertFalse(GoatBotHomeWorkLogic.showTaskSearch(snap.copy(taskSearchSupported = false)))
        assertFalse(GoatBotHomeWorkLogic.showTaskSearch(snap.copy(isOnline = false)))
        assertFalse(GoatBotHomeWorkLogic.isWorkListEnabled(snap.copy(isMember = true, membersSupported = false)))
        assertEquals(
            "GOAT Bot's tasks are unavailable while the computer is offline.",
            GoatBotHomeWorkLogic.workUnavailableMessage(snap.copy(isOnline = false), "GOAT Bot"),
        )
        assertEquals(
            "Tasks can't be listed from this server right now.",
            GoatBotHomeWorkLogic.workUnavailableMessage(snap.copy(taskThreadsSupported = false), "GOAT Bot"),
        )

        // Partitioning orders running -> waiting -> finished and collapses finished to 2.
        val tasks = listOf(
            sampleTask("t-fin-1", "Done 1", GoatBotWorkSection.FINISHED, "Done"),
            sampleTask("t-run-1", "Build APK", GoatBotWorkSection.RUNNING, "Running", unread = true),
            sampleTask("t-fin-2", "Done 2", GoatBotWorkSection.FINISHED, "Done"),
            sampleTask("t-wait-1", "Approve deploy", GoatBotWorkSection.WAITING, "Needs input", pinned = true),
            sampleTask("t-fin-3", "Done 3", GoatBotWorkSection.FINISHED, "Done"),
        )
        val collapsed = GoatBotHomeWorkLogic.partitionTasks(tasks, showAllFinished = false)
        assertEquals(listOf("t-run-1"), collapsed.running.map { it.taskId })
        assertEquals(listOf("t-wait-1"), collapsed.waiting.map { it.taskId })
        assertEquals(listOf("t-fin-1", "t-fin-2"), collapsed.visibleFinished.map { it.taskId })
        assertTrue(collapsed.hasHiddenFinished)
        val expanded = GoatBotHomeWorkLogic.partitionTasks(tasks, showAllFinished = true)
        assertEquals(3, expanded.visibleFinished.size)

        // Search validation and case-insensitive filtering.
        assertNull(GoatBotHomeWorkLogic.normalizedSearchQuery("   "))
        assertNull(GoatBotHomeWorkLogic.normalizedSearchQuery("bad\u0000query"))
        val oversized = "a".repeat(257)
        assertTrue(GoatBotHomeWorkLogic.isTaskSearchTooLong(oversized))
        assertNull(GoatBotHomeWorkLogic.normalizedSearchQuery(oversized))
        assertEquals(
            "Search text is too long for task titles.",
            GoatBotHomeWorkLogic.searchStatusLine(GoatBotTaskSearchUiState(query = oversized, tooLong = true)),
        )
        val filtered = GoatBotHomeWorkLogic.filterTasks(tasks, "deploy")
        assertEquals(listOf("t-wait-1"), filtered.tasks.map { it.taskId })
        assertFalse(filtered.capped)
        val emptySearch = GoatBotHomeWorkLogic.filterTasks(tasks, "nonexistent")
        assertTrue(emptySearch.tasks.isEmpty())
        assertEquals(
            "No matching tasks.",
            GoatBotHomeWorkLogic.searchStatusLine(
                GoatBotTaskSearchUiState(query = "nonexistent", result = emptySearch),
            ),
        )
    }

    @Test
    fun newHostCallsFailClosedByDefaultAndWorkInPreviewViewModel() = runTest(dispatcher) {
        val unconfigured = UnconfiguredGoatBotFullService()
        listOf(
            unconfigured.searchBotTasks("build"),
            unconfigured.stopFollowingThread("env-studio", "thr-1"),
            unconfigured.hideSuggestion(GoatBotSuggestionId.PAIR_COMPUTER),
            unconfigured.loadTaskPeek("task-1"),
        ).forEach { result ->
            assertTrue("expected Failure, got $result", result is M4CResult.Failure)
            assertTrue((result as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        }

        // Default interface implementations fail closed too.
        val minimal = object : GoatBotFullService {
            override suspend fun loadSnapshot() = M4CResult.Success(baseSnapshot())
            override suspend fun sendMessage(text: String) = M4CResult.Success(baseSnapshot())
            override suspend fun resetSession() = M4CResult.Success(baseSnapshot())
            override suspend fun readApproval(requestId: String) = M4CResult.Success(null)
            override suspend fun respondToApproval(requestId: String, optionId: String) = M4CResult.Success(baseSnapshot())
            override suspend fun resolveProposal(proposalId: String, accept: Boolean) = M4CResult.Success(baseSnapshot())
            override suspend fun answerQuestion(messageId: String, optionIndex: Int) = M4CResult.Success(baseSnapshot())
            override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean) = M4CResult.Success(baseSnapshot())
            override suspend fun runRoutineNow(routineId: String) = M4CResult.Success(baseSnapshot())
        }
        assertTrue((minimal.searchBotTasks("x") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((minimal.stopFollowingThread("e", "t") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((minimal.hideSuggestion(GoatBotSuggestionId.CUSTOMIZE) as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((minimal.loadTaskPeek("t") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)

        // Preview service + ViewModel flows.
        val vm = GoatBotFullViewModel(
            service = PreviewGoatBotFullService(initial = GoatBotFullFixtures.snapshot(1_700_000_000_000L)),
            clock = { 1_700_000_000_000L },
        )
        vm.load()
        advanceUntilIdle()
        val snap = vm.uiState.value.snapshot!!
        assertTrue(snap.workTasks.isNotEmpty())
        assertTrue(snap.followedThreads.isNotEmpty())

        // Hide suggestion removes it from snapshot.
        vm.hideSuggestion(GoatBotSuggestionId.PAIR_COMPUTER)
        advanceUntilIdle()
        assertTrue(GoatBotSuggestionId.PAIR_COMPUTER in vm.uiState.value.snapshot!!.hiddenSuggestions.orEmpty())

        // Task search returns matching tasks from Preview service and clears on blank query.
        val firstTask = snap.workTasks.first()
        vm.updateTaskSearchQuery(firstTask.title.take(5))
        advanceUntilIdle()
        assertTrue(vm.uiState.value.taskSearch.result!!.tasks.any { it.taskId == firstTask.taskId })
        vm.updateTaskSearchQuery("")
        advanceUntilIdle()
        assertNull(vm.uiState.value.taskSearch.result)

        // Open and close Task Peek.
        vm.openTaskPeek(firstTask.taskId)
        advanceUntilIdle()
        assertEquals(firstTask.taskId, vm.uiState.value.peekTaskId)
        assertNotNull(vm.uiState.value.peekData)
        vm.closeTaskPeek()
        assertNull(vm.uiState.value.peekTaskId)
        assertNull(vm.uiState.value.peekData)

        // A search hit outside the work list still opens its Peek (RN MobileBotTaskSearch.tsx:95-103).
        val oldHit = GoatBotTaskSearchHit(taskId = "task-from-last-month", title = "Rotate the staging keys", startedLabel = "Nov 3")
        assertTrue(snap.workTasks.none { it.taskId == oldHit.taskId })
        vm.openTaskPeek(oldHit.taskId, fromSearch = oldHit)
        advanceUntilIdle()
        assertEquals("Rotate the staging keys", vm.uiState.value.peekTask()?.title)
        vm.closeTaskPeek()
        assertNull(vm.uiState.value.peekTask())

        // Stop following removes the followed thread.
        val firstFollowed = snap.followedThreads.first()
        vm.stopFollowingThread(firstFollowed.environmentId, firstFollowed.threadId)
        advanceUntilIdle()
        assertTrue(
            vm.uiState.value.snapshot!!.followedThreads.none {
                it.environmentId == firstFollowed.environmentId && it.threadId == firstFollowed.threadId
            },
        )
    }
}
