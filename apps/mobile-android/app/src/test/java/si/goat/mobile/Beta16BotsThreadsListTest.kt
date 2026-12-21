package si.goat.mobile

import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.getValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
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
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import java.util.concurrent.TimeUnit
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.rosterSections
import si.goat.mobile.features.bots.chat.GoatBotActivityLine
import si.goat.mobile.features.bots.chat.GoatBotActivityMark
import si.goat.mobile.features.bots.chat.GoatBotActivityStep
import si.goat.mobile.features.bots.chat.GoatBotActivityStepState
import si.goat.mobile.features.bots.chat.GoatBotAwayInterval
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotComposerBar
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotHomeWorkSection
import si.goat.mobile.features.bots.chat.GoatBotNewBelowAction
import si.goat.mobile.features.bots.chat.GoatBotOnScreenTracker
import si.goat.mobile.features.bots.chat.GoatBotPeekActivityItem
import si.goat.mobile.features.bots.chat.GoatBotPeekStep
import si.goat.mobile.features.bots.chat.GoatBotPeekStepKind
import si.goat.mobile.features.bots.chat.GoatBotQuestionCard
import si.goat.mobile.features.bots.chat.GoatBotStepsAbove
import si.goat.mobile.features.bots.chat.GoatBotStepsOpenState
import si.goat.mobile.features.bots.chat.GoatBotTaskActivityDisclosure
import si.goat.mobile.features.bots.chat.GoatBotTaskSummaryFold
import si.goat.mobile.features.bots.chat.GoatBotVisitStore
import si.goat.mobile.features.bots.chat.GoatBotVoiceSupport
import si.goat.mobile.features.bots.chat.GoatBotWorkSection
import si.goat.mobile.features.bots.chat.GoatBotWorkTask
import si.goat.mobile.features.bots.chat.GoatBotWorkThreadRef
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.computeGoatBotActivityPlacement
import si.goat.mobile.features.bots.chat.computeGoatBotUnreadMark
import si.goat.mobile.features.bots.chat.initialGoatBotNewBelow
import si.goat.mobile.features.bots.chat.isLongTaskSummary
import si.goat.mobile.features.bots.chat.reduceGoatBotNewBelow
import si.goat.mobile.features.bots.tab.BotsRosterContent
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.LaunchPageSnapshot
import si.goat.mobile.features.threads.list.LaunchPageSourceSnapshot
import si.goat.mobile.features.threads.list.THREAD_LIST_V2_LAUNCH_PAGE
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.buildThreadProjectOptions
import si.goat.mobile.features.threads.list.canonicalRepositoryIdentity
import si.goat.mobile.features.threads.list.formatVisibleElapsedDuration
import si.goat.mobile.features.threads.list.launchPagesByRowKey
import si.goat.mobile.features.threads.list.opensWithLaunchRead
import si.goat.mobile.features.threads.list.resolveLauncherChildCounts
import si.goat.mobile.features.threads.list.resolveVisibleActiveTickKeys
import si.goat.mobile.features.threads.list.shouldRunVisibleTickClock
import si.goat.mobile.features.threads.list.stripManagedBareRepoSuffix
import si.goat.mobile.features.threads.list.threadMatchesProject
import si.goat.mobile.features.voice.VoicePermission
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.preview.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta16BotsThreadsListTest {

    private val testDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() {
        GoatBotOnScreenTracker.resetForTests()
        GoatBotVisitStore.resetForTests()
    }

    @After
    fun tearDown() {
        GoatBotOnScreenTracker.resetForTests()
        GoatBotVisitStore.resetForTests()
    }

    // -------------------------------------------------------------------------
    // Part A — S1-01: On-Screen Notification & Badge Suppression
    // -------------------------------------------------------------------------

    @Test
    fun s1_01_onScreenTrackerSuppressesForegroundPushesAndBadgesForVisibleBotOnly() {
        assertNull(GoatBotOnScreenTracker.currentRoute())
        assertFalse(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-1", "thr-bot"))
        assertFalse(GoatBotOnScreenTracker.shouldSuppressUnreadBadge("env-1", "thr-bot"))

        val release = GoatBotOnScreenTracker.markOnScreen("env-1", "thr-bot")
        assertEquals("/threads/env-1/thr-bot", GoatBotOnScreenTracker.currentRoute())
        assertTrue(GoatBotOnScreenTracker.isOnScreen("env-1", "thr-bot"))
        assertTrue(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-1", "thr-bot"))
        assertTrue(GoatBotOnScreenTracker.shouldSuppressUnreadBadge("env-1", "thr-bot"))
        assertFalse(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-1", "thr-other"))
        assertEquals("/threads/env-1/thr-bot", GoatBotOnScreenTracker.threadOnScreenWith(null))
        assertEquals("/threads/env-1/coding", GoatBotOnScreenTracker.threadOnScreenWith("/threads/env-1/coding"))

        // Replacing with another conversation makes the earlier release a safe no-op.
        val releaseSecond = GoatBotOnScreenTracker.markOnScreen("env-1", "thr-bot-2")
        release()
        assertEquals("/threads/env-1/thr-bot-2", GoatBotOnScreenTracker.currentRoute())
        releaseSecond()
        assertNull(GoatBotOnScreenTracker.currentRoute())
    }

    @Test
    fun s1_01_botChatScreenTracksVisibilityAndReleasesWhenHomeSheetCoversChat() {
        val snap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            environmentId = "env-studio",
            activeThreadId = "thr-bot-main",
            entries = listOf(GoatBotEntry.Bot("b1", "Hello", 1_000L)),
            routines = emptyList(),
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial = snap, clock = { 2_000L }))
        vm.load()
        ShadowLooper.idleMainLooper()

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    GoatBotChatScreen(
                        viewModel = vm,
                        onBack = {},
                        onOpenArtifact = null,
                    )
                }
            }
            settleCompose()
            assertTrue(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-studio", "thr-bot-main"))

            // Opening Home sheet covers chat -> suppression clears (RN GoatBotScreen.tsx:447 `!homeOpen`).
            vm.openHomeSheet()
            settleCompose()
            assertFalse(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-studio", "thr-bot-main"))

            // Closing Home sheet restores suppression.
            vm.closeHomeSheet()
            settleCompose()
            assertTrue(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-studio", "thr-bot-main"))
        } finally {
            disposeActivity(controller)
        }
        assertFalse(GoatBotOnScreenTracker.shouldSuppressForegroundNotification("env-studio", "thr-bot-main"))
    }

    // -------------------------------------------------------------------------
    // Part A — S1-02: Unread "New" Divider, New-Below Pill & visit Persistence
    // -------------------------------------------------------------------------

    @Test
    fun s1_02_unreadMarkAndNewBelowReducerMatchRnParity() {
        val rows = listOf(
            GoatBotEntry.User("u1", "Hi", 1_000L, GoatBotDelivery.READ),
            GoatBotEntry.Bot("b1", "Old reply", 2_000L),
            GoatBotEntry.Bot("b2", "Unread 1", 3_000L),
            GoatBotEntry.Bot("b3", "Unread 2", 4_000L),
        )
        val mark = computeGoatBotUnreadMark(
            entries = rows,
            readUpToMillis = 2_000L,
            newestAtOpenMillis = 4_000L,
            keptIds = emptySet(),
            away = emptyList(),
        )
        assertNotNull(mark)
        assertEquals("b2", mark!!.firstId)
        assertEquals(2, mark.count)
        assertEquals(listOf("b2", "b3"), mark.ids)

        // Away interval marks newly arrived reply after previous visit was read.
        val awayMark = computeGoatBotUnreadMark(
            entries = rows + GoatBotEntry.Bot("b4", "While away", 6_000L),
            readUpToMillis = null,
            newestAtOpenMillis = null,
            keptIds = emptySet(),
            away = listOf(GoatBotAwayInterval(afterMillis = 4_000L, upToMillis = 6_000L)),
        )
        assertNotNull(awayMark)
        assertEquals("b4", awayMark!!.firstId)
        assertEquals(1, awayMark.count)

        // New-below reducer: ignores older disjoint history, counts fresh arrivals while scrolled up, clears at end.
        var nb = initialGoatBotNewBelow("env:thr", listOf("b1", "b2"))
        nb = reduceGoatBotNewBelow(nb, GoatBotNewBelowAction.Scroll(atEnd = false))
        // Prepending older history (before known b1) does NOT increment unread.
        nb = reduceGoatBotNewBelow(nb, GoatBotNewBelowAction.Messages(listOf("b0", "b1", "b2")))
        assertEquals(0, nb.unread.size)
        // Fresh bot reply below increments unread once.
        nb = reduceGoatBotNewBelow(nb, GoatBotNewBelowAction.Messages(listOf("b0", "b1", "b2", "b3")))
        assertEquals(listOf("b3"), nb.unread)
        // Same streaming id does not double-count.
        nb = reduceGoatBotNewBelow(nb, GoatBotNewBelowAction.Messages(listOf("b0", "b1", "b2", "b3")))
        assertEquals(1, nb.unread.size)
        // Caught up clears unread.
        nb = reduceGoatBotNewBelow(nb, GoatBotNewBelowAction.CaughtUp)
        assertEquals(0, nb.unread.size)
    }

    @Test
    fun s1_02_botChatScreenRendersNewDividerAndPersistsVisitCursor() {
        GoatBotVisitStore.recordVisit("env-studio", "thr-visit", 2_000L)
        val snap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            environmentId = "env-studio",
            activeThreadId = "thr-visit",
            entries = listOf(
                GoatBotEntry.Bot("b1", "Read reply", 1_500L),
                GoatBotEntry.Bot("b2", "Brand new reply", 3_500L),
            ),
            routines = emptyList(),
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial = snap, clock = { 4_000L }))
        vm.load()
        ShadowLooper.idleMainLooper()

        val controller = renderCompose {
            GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null)
        }
        try {
            val nodes = collectSemantics(controller)
            assertTrue(
                "Expected 'New' unread divider above unread bot messages",
                nodes.any { it.textOrDesc().contains("New") },
            )
            // Persisted visit cursor advances monotonically to newest message timestamp.
            assertEquals(3_500L, GoatBotVisitStore.lastVisitedAtMillis("env-studio", "thr-visit"))
        } finally {
            disposeActivity(controller)
        }
    }

    // -------------------------------------------------------------------------
    // Part A — S1-03: Interactive Bot Question Cards (Chips + Freeform Answer)
    // -------------------------------------------------------------------------

    @Test
    fun s1_03_questionCardSupportsOptionTapAndInlineFreeformSubmission() {
        var pickedIndex: Int? = null
        var submittedFreeform: String? = null
        val entry = GoatBotEntry.Bot(
            id = "q-1",
            text = "Which release track?",
            createdAtMillis = 1_000L,
            options = listOf("Beta", "Nightly"),
        )
        val controller = renderCompose {
            GoatBotQuestionCard(
                entry = entry,
                canAnswer = true,
                onAnswer = { pickedIndex = it },
                onAnswerFreeform = { submittedFreeform = it },
            )
        }
        val initialNodes = collectSemantics(controller)
        // Option chip tap works.
        val betaNode = initialNodes.firstOrNull { it.textOrDesc().contains("Beta") && it.isClickable() }
        assertNotNull("Expected clickable 'Beta' option chip", betaNode)
        betaNode!!.click()
        settleCompose()
        assertEquals(0, pickedIndex)

        // Tapping interactive "Something else" opens freeform input & Submit action.
        val somethingElseNode = collectSemantics(controller)
            .firstOrNull { it.textOrDesc().contains("Something else") && it.isClickable() }
        assertNotNull("Expected interactive 'Something else' control", somethingElseNode)
        somethingElseNode!!.click()
        settleCompose()

        val afterExpandNodes = collectSemantics(controller)
        val inputNode = afterExpandNodes.firstOrNull {
            it.config.getOrNull(SemanticsActions.SetText) != null
        }
        assertNotNull("Expected freeform answer text input after tapping Something else", inputNode)
        inputNode!!.config[SemanticsActions.SetText].action?.invoke(androidx.compose.ui.text.AnnotatedString("Canary track"))
        settleCompose()

        val sendNode = collectSemantics(controller)
            .firstOrNull { it.textOrDesc().contains("Send answer") && it.isClickable() }
        assertNotNull("Expected clickable 'Send answer' button for freeform answer", sendNode)
        sendNode!!.click()
        settleCompose()
        assertEquals("Canary track", submittedFreeform)
        disposeActivity(controller)
    }

    // -------------------------------------------------------------------------
    // Part A — S1-04: Voice Dictation & Empty-Draft LiveVoiceV2 Trigger
    // -------------------------------------------------------------------------

    @Test
    fun s1_04_composerWiresVoiceDictationAndEmptyDraftLiveVoiceTrigger() {
        assertTrue(GoatBotVoiceSupport.TRANSCRIBER_AVAILABLE_ANDROID)
        val fakeTranscriber = object : VoiceTranscriber {
            override suspend fun requestPermission(): VoicePermission = VoicePermission(granted = true, canAskAgain = true)
            override suspend fun prepare(locale: String) = Unit
            override suspend fun record(forDurationSeconds: Int) = Unit
            override suspend fun stop(): String = "/tmp/fake.wav"
            override suspend fun transcribe(uri: String, locale: String): String = "dictated"
            override fun release(uri: String?) = Unit
        }
        val snap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            environmentId = "env-studio",
            activeThreadId = "thr-bot",
            entries = emptyList(),
            routines = emptyList(),
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial = snap, clock = { 1_000L }))
        vm.load()
        ShadowLooper.idleMainLooper()

        var liveVoiceStarted = false
        val controller = renderCompose {
            val state = vm.uiState.value
            GoatBotComposerBar(
                state = state,
                botName = "GOAT Bot",
                viewModel = vm,
                voiceTranscriber = fakeTranscriber,
                onStartLiveVoice = { liveVoiceStarted = true },
            )
        }
        val emptyNodes = collectSemantics(controller)
        assertTrue(
            "Expected dictation mic ('Start dictation') when transcriber is attached",
            emptyNodes.any { it.textOrDesc().contains("Start dictation") },
        )
        val liveNode = emptyNodes.firstOrNull { it.textOrDesc().contains("Start live voice") && it.isClickable() }
        assertNotNull("Expected empty-draft LiveVoiceV2 trigger in composer", liveNode)
        liveNode!!.click()
        settleCompose()
        assertTrue(liveVoiceStarted)
        disposeActivity(controller)
    }

    // -------------------------------------------------------------------------
    // Addendum F1: Bot Chat Collapsible Steps Mark (GoatBotStepsMark / Above)
    // -------------------------------------------------------------------------

    @Test
    fun f1_stepsMarkPlacementAndBoundedOpenStateMatchRnParity() {
        val entries = listOf(
            GoatBotEntry.User("u1", "Run tests", 1_000L, GoatBotDelivery.READ),
            GoatBotEntry.WorkLog("w1", 1_500L, "Read build.gradle.kts", isRunning = false, isFailed = false),
            GoatBotEntry.WorkLog("w2", 1_800L, "Run ./gradlew test", isRunning = false, isFailed = true),
            GoatBotEntry.Bot("b1", "Tests failed on line 42", 2_000L),
            GoatBotEntry.WorkLog("w3", 2_500L, "Retrying task", isRunning = true, isFailed = false),
        )
        val placement = computeGoatBotActivityPlacement(
            entries = entries,
            activeRunRunning = true,
            earlierBeforeEntryIds = setOf("b1"),
        )
        val beforeB1 = placement.beforeRow["b1"] as? GoatBotActivityMark.Steps
        assertNotNull("Expected collapsible steps mark above bot reply b1", beforeB1)
        assertEquals(2, beforeB1!!.line.steps.size)
        assertEquals(1, beforeB1.line.failedCount)
        assertTrue(beforeB1.line.earlier)

        val trailing = placement.trailing as? GoatBotActivityMark.Steps
        assertNotNull("Expected trailing live steps mark at bottom", trailing)
        assertTrue(trailing!!.line.live)
        assertEquals(1, trailing.line.steps.size)

        // Bounded open state: max 50 keys per conversation x 5 conversations.
        val openState = GoatBotStepsOpenState()
        for (conv in 1..6) {
            val convKey = "conv-$conv"
            for (k in 1..55) {
                openState.toggle(convKey, "step-$k")
            }
            assertTrue(openState.openCount(convKey) <= GoatBotStepsOpenState.MAX_OPEN_KEYS)
        }
        assertEquals(GoatBotStepsOpenState.MAX_CONVERSATIONS, openState.conversationCount())
        assertFalse(openState.isOpen("conv-1", "step-55"))

        // Compose render: collapsed by default, tap expands step labels + earlier note + elsewhere host.
        val line = GoatBotActivityLine(
            key = "activity:w1",
            summary = "2 steps, plus earlier work",
            failedCount = 1,
            live = false,
            steps = listOf(
                GoatBotActivityStep("w1", null, 1_500L, "Read build.gradle.kts", GoatBotActivityStepState.DONE),
                GoatBotActivityStep("w2", null, 1_800L, "Run ./gradlew test", GoatBotActivityStepState.FAILED),
            ),
            earlier = true,
        )
        val uiState = GoatBotStepsOpenState()
        val controller = renderCompose {
            Column {
                GoatBotStepsAbove(
                    mark = GoatBotActivityMark.Steps(line),
                    conversationKey = "conv-ui",
                    openState = uiState,
                )
                GoatBotStepsAbove(
                    mark = GoatBotActivityMark.Elsewhere("mac-studio"),
                    conversationKey = "conv-ui",
                    openState = uiState,
                )
            }
        }
        val collapsedNodes = collectSemantics(controller)
        assertTrue(collapsedNodes.any { it.textOrDesc().contains("2 steps") })
        assertTrue(collapsedNodes.any { it.textOrDesc().contains("Steps ran on mac-studio") })
        assertFalse(collapsedNodes.any { it.textOrDesc().contains("Read build.gradle.kts") })

        val toggle = collapsedNodes.first { it.textOrDesc().contains("2 steps") && it.isClickable() }
        toggle.click()
        settleCompose()

        val expandedNodes = collectSemantics(controller)
        assertTrue(expandedNodes.any { it.textOrDesc().contains("Read build.gradle.kts") })
        assertTrue(expandedNodes.any { it.textOrDesc().contains("failed") })
        assertTrue(expandedNodes.any { it.textOrDesc().contains("Earlier work, not listed") })
        disposeActivity(controller)
    }

    // -------------------------------------------------------------------------
    // Addendum F2: Bot Task Card Long-Summary Fold
    // -------------------------------------------------------------------------

    @Test
    fun f2_taskCardLongSummaryFoldsToFourLinesWithShowMoreShowLess() {
        val shortSummary = "Quick fix applied."
        val longSummary = "A".repeat(165)
        val fiveLines = "L1\nL2\nL3\nL4\nL5"

        assertFalse(isLongTaskSummary(shortSummary))
        assertTrue(isLongTaskSummary(longSummary))
        assertTrue(isLongTaskSummary(fiveLines))

        val controller = renderCompose {
            Column {
                GoatBotTaskSummaryFold(workKey = "task-short", summary = shortSummary)
                GoatBotTaskSummaryFold(workKey = "task-long", summary = longSummary)
            }
        }
        val collapsed = collectSemantics(controller)
        val showMore = collapsed.firstOrNull { it.textOrDesc() == "Show more" && it.isClickable() }
        assertNotNull("Expected 'Show more' toggle on long task summary", showMore)
        showMore!!.click()
        settleCompose()

        val expanded = collectSemantics(controller)
        val showLess = expanded.firstOrNull { it.textOrDesc() == "Show less" && it.isClickable() }
        assertNotNull("Expected 'Show less' toggle after expanding long summary", showLess)
        showLess!!.click()
        settleCompose()
        assertTrue(collectSemantics(controller).any { it.textOrDesc() == "Show more" })
        disposeActivity(controller)
    }

    // -------------------------------------------------------------------------
    // Addendum F3: Bot Home Work — Finished, Per-Task Show/Hide Work, Snoozed, Activity Disclosure
    // -------------------------------------------------------------------------

    @Test
    fun f3_botHomeWorkSupportsFinishedFoldShowWorkToggleSnoozedSectionAndActivityDisclosure() {
        val tasks = listOf(
            GoatBotWorkTask(
                taskId = "t-run",
                title = "Refactor parser",
                section = GoatBotWorkSection.RUNNING,
                statusLabel = "Running",
                summary = "X".repeat(180),
                threads = listOf(GoatBotWorkThreadRef("env-1", "thr-child-1", "Parser child thread")),
                activityPreview = listOf(
                    GoatBotPeekActivityItem.WorkFold(
                        key = "f1",
                        isRunning = false,
                        completedSteps = listOf(GoatBotPeekStep("s1", GoatBotPeekStepKind.READ, "Read Parser.kt")),
                    ),
                ),
            ),
            GoatBotWorkTask("t-fin-1", "Done 1", GoatBotWorkSection.FINISHED, "Done", done = true),
            GoatBotWorkTask("t-fin-2", "Done 2", GoatBotWorkSection.FINISHED, "Done", done = true),
            GoatBotWorkTask("t-fin-3", "Done 3", GoatBotWorkSection.FINISHED, "Done", done = true),
            GoatBotWorkTask("t-snz-1", "Snoozed deploy", GoatBotWorkSection.FINISHED, "Snoozed", snoozed = true),
        )
        val snap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            environmentId = "env-1",
            entries = emptyList(),
            routines = emptyList(),
            workTasks = tasks,
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial = snap, clock = { 1_000L }))
        vm.load()
        ShadowLooper.idleMainLooper()

        val controller = renderCompose {
            val state by vm.uiState.collectAsStateWithLifecycle()
            Column {
                GoatBotHomeWorkSection(
                    state = state,
                    botName = "GOAT Bot",
                    viewModel = vm,
                    onCloseToChat = {},
                    canOpenThread = { _, _ -> true },
                    onOpenThread = { _, _ -> },
                )
                GoatBotTaskActivityDisclosure(
                    entries = listOf("Started worker on Mac Studio", "Completed 3 checks"),
                )
            }
        }
        val initialNodes = collectSemantics(controller)
        // Finished rows collapsed to 2 (Done 3 hidden behind Show more).
        assertTrue(initialNodes.any { it.textOrDesc().contains("Done 1") })
        assertTrue(initialNodes.any { it.textOrDesc().contains("Done 2") })
        assertFalse(initialNodes.any { it.textOrDesc().contains("Done 3") })
        // Snoozed section starts collapsed.
        assertTrue(initialNodes.any { it.textOrDesc().contains("Snoozed") })
        assertFalse(initialNodes.any { it.textOrDesc().contains("Snoozed deploy") })
        // Per-task child work starts collapsed behind "Show work".
        assertFalse(initialNodes.any { it.textOrDesc().contains("Parser child thread") })
        val showWorkBtn = initialNodes.firstOrNull { it.textOrDesc().contains("Show work") && it.isClickable() }
        assertNotNull("Expected per-task 'Show work' toggle", showWorkBtn)
        showWorkBtn!!.click()
        settleCompose()
        assertTrue(collectSemantics(controller).any { it.textOrDesc().contains("Parser child thread") })

        // Expand Snoozed section.
        val snoozedToggle = collectSemantics(controller)
            .firstOrNull { it.textOrDesc().contains("Snoozed") && it.isClickable() }
        assertNotNull("Expected collapsible 'Snoozed' section header", snoozedToggle)
        snoozedToggle!!.click()
        settleCompose()
        assertTrue(collectSemantics(controller).any { it.textOrDesc().contains("Snoozed deploy") })

        // Expand Activity disclosure.
        assertFalse(collectSemantics(controller).any { it.textOrDesc().contains("Started worker on Mac Studio") })
        val activityToggle = collectSemantics(controller)
            .firstOrNull { it.textOrDesc() == "Activity" && it.isClickable() }
        assertNotNull("Expected collapsible 'Activity' disclosure", activityToggle)
        activityToggle!!.click()
        settleCompose()
        assertTrue(collectSemantics(controller).any { it.textOrDesc().contains("Started worker on Mac Studio") })
        disposeActivity(controller)
    }

    // -------------------------------------------------------------------------
    // Addendum F4: Bots Roster Hidden Bots Fold
    // -------------------------------------------------------------------------

    @Test
    fun f4_botsRosterHiddenBotsFoldIsCollapsedByDefaultAndExpandsOnTap() {
        val entries = listOf(
            BotRosterEntry(id = "goat", name = "GOAT Bot", isMain = true),
            BotRosterEntry(id = "b-visible", name = "Reviewer"),
            BotRosterEntry(id = "b-hidden-1", name = "Archive Bot", hidden = true),
            BotRosterEntry(id = "b-hidden-2", name = "Silent Helper", hidden = true),
        )
        val sections = rosterSections(entries, customPinnedIds = null, showAll = false)
        assertEquals(2, sections.hidden.size)
        assertFalse(sections.pinned.any { it.hidden })
        assertFalse(sections.unpinned.any { it.hidden })

        var hiddenOpen = false
        val controller = renderCompose {
            BotsRosterContent(
                sections = sections,
                computer = "Mac Studio",
                nowMs = 1_000L,
                showAll = false,
                hiddenOpen = hiddenOpen,
                onToggleHidden = { hiddenOpen = !hiddenOpen },
                onOpen = {},
                onPin = {},
                onUnpin = {},
                onToggleShowAll = {},
            )
        }
        val initialNodes = collectSemantics(controller)
        assertTrue(initialNodes.any { it.textOrDesc().contains("Hidden bots (2)") })
        assertFalse(initialNodes.any { it.textOrDesc().contains("Archive Bot") })

        val hiddenToggle = initialNodes.first { it.textOrDesc().contains("Hidden bots (2)") && it.isClickable() }
        hiddenToggle.click()
        assertTrue(hiddenOpen)
        disposeActivity(controller)
    }

    // -------------------------------------------------------------------------
    // Part B — PR #6838: launch_pages/2 & Lazy 25-Row Child Paging + Real Unsent Count
    // -------------------------------------------------------------------------

    @Test
    fun b1_pr6838_launchPages2UnsentCountsAndLazy25RowChildPaging() = runTest(testDispatcher) {
        assertEquals(25, THREAD_LIST_V2_LAUNCH_PAGE)

        val pages = launchPagesByRowKey(
            listOf(
                LaunchPageSourceSnapshot(
                    environmentId = "env-1",
                    crossMachineLaunchSupported = true,
                    launches = listOf(
                        LaunchPageSnapshot(
                            parentThreadId = "parent-1",
                            remaining = 12,
                            totalCount = 40,
                            before = "cursor-1",
                        ),
                    ),
                ),
            ),
        )
        assertEquals(12, pages.unsent["env-1:parent-1"])
        assertEquals(40, pages.totals["env-1:parent-1"])
        assertEquals(true, pages.crossMachine["env-1:parent-1"])

        // Avoids double-counting SQLite/loaded rows against launch_pages/2 hostTotal.
        val resolved = resolveLauncherChildCounts(
            loadedCount = 25,
            sqliteTotal = 30,
            unsent = 12,
            hostTotal = 40,
            hostCrossMachine = true,
            unfoldedCount = 2,
        )
        assertEquals(30, resolved.localTotal)
        assertEquals(8, resolved.hostUnsent) // min(12, (40 - 2) - 30) = 8
        assertEquals(38, resolved.totalCount)
        assertTrue(opensWithLaunchRead(loaded = 10, sqliteTotal = 12))
        assertFalse(opensWithLaunchRead(loaded = 25, sqliteTotal = 25))

        // Lazy 25-row child slicing in ThreadsViewModel + real unsentDraftCount.
        val parent = ThreadSummary("parent-1", "Orchestrator", "goat", "Mac Studio", "1m", environmentId = "env-1", updatedEpochMs = 10_000L)
        val children = (1..30).map { i ->
            ThreadSummary("child-$i", "Child $i", "goat", "Mac Studio", "1m", environmentId = "env-1", updatedEpochMs = 10_000L - i)
        }
        val meta = buildMap {
            put("parent-1", ThreadListItemMetadata("parent-1", "env-1"))
            children.forEach { c ->
                put(c.id, ThreadListItemMetadata(c.id, "env-1", launchedByThreadId = "parent-1"))
            }
        }
        val drafts = listOf(
            PendingThreadDraft("d1", "Draft 1", "env-1", projectName = "goat"),
            PendingThreadDraft("d2", "Draft 2", "env-1", projectName = "goat"),
        )
        val fakeClient = PreviewGoatCoreClient()
        val filterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore())
        filterStore.toggleLaunchGroup("env-1:parent-1", expanded = false) // sets expanded = true
        val vm = ThreadsViewModel(
            coreClient = fakeClient,
            scope = backgroundScope,
            fleetSelectionStore = FleetSelectionStore(InMemoryFleetKeyValueStore()),
            filterStore = filterStore,
            computeDispatcher = testDispatcher,
            searchDebounceMs = 0L,
        )
        // Verify real unsent draft count calculation in partition / projection.
        val part = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(parent) + children,
                metadataByThreadId = meta,
                pendingDrafts = drafts,
                launchGroupsExpanded = mapOf("env-1:parent-1" to true),
            ),
        )
        val visibleChildren = part.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().filter { it.depth == 1 }
        assertEquals(25, visibleChildren.size)
        val moreRow = part.entries.filterIsInstance<ThreadListV2Entry.LaunchMoreRow>().single()
        assertEquals(5, moreRow.hidden)
        assertEquals(2, part.entries.filterIsInstance<ThreadListV2Entry.PendingRow>().size)

        // Advancing showMoreLaunchChildren increases limit by 25.
        vm.showMoreLaunchChildren("env-1:parent-1")
        val nextLimit = vm.launchGroupLimitForTest("env-1:parent-1")
        assertEquals(50, nextLimit)
    }

    // -------------------------------------------------------------------------
    // Part B — PR #6936: Unified Bare-Repo & repositoryIdentity Grouping
    // -------------------------------------------------------------------------

    @Test
    fun b2_pr6936_unifiesBareReposAndWorktreesUnderCanonicalRepositoryIdentity() {
        assertEquals("goat", stripManagedBareRepoSuffix("goat--daba010135ed.git"))
        assertEquals("goat", stripManagedBareRepoSuffix("goat--daba010135ed"))
        assertEquals(
            "goat",
            canonicalRepositoryIdentity(
                workspaceRoot = "/Users/jun/.goat2/worktrees/goat--daba010135ed/goat-ae728596-ce65596bb7d54134",
                projectName = "goat-ae728596-ce65596bb7d54134",
            ),
        )
        assertEquals(
            "goat",
            canonicalRepositoryIdentity(
                workspaceRoot = "/Users/jun/Developer/goat",
                projectName = "goat",
            ),
        )

        val hosts = listOf(
            HostConnectionSummary("env-1", "Mac Studio", ConnectionRouteKind.DIRECT_LAN, "lan://1", isActive = true, isOnline = true),
            HostConnectionSummary("env-2", "MacBook Pro", ConnectionRouteKind.PEN_RELAY, "relay://2", isActive = false, isOnline = true),
        )
        val projects = listOf(
            PaletteProject("env-1", "p1", "goat", "/Users/jun/Developer/goat"),
            PaletteProject("env-1", "p2", "goat--daba010135ed.git", "/Users/jun/.goat2/repos/goat--daba010135ed.git"),
            PaletteProject("env-2", "p3", "goat-ae728596-ce65596bb7d54134", "/Users/jun/.goat2/worktrees/goat--daba010135ed/goat-ae728596-ce65596bb7d54134"),
        )
        val worktreeThread = ThreadSummary(
            id = "t-wt",
            title = "Worktree lane",
            projectName = "goat-ae728596-ce65596bb7d54134",
            environmentName = "MacBook Pro",
            updatedRelativeLabel = "1m",
            environmentId = "env-2",
            workspaceRoot = "/Users/jun/.goat2/worktrees/goat--daba010135ed/goat-ae728596-ce65596bb7d54134",
            updatedEpochMs = 5_000L,
        )
        val mainThread = ThreadSummary(
            id = "t-main",
            title = "Main checkout",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "2m",
            environmentId = "env-1",
            workspaceRoot = "/Users/jun/Developer/goat",
            updatedEpochMs = 4_000L,
        )
        val options = buildThreadProjectOptions(projects, listOf(worktreeThread, mainThread), hosts, selectedMachineId = null)
        assertEquals("Expected one unified 'goat' project option across bare repo and worktrees", 1, options.size)
        assertEquals("goat", options.single().key)
        assertEquals("goat", options.single().label)
        assertTrue(threadMatchesProject(worktreeThread, "goat"))
        assertTrue(threadMatchesProject(mainThread, "goat"))
    }

    // -------------------------------------------------------------------------
    // Part B — PR #6404: OPT-19 Saved-Group 25-Cap + Visible-Only Ticks
    // -------------------------------------------------------------------------

    @Test
    fun b3_pr6404_savedGroup25CapZeroLoadedMoreRowAndVisibleOnlyTicks() = runTest(testDispatcher) {
        // Saved expanded group with 0 loaded children but 8 unsent host children still emits LaunchGroup + LaunchMore.
        val parent = ThreadSummary(
            id = "p-zero",
            title = "Launcher",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "1m",
            environmentId = "env-1",
            childrenTotal = 8,
            updatedEpochMs = 10_000L,
        )
        val meta = mapOf("p-zero" to ThreadListItemMetadata("p-zero", "env-1", launchUnsentCount = 8))
        val zeroLoaded = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(parent),
                metadataByThreadId = meta,
                launchGroupsExpanded = mapOf("env-1:p-zero" to true),
            ),
        )
        assertEquals(1, zeroLoaded.entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().size)
        val more = zeroLoaded.entries.filterIsInstance<ThreadListV2Entry.LaunchMoreRow>().single()
        assertEquals(8, more.hidden)

        // Collapsing a launch group resets bumped limit back to 25 (saved-group 25-cap).
        val vm = ThreadsViewModel(
            coreClient = PreviewGoatCoreClient(),
            scope = backgroundScope,
            fleetSelectionStore = FleetSelectionStore(InMemoryFleetKeyValueStore()),
            filterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()),
            computeDispatcher = testDispatcher,
            searchDebounceMs = 0L,
        )
        vm.showMoreLaunchChildren("env-1:p-zero")
        assertEquals(50, vm.launchGroupLimitForTest("env-1:p-zero"))
        vm.toggleLaunchGroup("env-1:p-zero", expanded = true) // collapsing
        assertEquals(25, vm.launchGroupLimitForTest("env-1:p-zero"))

        // Visible-only ticks: offscreen running rows never trigger clock ticks.
        val runningVisible = ThreadSummary(
            id = "t-run-vis",
            title = "Visible running",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "now",
            environmentId = "env-1",
            isRunning = true,
            activeRunStartedAtMs = 10_000L,
            updatedEpochMs = 15_000L,
        )
        val runningOffscreen = ThreadSummary(
            id = "t-run-off",
            title = "Offscreen running",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "now",
            environmentId = "env-1",
            isRunning = true,
            activeRunStartedAtMs = 10_000L,
            updatedEpochMs = 14_000L,
        )
        val idleVisible = ThreadSummary(
            id = "t-idle-vis",
            title = "Visible idle",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "5m",
            environmentId = "env-1",
            isRunning = false,
            updatedEpochMs = 12_000L,
        )
        val part = buildThreadListV2Partition(
            ThreadListV2Input(threads = listOf(runningVisible, runningOffscreen, idleVisible)),
        )
        val visKey = "v2-thread:env-1:t-run-vis"
        val idleKey = "v2-thread:env-1:t-idle-vis"
        // Only idle row visible -> no ticking keys and clock does not run.
        val offscreenTickKeys = resolveVisibleActiveTickKeys(setOf(idleKey), part.entries)
        assertTrue(offscreenTickKeys.isEmpty())
        assertFalse(shouldRunVisibleTickClock(offscreenTickKeys, isScrollInProgress = false))

        // Running row visible -> only that visible row ticks; scrolling pauses ticks.
        val activeTickKeys = resolveVisibleActiveTickKeys(setOf(visKey, idleKey), part.entries)
        assertEquals(setOf(visKey), activeTickKeys)
        assertTrue(shouldRunVisibleTickClock(activeTickKeys, isScrollInProgress = false))
        assertFalse(shouldRunVisibleTickClock(activeTickKeys, isScrollInProgress = true))
        assertEquals("1m 5s", formatVisibleElapsedDuration(startedAtMs = 10_000L, nowMs = 75_000L))
    }

    // -------------------------------------------------------------------------
    // Robolectric Compose Semantics Helpers
    // -------------------------------------------------------------------------

    private fun settleCompose(frames: Int = 6) {
        Snapshot.sendApplyNotifications()
        repeat(frames) { ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS) }
    }

    private fun disposeActivity(controller: org.robolectric.android.controller.ActivityController<ComponentActivity>) {
        controller.pause().stop().destroy()
        ShadowLooper.idleMainLooper()
    }

    private fun renderCompose(content: @androidx.compose.runtime.Composable () -> Unit): org.robolectric.android.controller.ActivityController<ComponentActivity> {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme {
                content()
            }
        }
        settleCompose()
        return controller
    }

    private fun collectSemantics(controller: org.robolectric.android.controller.ActivityController<ComponentActivity>): List<SemanticsNode> {
        val decor = controller.get().window.decorView
        val roots = ArrayList<ViewRootForTest>()
        fun walk(v: View) {
            if (v is ViewRootForTest) roots.add(v)
            if (v is ViewGroup) {
                for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
        }
        walk(decor)
        return roots.flatMap {
            it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) +
                it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
        }
    }

    private fun SemanticsNode.textOrDesc(): String {
        val text = config.getOrNull(SemanticsProperties.Text)?.joinToString(" ") { it.text }.orEmpty()
        val desc = config.getOrNull(SemanticsProperties.ContentDescription)?.joinToString(" ").orEmpty()
        return listOf(text, desc).filter { it.isNotBlank() }.joinToString(" ")
    }

    private fun SemanticsNode.isClickable(): Boolean = config.getOrNull(SemanticsActions.OnClick) != null

    private fun SemanticsNode.click() {
        config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
    }
}
