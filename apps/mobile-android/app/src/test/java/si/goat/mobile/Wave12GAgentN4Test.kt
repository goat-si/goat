package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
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
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.ForceStopOutcome
import si.goat.mobile.core.ForceStopResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.ThreadAgentAwarenessSnapshot
import si.goat.mobile.core.Wave12GAgentCoreCalls
import si.goat.mobile.features.agentawareness.AgentAwarenessViewModel
import si.goat.mobile.features.agentawareness.BackgroundStatusIcon
import si.goat.mobile.features.agentawareness.BackgroundTask
import si.goat.mobile.features.agentawareness.ChildThreadInputNotice
import si.goat.mobile.features.agentawareness.ComposerTriggerMenu
import si.goat.mobile.features.agentawareness.ComposerTriggerMenuLogic
import si.goat.mobile.features.agentawareness.ConnectionPhase
import si.goat.mobile.features.agentawareness.CoreAgentAwarenessRepository
import si.goat.mobile.features.agentawareness.FloatingWorkingStatus
import si.goat.mobile.features.agentawareness.FloatingWorkingStatusProducer
import si.goat.mobile.features.agentawareness.MentionKind
import si.goat.mobile.features.agentawareness.MentionQuery
import si.goat.mobile.features.agentawareness.ProviderGoalSnapshot
import si.goat.mobile.features.agentawareness.ProviderGoalStatus
import si.goat.mobile.features.agentawareness.ProviderSlashCommand
import si.goat.mobile.features.agentawareness.RunStartHold
import si.goat.mobile.features.agentawareness.RunStopState
import si.goat.mobile.features.agentawareness.SlashCommandContext
import si.goat.mobile.features.agentawareness.SubagentEntry
import si.goat.mobile.features.agentawareness.SubagentFloatingCapsule
import si.goat.mobile.features.agentawareness.SubagentOrigin
import si.goat.mobile.features.agentawareness.SubagentStatus
import si.goat.mobile.features.agentawareness.SubagentStopKind
import si.goat.mobile.features.agentawareness.ThreadAgentsPresentation
import si.goat.mobile.features.agentawareness.ThreadAgentsSheet
import si.goat.mobile.features.agentawareness.ThreadBackgroundWorkSheet
import si.goat.mobile.features.agentawareness.TriggerCandidate
import si.goat.mobile.features.agentawareness.TriggerMenuRow
import si.goat.mobile.features.agentawareness.TriggerMenuSection
import si.goat.mobile.features.agentawareness.TurnRun
import si.goat.mobile.features.agentawareness.registerAgentAwarenessDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRoutePresentation
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.presentation
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * Pure JVM logic tests for Wave 12G agentawareness N4 rows:
 * N4-04 (all 10 FloatingWorkingStatus kinds + icons), U7-27 (registry + stop targets),
 * N4-06 (slash skills section + filters), N4-07 (forceStop structured outcome alerts).
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GAgentN4Test {
    @Before
    fun setup() = Dispatchers.setMain(UnconfinedTestDispatcher())

    @After
    fun teardown() = Dispatchers.resetMain()

    /** U7-27: ThreadAgents and ThreadBackgroundWork register with RN formSheet presentations. */
    @Test
    fun u727_registersThreadAgentsAndBackgroundWorkDestinations() {
        val core: GoatCoreClient = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply {
            registerAgentAwarenessDestinations(core)
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})

        assertTrue(navigator.canOpen(GoatRouteName.ThreadAgents))
        assertTrue(navigator.canOpen(GoatRouteName.ThreadBackgroundWork))
        assertEquals(GoatRoutePresentation.rnFormSheet(0.5f, 0.9f), GoatRouteName.ThreadAgents.presentation)
        assertEquals(GoatRoutePresentation.rnFormSheet(0.5f, 0.9f), GoatRouteName.ThreadBackgroundWork.presentation)
    }

    /** N4-04: All 10 FloatingWorkingStatus kinds and background icon selection match RN truth. */
    @Test
    fun n404_allTenFloatingWorkingStatusKindsAndBackgroundIcons() {
        val working = FloatingWorkingStatusProducer.resolve(
            ThreadAgentAwarenessSnapshot(
                threadId = "t1",
                runs = listOf(TurnRun("r1", 1, startedAtMs = 1_000L, active = true)),
            ),
            nowMs = 13_000L,
            stopping = false,
        )
        assertTrue(working is FloatingWorkingStatus.Working)

        val compacting = FloatingWorkingStatusProducer.resolve(
            ThreadAgentAwarenessSnapshot(threadId = "t1", compacting = true),
            nowMs = 0L,
            stopping = false,
        )
        assertEquals(FloatingWorkingStatus.Compacting, compacting)

        val childInput = FloatingWorkingStatusProducer.resolve(
            ThreadAgentAwarenessSnapshot(
                threadId = "t1",
                childInputs = listOf(
                    ChildThreadInputNotice("c1", "Reviewer", hasPendingApprovals = true),
                    ChildThreadInputNotice("c2", "Tester", hasPendingApprovals = false),
                ),
            ),
            nowMs = 0L,
            stopping = false,
        ) as FloatingWorkingStatus.ChildInput
        assertEquals("2 subagents need you", childInput.label)
        assertEquals("Open approval from Reviewer", childInput.accessibilityLabel)

        val prWatchBg = FloatingWorkingStatusProducer.backgroundFloatingStatus(
            tasks = listOf(BackgroundTask("pull-request-watch:github/goat-si/goat#42", "Watching pull request #42", "monitor", null, waiting = true)),
            waiting = true,
            canOperate = true,
            stopping = false,
        )!!
        assertEquals(BackgroundStatusIcon.EYE, prWatchBg.icon)
        assertEquals("Waiting · PR #42", prWatchBg.label)

        val waitingBg = FloatingWorkingStatusProducer.backgroundFloatingStatus(
            tasks = listOf(BackgroundTask("t-sub", "Code reviewer", "subagent", "child-1", waiting = true)),
            waiting = true,
            canOperate = true,
            stopping = false,
        )!!
        assertEquals(BackgroundStatusIcon.HOURGLASS, waitingBg.icon)

        val runningCmdBg = FloatingWorkingStatusProducer.backgroundFloatingStatus(
            tasks = listOf(BackgroundTask("t-cmd", "cargo test", "command", null, waiting = false)),
            waiting = false,
            canOperate = true,
            stopping = false,
        )!!
        assertEquals(BackgroundStatusIcon.TERMINAL, runningCmdBg.icon)

        val stop = FloatingWorkingStatusProducer.resolve(
            ThreadAgentAwarenessSnapshot(
                threadId = "t1",
                runStop = RunStopState("r1", unresponsive = true, forceStopSupported = true),
            ),
            nowMs = 0L,
            stopping = false,
        ) as FloatingWorkingStatus.Stop
        assertEquals("Not responding to Stop", stop.label)
        assertTrue(stop.unresponsive)

        val goal = FloatingWorkingStatusProducer.goalFloatingStatus(
            ProviderGoalSnapshot(ProviderGoalStatus.ACTIVE, "Ship N4", tokensUsed = 12_500, tokenBudget = 50_000, checks = 2),
            working = true,
        )
        assertEquals("Pursuing goal · 13k / 50k tokens · 2 checks", goal.label)
        assertEquals("Pursuing goal · 13k / 50k tokens · 2 checks: Ship N4", goal.accessibilityLabel)

        val extension = FloatingWorkingStatusProducer.resolve(
            ThreadAgentAwarenessSnapshot(threadId = "t1", extensionStatuses = listOf("indexing", "4 files")),
            nowMs = 0L,
            stopping = false,
        ) as FloatingWorkingStatus.Extension
        assertEquals("Pi · indexing · 4 files", extension.label)
        assertEquals("indexing\n\n4 files", extension.fullText)
        assertNotNull(FloatingWorkingStatusProducer.piExtensionForControl(working, FloatingWorkingStatusProducer.piExtensionStatus(listOf("ok"))))
        assertNull(FloatingWorkingStatusProducer.piExtensionForControl(stop, FloatingWorkingStatusProducer.piExtensionStatus(listOf("ok"))))

        val preparing = FloatingWorkingStatusProducer.resolve(
            ThreadAgentAwarenessSnapshot(threadId = "t1", preparingLabel = "Starting…"),
            nowMs = 0L,
            stopping = false,
        ) as FloatingWorkingStatus.Preparing
        assertEquals("Starting…", preparing.label)

        val held = FloatingWorkingStatusProducer.resolve(
            ThreadAgentAwarenessSnapshot(
                threadId = "t1",
                startHold = RunStartHold("r2", "unowned_turn", "native-1", "Waiting for Codex", "Another turn is active."),
                canStopHeldTurn = true,
            ),
            nowMs = 0L,
            stopping = false,
        ) as FloatingWorkingStatus.Held
        assertTrue(held.canStopHeldTurn)
        assertEquals("Waiting for Codex. Another turn is active.", held.accessibilityLabel)

        val connection = FloatingWorkingStatusProducer.resolve(
            ThreadAgentAwarenessSnapshot(threadId = "t1", connectionState = ConnectionPhase.OFFLINE),
            nowMs = 0L,
            stopping = false,
        ) as FloatingWorkingStatus.Connection
        assertEquals("You are offline", connection.label)
    }

    @Test
    fun u727_subagentStopTargetResolutionMatchesRn() {
        val workflow = SubagentEntry(
            id = "wf-1", label = "Audit", runId = "r1", status = SubagentStatus.RUNNING,
            startedAtMs = 1L, updatedAtMs = 2L, workflow = "Audit",
            origin = SubagentOrigin.PROVIDER_NATIVE, driver = "claudeAgent", nativeTaskId = "nt-1",
        )
        assertEquals(SubagentStopKind.WORKFLOW, ThreadAgentsPresentation.resolveStopTarget(workflow, "thread-1", true)?.kind)
        assertNull(ThreadAgentsPresentation.resolveStopTarget(workflow, "thread-1", false))
        assertNull(ThreadAgentsPresentation.resolveStopTarget(workflow.copy(status = SubagentStatus.COMPLETED), "thread-1", true))
    }

    /** N4-06: slash skills appear in a separate Skills section with /skill: label and prefix expansion. */
    @Test
    fun n406_slashSkillsSeparateSectionWithPrefixHandlingAndExpansion() {
        val skills = listOf(
            TriggerCandidate("skill:cxc-dev", MentionKind.SKILL, "cxc-dev", "Implementation loop", "\$cxc-dev"),
            TriggerCandidate("skill:review", MentionKind.SKILL, "review", "Review changes", "\$review"),
        )
        val ctx = SlashCommandContext(atMessageStart = true)

        val all = ComposerTriggerMenuLogic.slashCommands("", ctx, skills)
        assertEquals(listOf("Commands", "Skills"), all.map { it.label })
        assertEquals(listOf("/skill:cxc-dev", "/skill:review"), all[1].rows.map { it.title })

        val prefixed = ComposerTriggerMenuLogic.slashCommands("skill:cxc", ctx, skills)
        assertEquals(listOf("Skills"), prefixed.map { it.label })
        assertEquals(listOf("/skill:cxc-dev"), prefixed.single().rows.map { it.title })

        val bareSkill = ComposerTriggerMenuLogic.slashCommands("skill", ctx, skills)
        assertEquals(listOf("/skill:cxc-dev", "/skill:review"), bareSkill.first { it.label == "Skills" }.rows.map { it.title })

        val expanded = ComposerTriggerMenuLogic.slashCommands("sk", ctx, skills)
        assertEquals(listOf("/skill:cxc-dev", "/skill:review"), expanded.first { it.label == "Skills" }.rows.map { it.title })
    }

    /** N4-06: compact, usage-limits, and Codex feedback provider commands are filtered per RN rules. */
    @Test
    fun n406_filtersCompactUsageLimitsAndCodexFeedbackProviderCommands() {
        val cmds = listOf(
            ProviderSlashCommand("compact", "Compact conversation"),
            ProviderSlashCommand("usage-limits", "Show usage limits"),
            ProviderSlashCommand("feedback", "Send feedback"),
            ProviderSlashCommand("review", "Review changes"),
        )
        val draftCtx = SlashCommandContext(
            atMessageStart = true,
            hasThread = false,
            hasCompactableConversation = false,
            offersUsageLimits = true,
            providerDriver = "codex",
            providerCommands = cmds,
        )
        val draftTitles = ComposerTriggerMenuLogic.slashCommands("", draftCtx).flatMap { it.rows }.map { it.title }
        assertFalse("/compact" in draftTitles)
        assertFalse("/usage-limits" in draftTitles)
        assertFalse("/feedback" in draftTitles)
        assertTrue("/review" in draftTitles)

        val activeCtx = draftCtx.copy(hasThread = true, hasCompactableConversation = true)
        val activeTitles = ComposerTriggerMenuLogic.slashCommands("", activeCtx).flatMap { it.rows }.map { it.title }
        assertTrue("/compact" in activeTitles)
        assertTrue("/usage-limits" in activeTitles)
        assertTrue("/feedback" in activeTitles)
    }

    /** N4-07: forceStop releasing and shared (0, 1, 2) outcomes present exact RN alerts. */
    @Test
    fun n407_forceStopReleasingAndSharedOutcomesPresentRnAlerts() {
        var nextResult = ForceStopResult(ForceStopOutcome.RELEASING)
        val core = object : Wave12GAgentCoreCalls {
            override suspend fun forceStopAgentRun(threadId: String, runId: String?) =
                CoreValueResult.Success(nextResult)
        }
        val vm = AgentAwarenessViewModel(CoreAgentAwarenessRepository(core, "thread-1"), "thread-1")
        vm.updateRoster(
            runs = emptyList(),
            subagents = emptyList(),
            background = emptyList(),
            runStop = RunStopState(runId = "run-1", unresponsive = true, forceStopSupported = true),
            parentBusy = true,
        )

        vm.requestForceStop("run-1")
        vm.confirmForceStop("run-1")
        assertEquals("Turn stopped; the agent is still shutting down", vm.uiState.value.stopAlert?.title)
        assertNull(vm.uiState.value.stopAlert?.message)

        nextResult = ForceStopResult(ForceStopOutcome.SHARED, sharedWithThreadIds = emptyList())
        vm.requestForceStop("run-1")
        vm.confirmForceStop("run-1")
        assertEquals("Turn stopped; the agent process kept running", vm.uiState.value.stopAlert?.title)
        assertEquals("Newer work is using it.", vm.uiState.value.stopAlert?.message)

        nextResult = ForceStopResult(ForceStopOutcome.SHARED, sharedWithThreadIds = listOf("t2"))
        vm.requestForceStop("run-1")
        vm.confirmForceStop("run-1")
        assertEquals("It is shared with 1 working thread. Stop that thread to free it.", vm.uiState.value.stopAlert?.message)

        nextResult = ForceStopResult(ForceStopOutcome.SHARED, sharedWithThreadIds = listOf("t2", "t3"))
        vm.requestForceStop("run-1")
        vm.confirmForceStop("run-1")
        assertEquals("It is shared with 2 working threads. Stop those to free it.", vm.uiState.value.stopAlert?.message)
    }
}

/**
 * Robolectric Compose UI tests for N4-04, U7-27, and U7-28.
 * Kept in a separate Robolectric class that never calls `Dispatchers.setMain(...)`.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave12GAgentN4UiTest {
    private lateinit var root: RootForTest

    @Before
    fun useAndroidMain() = Dispatchers.resetMain()

    private fun idle() {
        repeat(3) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200)) }
    }

    private fun allNodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> =
            listOf(node) + node.children.flatMap(::collect)
        fun findRoots(view: View?): List<RootForTest> {
            if (view == null) return emptyList()
            val found = if (view is RootForTest) listOf(view) else emptyList()
            val nested = if (view is ViewGroup) {
                (0 until view.childCount).flatMap { idx -> findRoots(view.getChildAt(idx)) }
            } else {
                emptyList()
            }
            return found + nested
        }
        val dialogRoots = ShadowDialog.getShownDialogs()
            .filter { it.isShowing }
            .flatMap { findRoots(it.window?.decorView) }
        return (listOf(root) + dialogRoots).distinct().flatMap { collect(it.semanticsOwner.rootSemanticsNode) }
    }

    private fun findByContentDescription(label: String): SemanticsNode? =
        allNodes().firstOrNull { label in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }

    private fun findByText(text: String): SemanticsNode? =
        allNodes().firstOrNull { node ->
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == text }
        }

    private fun clickNode(node: SemanticsNode) {
        requireNotNull(node.config.getOrNull(SemanticsActions.OnClick)?.action).invoke()
        idle()
    }

    private fun mounted(content: @Composable () -> Unit, verify: () -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme { content() }
            }
            idle()
            verify()
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }

    /** N4-04: Background status opens ThreadBackgroundWork, agents opens ThreadAgents, queue gated on canOpen(ThreadQueue), scroll-to-end works. */
    @Test
    fun n404_capsuleRoutesAndGatingMatchRn() {
        val core = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply {
            registerAgentAwarenessDestinations(core)
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val ref = GoatThreadRef("env-1", "thread-1")
        val vm = AgentAwarenessViewModel(CoreAgentAwarenessRepository(core, ref.threadId), ref.threadId)
        vm.applySnapshot(
            ThreadAgentAwarenessSnapshot(
                threadId = ref.threadId,
                runs = listOf(TurnRun("r1", 1, 1_000L, active = false)),
                subagents = listOf(SubagentEntry("s1", "Reviewer", "r1", SubagentStatus.RUNNING, 1_000L, 2_000L, childThreadId = "c1")),
                backgroundTasks = listOf(
                    BackgroundTask("pull-request-watch:github/goat-si/goat#42", "Watching pull request #42", "monitor", null, waiting = true),
                ),
                queuedCount = 2,
                devicePreviewCount = 1,
                browserTabCount = 2,
                extensionStatuses = listOf("sync"),
            ),
        )
        var scrolledToEnd = false
        mounted({
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                SubagentFloatingCapsule(
                    viewModel = vm,
                    threadRef = ref,
                    showScrollToEnd = true,
                    onScrollToEnd = { scrolledToEnd = true },
                )
            }
        }) {
            assertNull("Queue must be hidden when ThreadQueue is unregistered", findByContentDescription("Open queue, 2 messages"))
            assertNull("Device preview must be hidden when unregistered", findByContentDescription("View device"))
            assertNull("Browser preview must be hidden when unregistered", findByContentDescription("View 2 browser tabs"))

            assertNotNull(findByContentDescription("Pi · sync"))
            clickNode(requireNotNull(findByContentDescription("Scroll to end")))
            assertTrue(scrolledToEnd)

            val bgButton = allNodes().firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Button &&
                    node.config.getOrNull(SemanticsActions.OnClick) != null &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription)
                        .orEmpty()
                        .any { it.contains("Watching pull request #42") }
            }
            assertNotNull("Background status must be clickable when ThreadBackgroundWork is registered", bgButton)
            clickNode(bgButton!!)
            assertEquals(GoatRoute.ThreadBackgroundWork(ref), navigator.topRoute)

            clickNode(requireNotNull(findByContentDescription("1 of 1 agent working")))
            assertEquals(GoatRoute.ThreadAgents(ref), navigator.topRoute)
        }

        registry.register(GoatRouteName.ThreadQueue) {}
        mounted({
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                SubagentFloatingCapsule(viewModel = vm, threadRef = ref)
            }
        }) {
            assertNotNull(findByText("2 queued"))
            clickNode(requireNotNull(findByContentDescription("Open queue, 2 messages")))
            assertEquals(GoatRoute.ThreadQueue(ref), navigator.topRoute)
        }
    }

    /** U7-27: ThreadAgentsSheet renders rows + per-row Stop confirmation; ThreadBackgroundWorkSheet renders kind rows. */
    @Test
    fun u727_sheetsRenderRowsAndPerRowStopConfirmFlow() {
        val stoppedSubagents = mutableListOf<String>()
        val core = object : Wave12GAgentCoreCalls {
            override suspend fun loadThreadAgentAwareness(threadId: String) = CoreValueResult.Success(
                ThreadAgentAwarenessSnapshot(
                    threadId = threadId,
                    runs = listOf(TurnRun("r1", 1, 1_000L, active = true)),
                    subagents = listOf(
                        SubagentEntry(
                            id = "sub-1", label = "Code reviewer", runId = "r1", status = SubagentStatus.RUNNING,
                            startedAtMs = 1_000L, updatedAtMs = 5_000L, childThreadId = "child-1", origin = SubagentOrigin.APP_OWNED,
                        ),
                    ),
                    backgroundTasks = listOf(
                        BackgroundTask("bg-cmd", "gradle test", "command", null),
                        BackgroundTask("bg-sub", "Code reviewer", "subagent", "child-1"),
                    ),
                    canOperate = true,
                ),
            )
            override suspend fun interruptAgentSubagent(threadId: String, subagentId: String): CoreActionResult {
                stoppedSubagents += subagentId
                return CoreActionResult.Accepted
            }
        }
        val repo = CoreAgentAwarenessRepository(core, "thread-1")
        var openedChild: String? = null
        mounted({
            ThreadAgentsSheet("env-1", "thread-1", repo, onBack = {}, canOpenThread = { true }, onOpenThread = { openedChild = it.threadId }, nowMs = { 10_000L })
        }) {
            assertNotNull(findByText("Agents"))
            assertNotNull(findByText("Code reviewer"))
            clickNode(requireNotNull(findByContentDescription("Stop agent Code reviewer")))
            assertNotNull(findByText("Stop agent?"))
            assertNotNull(findByText("Stop Code reviewer?"))
            clickNode(requireNotNull(findByText("Stop")))
            assertEquals(listOf("sub-1"), stoppedSubagents)
        }
        mounted({
            ThreadBackgroundWorkSheet("thread-1", repo, onBack = {}, canOpenChildThread = { true }, onOpenChildThread = { openedChild = it })
        }) {
            assertNotNull(findByText("Background work"))
            assertNotNull(findByText("Subagent"))
            assertNotNull(findByText("Command"))
            clickNode(requireNotNull(findByContentDescription("Open subagent Code reviewer")))
            assertEquals("child-1", openedChild)
        }
    }

    /** U7-28: ComposerTriggerMenu caps height at 220dp, supports Dismiss suggestions, and retries on search error. */
    @Test
    fun u728_composerTriggerMenuCapsHeightDismissesAndRetriesSearch() {
        var shouldFail = true
        val core = object : Wave12GAgentCoreCalls {
            override suspend fun loadAgentMentionCandidates(query: MentionQuery) =
                if (shouldFail) {
                    CoreValueResult.Failure("File search unavailable")
                } else {
                    CoreValueResult.Success(
                        listOf(TriggerCandidate("f1", MentionKind.FILE, "README.md", "Docs", "[README.md](README.md)")),
                    )
                }
        }
        val vm = AgentAwarenessViewModel(CoreAgentAwarenessRepository(core, "thread-1"), "thread-1")
        mounted({ ComposerTriggerMenu(vm) }) {
            vm.onDraftChanged("@readme", 7)
            idle()
            assertNotNull(findByText("File search unavailable"))
            assertNotNull(findByContentDescription("Dismiss suggestions"))
            val retryBtn = requireNotNull(findByContentDescription("Retry search"))

            shouldFail = false
            clickNode(retryBtn)
            assertNotNull(findByText("README.md"))
            assertNull(findByContentDescription("Retry search"))

            clickNode(requireNotNull(findByContentDescription("Dismiss suggestions")))
            assertNull(vm.uiState.value.trigger)
            assertNull(findByText("README.md"))
        }

        val manyRows = (1..20).map { TriggerMenuRow("r$it", "Row $it", "Description $it", "row$it") }
        mounted({
            ComposerTriggerMenu(
                sections = listOf(TriggerMenuSection("Commands", manyRows)),
                emptyMessage = null,
                onSelect = {},
                onDismiss = {},
            )
        }) {
            val menuHeightPx = root.semanticsOwner.rootSemanticsNode.boundsInRoot.height
            assertTrue("Expected menu capped near 220dp (440px), was ${menuHeightPx}px", menuHeightPx <= 450f)
        }
    }
}
