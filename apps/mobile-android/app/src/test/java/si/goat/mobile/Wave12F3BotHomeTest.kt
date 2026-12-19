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
import si.goat.mobile.features.goatbotfull.GoatBotTaskSearchHit
import si.goat.mobile.features.goatbotfull.peekTask
import si.goat.mobile.core.pairing.ConnectHubIntent
import si.goat.mobile.features.goatbotfull.GoatBotFollowedThread
import si.goat.mobile.features.goatbotfull.GoatBotFullFixtures
import si.goat.mobile.features.goatbotfull.GoatBotFullService
import si.goat.mobile.features.goatbotfull.GoatBotFullSnapshot
import si.goat.mobile.features.goatbotfull.GoatBotFullViewModel
import si.goat.mobile.features.goatbotfull.GoatBotHomeActionTarget
import si.goat.mobile.features.goatbotfull.GoatBotHomeSuggestions
import si.goat.mobile.features.goatbotfull.GoatBotHomeTargets
import si.goat.mobile.features.goatbotfull.GoatBotHomeWorkLogic
import si.goat.mobile.features.goatbotfull.GoatBotPeekActivityItem
import si.goat.mobile.features.goatbotfull.GoatBotPeekStep
import si.goat.mobile.features.goatbotfull.GoatBotPeekStepKind
import si.goat.mobile.features.goatbotfull.GoatBotRoutine
import si.goat.mobile.features.goatbotfull.GoatBotRoutineSchedule
import si.goat.mobile.features.goatbotfull.GoatBotSuggestionId
import si.goat.mobile.features.goatbotfull.GoatBotTaskSearchResult
import si.goat.mobile.features.goatbotfull.GoatBotTaskSearchUiState
import si.goat.mobile.features.goatbotfull.GoatBotWorkKind
import si.goat.mobile.features.goatbotfull.GoatBotWorkSection
import si.goat.mobile.features.goatbotfull.GoatBotWorkTask
import si.goat.mobile.features.goatbotfull.GoatBotWorkThreadRef
import si.goat.mobile.features.goatbotfull.PreviewGoatBotFullService
import si.goat.mobile.features.goatbotfull.UnconfiguredGoatBotFullService
import si.goat.mobile.features.goatbotfull.openGoatBotHomeTarget
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/** Parity pass 7 (N8-209): GOAT Bot Home suggested actions, Work section, Task Peek and Edit button. */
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

    private fun navigatorWith(vararg names: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry()
        names.forEach { name -> registry.register(name) {} }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    private fun sampleRoutine(id: String = "r1") = GoatBotRoutine(
        id = id,
        title = "Morning check",
        prompt = "Summarize news",
        enabled = true,
        schedule = GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0),
        nextRunAtMillis = 1000L,
        lastRunAtMillis = null,
        lastRunLabel = null,
        lastFailed = false,
        lastError = null,
    )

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
    fun suggestedActionsFollowRnEligibilityOrderCapAndHiddenState() {
        // Three apply -> capped at 2, most useful first: pair-computer, new-routine.
        val allThree = baseSnapshot(computersCount = 1, routines = emptyList())
        val firstTwo = GoatBotHomeSuggestions.resolve(
            snapshot = allThree,
            botName = "GOAT Bot",
            canPairDestination = true,
            canDraftRoutine = true,
            canCustomizeDestination = true,
        )
        assertEquals(
            listOf(GoatBotSuggestionId.PAIR_COMPUTER, GoatBotSuggestionId.NEW_ROUTINE),
            firstTwo.map { it.id },
        )
        assertEquals("Add another computer", firstTwo[0].title)
        assertEquals("Pair a computer", firstTwo[0].action)
        assertEquals("Set up a routine", firstTwo[1].title)
        assertEquals("Start in chat", firstTwo[1].action)

        // Hiding pair-computer lets customize in.
        val afterHide = GoatBotHomeSuggestions.resolve(
            snapshot = allThree.copy(hiddenSuggestions = setOf(GoatBotSuggestionId.PAIR_COMPUTER)),
            botName = "GOAT Bot",
            canPairDestination = true,
            canDraftRoutine = true,
            canCustomizeDestination = true,
        )
        assertEquals(
            listOf(GoatBotSuggestionId.NEW_ROUTINE, GoatBotSuggestionId.CUSTOMIZE),
            afterHide.map { it.id },
        )
        assertEquals("Customize GOAT Bot", afterHide[1].title)
        assertEquals("Open settings", afterHide[1].action)
        assertEquals("Change its profile, home computer and alerts.", afterHide[1].body)

        // Member bot customize copy says Edit bot + name, look and instructions.
        val memberCustomize = GoatBotHomeSuggestions.resolve(
            snapshot = baseSnapshot(
                isMember = true,
                computersCount = 2,
                routines = listOf(sampleRoutine()),
                canEditBot = true,
            ),
            botName = "Scout",
            canPairDestination = true,
            canDraftRoutine = true,
            canCustomizeDestination = true,
        )
        assertEquals(listOf(GoatBotSuggestionId.CUSTOMIZE), memberCustomize.map { it.id })
        assertEquals("Customize Scout", memberCustomize[0].title)
        assertEquals("Edit bot", memberCustomize[0].action)
        assertEquals("Change its name, look and instructions.", memberCustomize[0].body)

        // Unknown computers / unknown routines / null hidden list / missing environmentId -> hidden.
        assertEquals(
            emptyList<GoatBotSuggestionId>(),
            GoatBotHomeSuggestions.resolve(
                snapshot = baseSnapshot(hiddenSuggestions = null),
                botName = "GOAT Bot",
                canPairDestination = true,
                canDraftRoutine = true,
                canCustomizeDestination = true,
            ).map { it.id },
        )
        assertEquals(
            emptyList<GoatBotSuggestionId>(),
            GoatBotHomeSuggestions.resolve(
                snapshot = baseSnapshot(environmentId = null),
                botName = "GOAT Bot",
                canPairDestination = true,
                canDraftRoutine = true,
                canCustomizeDestination = true,
            ).map { it.id },
        )
        assertEquals(
            emptyList<GoatBotSuggestionId>(),
            GoatBotHomeSuggestions.resolve(
                snapshot = baseSnapshot(
                    computersCount = null,
                    routinesKnown = false,
                    goatBotHomeSupported = false,
                ),
                botName = "GOAT Bot",
                canPairDestination = true,
                canDraftRoutine = true,
                canCustomizeDestination = true,
            ).map { it.id },
        )

        // Missing destinations keep suggestions hidden (never dead controls).
        assertEquals(
            emptyList<GoatBotSuggestionId>(),
            GoatBotHomeSuggestions.resolve(
                snapshot = allThree,
                botName = "GOAT Bot",
                canPairDestination = false,
                canDraftRoutine = false,
                canCustomizeDestination = false,
            ).map { it.id },
        )
    }

    @Test
    fun editButtonHiddenForMainBotDeletedOrWithoutDestination() {
        // RN MobileNewBotNameRow.tsx:20,51 & MobileBotWork.tsx:887: Edit is absent for the main bot.
        assertFalse(
            GoatBotHomeTargets.canEditBot(
                snapshot = baseSnapshot(isMember = false, canEditBot = true),
                canOpenSettingsGoatBot = true,
            ),
        )
        // Member bot without registered destination stays hidden.
        val member = baseSnapshot(isMember = true, canEditBot = true)
        assertFalse(GoatBotHomeTargets.canEditBot(member, canOpenSettingsGoatBot = false))
        assertNull(GoatBotHomeTargets.editBotRoute(member, canOpenSettingsGoatBot = false))
        // Deleted, offline, or non-editable member stays hidden.
        assertFalse(GoatBotHomeTargets.canEditBot(member.copy(memberDeleted = true), canOpenSettingsGoatBot = true))
        assertFalse(GoatBotHomeTargets.canEditBot(member.copy(canEditBot = false), canOpenSettingsGoatBot = true))
        assertFalse(GoatBotHomeTargets.canEditBot(member.copy(isOnline = false), canOpenSettingsGoatBot = true))
        // RN opens the member's own edit sheet (MobileNewBotNameRow.tsx:36,51). Android has no member edit screen,
        // and the GOAT Bot settings page cannot edit one member, so Edit and member Customize stay hidden.
        assertFalse(GoatBotHomeTargets.canEditBot(member, canOpenSettingsGoatBot = true))
        assertNull(GoatBotHomeTargets.editBotRoute(member, canOpenSettingsGoatBot = true))
        assertNull(GoatBotHomeTargets.customizeTarget(member, canOpenSettingsGoatBot = true))
    }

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
    fun targetsForCustomizePairAndThreadRespectNavigatorRegistration() {
        val emptyNav = navigatorWith()
        val fullNav = navigatorWith(
            GoatRouteName.Settings,
            GoatRouteName.SettingsGoatBot,
            GoatRouteName.SettingsEnvironmentNew,
            GoatRouteName.Thread,
        )

        // Customize (main bot -> SettingsGoatBot).
        val mainSnap = baseSnapshot(isMember = false, goatBotHomeSupported = true)
        assertNull(GoatBotHomeTargets.customizeTarget(mainSnap, emptyNav.canOpen(GoatRouteName.SettingsGoatBot)))
        val customize = GoatBotHomeTargets.customizeTarget(mainSnap, fullNav.canOpen(GoatRouteName.SettingsGoatBot))
        assertTrue(customize is GoatBotHomeActionTarget.OpenSettingsGoatBot)
        // RN pushes the page over the bot chat, so Back returns to the chat (GoatBotScreen.tsx:702).
        val before = fullNav.stack.map { it.route.name }
        assertTrue(openGoatBotHomeTarget(fullNav, customize!!))
        assertEquals(before + GoatRouteName.SettingsGoatBot, fullNav.stack.map { it.route.name })
        assertTrue(fullNav.goBack())
        assertEquals(before, fullNav.stack.map { it.route.name })

        // Pair computer -> SettingsEnvironmentNew with ADD_SERVER intent (RN mobileBotSuggestions.ts:15).
        assertNull(GoatBotHomeTargets.pairComputerTarget(emptyNav.canOpen(GoatRouteName.SettingsEnvironmentNew)))
        val pair = GoatBotHomeTargets.pairComputerTarget(fullNav.canOpen(GoatRouteName.SettingsEnvironmentNew))
        assertNotNull(pair)
        assertEquals(ConnectHubIntent.ADD_SERVER, pair!!.intent)
        // RN pushes the pairing route over the bot chat, so Back returns to the chat (GoatBotScreen.tsx:704-716).
        val beforePair = fullNav.stack.map { it.route.name }
        assertTrue(openGoatBotHomeTarget(fullNav, pair))
        assertEquals(beforePair + GoatRouteName.SettingsEnvironmentNew, fullNav.stack.map { it.route.name })
        val topPair = fullNav.topRoute as GoatRoute.SettingsPage
        assertEquals(GoatRouteName.SettingsEnvironmentNew, topPair.name)
        assertEquals("add-server", topPair.params["intent"])
        assertTrue(fullNav.goBack())
        assertEquals(beforePair, fullNav.stack.map { it.route.name })

        // Followed thread / task thread -> GoatRoute.Thread only when navigator.canDraw it.
        assertNull(GoatBotHomeTargets.threadRoute("env-studio", "thr-1", emptyNav::canDraw))
        val threadRoute = GoatBotHomeTargets.threadRoute("env-studio", "thr-1", fullNav::canDraw)
        assertEquals(
            GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-studio", "thr-1"))),
            threadRoute,
        )
        assertTrue(openGoatBotHomeTarget(fullNav, GoatBotHomeActionTarget.OpenThread(threadRoute!!)))
        assertEquals(threadRoute, fullNav.topRoute)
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

    @Test
    fun peekMetadataAndTaskAccessibilityLabelsMatchRn() {
        val task = sampleTask(
            id = "t1",
            title = "Ship Android build",
            section = GoatBotWorkSection.RUNNING,
            statusLabel = "Running",
            unread = true,
            pinned = true,
        ).copy(
            attemptLabel = "Attempt 2",
            activityPreview = listOf(
                GoatBotPeekActivityItem.WorkFold(
                    key = "w1",
                    isRunning = false,
                    durationLabel = "12s",
                    completedSteps = listOf(GoatBotPeekStep("s1", GoatBotPeekStepKind.RUN, "Ran unit tests")),
                ),
            ),
        )
        assertEquals(
            "Running · Attempt 2 · Unread · Pinned",
            GoatBotHomeWorkLogic.peekMetadataLine(task),
        )
        assertEquals(
            "Ship Android build, Running, 2m ago, Unread, Pinned, Coding",
            GoatBotHomeWorkLogic.taskAccessibilityLabel(task),
        )
    }
}
