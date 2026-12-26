package si.goat.mobile.features.bots.chat

import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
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
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.threads.DiffPayload
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import java.time.ZoneOffset
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit

/**
 * Beta .17 P0 UX Correction: enforces RN (`GoatBotScreen.activity.test.tsx:222,246`) and
 * Desktop (`BotChatCleanView.test.tsx`) D3 Clean View in Android Main & Member Bot Chat.
 */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h1200dp")
class Beta17BotChatCleanViewTest {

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

    private fun sampleEntriesWithToolSteps(): List<GoatBotEntry> = listOf(
        GoatBotEntry.User("u1", "Check the latest Android release status", 1_000L, GoatBotDelivery.READ),
        GoatBotEntry.WorkLog("w1", 1_200L, "Searched the web", detail = "goat2 android release"),
        GoatBotEntry.WorkLog("w2", 1_400L, "Read build.gradle.kts", detail = "apps/mobile-android/app/build.gradle.kts"),
        GoatBotEntry.WorkLog("w3", 1_600L, "Changed MainActivity.kt", isDiff = true, additions = 4, deletions = 1),
        GoatBotEntry.Bot("b1", "Android Beta .17 is ready for verification.", 2_000L),
        GoatBotEntry.User("u2", "Start the follow-up check", 3_000L, GoatBotDelivery.SENT),
        GoatBotEntry.WorkLog("w4", 3_200L, "Running gradle check", isRunning = true),
    )

    @Test
    fun mainAndMemberBotChatRenderZeroStepsMarksAndKeepQuietWorkingFooter() {
        for (isMember in listOf(false, true)) {
            val botName = if (isMember) "Scout" else "GOAT Bot"
            val entries = sampleEntriesWithToolSteps()
            val snapshot = GoatBotFullSnapshot(
                botName = botName,
                machineName = "Mac Studio",
                isOnline = true,
                entries = entries,
                routines = emptyList(),
                isMember = isMember,
                isTaskView = false,
                activeRunId = "run-live-1",
                environmentId = "env-1",
                activeThreadId = if (isMember) "thr-scout" else "thr-main",
            )
            // D3: default (taskId == null / !isTaskView) placement is empty for Main & Member chat.
            val directPlacement = computeGoatBotActivityPlacement(
                entries = entries,
                activeRunRunning = true,
                earlierBeforeEntryIds = setOf("b1"),
                elsewhereByEntryId = mapOf("b1" to "laptop"),
                trailingElsewhereHost = "laptop",
            )
            assertEquals(GoatBotActivityPlacement.EMPTY, directPlacement)

            val vm = GoatBotFullViewModel(
                service = PreviewGoatBotFullService(snapshot),
                clock = { 4_000L },
                zone = ZoneOffset.UTC,
                locale = Locale.US,
            )
            vm.load()
            settleCompose()

            val transcript = vm.transcriptState.value
            assertEquals(GoatBotActivityPlacement.EMPTY, transcript.activityPlacement)
            assertTrue(
                "Main/Member chat settledRows must contain zero WorkLog entries (isMember=$isMember)",
                transcript.settledRows.none { it is GoatBotChatRow.Item && it.entry is GoatBotEntry.WorkLog },
            )
            assertEquals(
                GoatBotLiveStatus.Phase(GoatBotLivePhase.WORKING),
                GoatBotLiveStatusResolver.deriveStatus(vm.uiState.value),
            )

            val controller = renderCompose {
                GoatBotChatScreen(
                    viewModel = vm,
                    onBack = {},
                    onOpenArtifact = null,
                )
            }
            try {
                val nodes = collectSemantics(controller)
                val allText = nodes.joinToString("\n") { it.textOrDesc() }
                assertTrue("Expected user message visible", allText.contains("Check the latest Android release status"))
                assertTrue("Expected bot reply visible", allText.contains("Android Beta .17 is ready for verification."))
                assertFalse("Must NOT render steps count summary", allText.contains("step", ignoreCase = true))
                assertFalse("Must NOT render web search tool row", allText.contains("Searched the web"))
                assertFalse("Must NOT render read tool row", allText.contains("Read build.gradle.kts"))
                assertFalse("Must NOT render diff tool row", allText.contains("Changed MainActivity.kt"))
                assertFalse("Must NOT render running tool title", allText.contains("Running gradle check"))
                assertFalse("Must NOT render elsewhere steps mark", allText.contains("Steps ran on"))
                assertTrue(
                    "Must NOT render any steps toggle tag",
                    nodes.none { (it.testTag() ?: "").startsWith("goat-bot-steps-") },
                )
                assertTrue(
                    "Quiet live Working status footer must stay visible while connected and working",
                    nodes.any { it.testTag() == "goat-bot-live-status" && it.textOrDesc().contains("Working") },
                )
            } finally {
                disposeActivity(controller)
            }
        }
    }

    @Test
    fun offlineBotChatHidesLiveWorkingStatusFooter() {
        val entries = sampleEntriesWithToolSteps()
        val offlineCases = listOf(
            GoatBotFullSnapshot(
                botName = "GOAT Bot",
                machineName = "Mac Studio",
                isOnline = false,
                entries = entries,
                routines = emptyList(),
                activeRunId = "run-stale-1",
                availability = GoatBotAvailability.OFFLINE,
            ),
            GoatBotFullSnapshot(
                botName = "GOAT Bot",
                machineName = "Mac Studio",
                isOnline = true,
                entries = entries,
                routines = emptyList(),
                activeRunId = "run-stale-2",
                availability = GoatBotAvailability.HOME_OFFLINE,
            ),
        )
        for (snapshot in offlineCases) {
            val vm = GoatBotFullViewModel(
                service = PreviewGoatBotFullService(snapshot),
                clock = { 4_000L },
                zone = ZoneOffset.UTC,
                locale = Locale.US,
            )
            vm.load()
            settleCompose()
            assertNull(
                "Offline bot chat must never claim live Working status",
                GoatBotLiveStatusResolver.deriveStatus(vm.uiState.value),
            )
            val controller = renderCompose {
                GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null)
            }
            try {
                val nodes = collectSemantics(controller)
                assertTrue(
                    "Live status footer must not render while offline",
                    nodes.none { it.testTag() == "goat-bot-live-status" },
                )
            } finally {
                disposeActivity(controller)
            }
        }
    }

    @Test
    fun mainAndMemberBotChatHideRemoteReportsCrossThreadMemoryRecallAndLeakedInternalXml() {
        val entries = listOf(
            GoatBotEntry.User("u1", "Ship the release when lanes finish.", 1_000L, GoatBotDelivery.READ),
            GoatBotEntry.User(
                "u-remote",
                "<remote_reports>\n\nReports from threads this thread launched.\n\n> Lane B finished: 12 tests pass.\n\n</remote_reports>",
                1_100L,
                GoatBotDelivery.SENT,
            ),
            GoatBotEntry.User(
                "u-cross",
                "Sent from another thread\nLane C says the build is green.",
                1_200L,
                GoatBotDelivery.SENT,
            ),
            GoatBotEntry.User(
                "u-agent",
                "[GOAT: the agent in GOAT thread \"thr-lane-c\" sent this message, not the user.]\nInternal relay update.",
                1_250L,
                GoatBotDelivery.SENT,
            ),
            GoatBotEntry.Event("turn-memory-1", "Recalled 3 memories", 1_300L),
            GoatBotEntry.Event("ev-mem-single", "Recalled 1 memory", 1_350L),
            GoatBotEntry.Event(
                "ev-watchdog",
                "[GOAT watchdog: SILENT_DEATH] Your worker stopped without reporting a result.",
                1_400L,
            ),
            GoatBotEntry.Event(
                "ev-tools-wake",
                "[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]\n\n<goat_skill name=\"x\">hidden</goat_skill>",
                1_450L,
            ),
            GoatBotEntry.Event("session_cleared:user_clear:1", "Context cleared", 1_500L),
            GoatBotEntry.Event("dec-1", "Decision answered: Layout\nAnswer: Single line", 1_550L),
            GoatBotEntry.User(
                "u-human-paste",
                "[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]\n\nExplain this preamble.",
                1_600L,
                GoatBotDelivery.READ,
            ),
            GoatBotEntry.Bot(
                "b-leaked-noreply",
                listOf(
                    "NO_REPLY",
                    "user",
                    "<USER_REQUEST>",
                    "[GOAT watchdog: SILENT_DEATH] Silent worker recap.",
                    "</USER_REQUEST>",
                    "<ADDITIONAL_METADATA>",
                    "The current local time is: 2026-12-22T01:00:00+09:00.",
                    "</ADDITIONAL_METADATA>",
                ).joinToString("\n"),
                1_700L,
            ),
            GoatBotEntry.Bot(
                "b-clean-reply",
                listOf(
                    "Both lanes are green; releasing now.",
                    "user",
                    "<USER_REQUEST>",
                    "[GOAT watchdog: STALLED] internal prompt echo",
                    "</USER_REQUEST>",
                    "<ADDITIONAL_METADATA>",
                    "The current local time is: 2026-12-22T01:01:00+09:00.",
                    "</ADDITIONAL_METADATA>",
                ).joinToString("\n"),
                1_800L,
            ),
        )
        val snapshot = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = entries,
            routines = emptyList(),
            isTaskView = false,
            environmentId = "env-1",
            activeThreadId = "thr-main",
        )
        val vm = GoatBotFullViewModel(
            service = PreviewGoatBotFullService(snapshot),
            clock = { 2_000L },
            zone = ZoneOffset.UTC,
            locale = Locale.US,
        )
        vm.load()
        settleCompose()

        vm.openFind()
        vm.updateFindQuery("Recalled")
        assertTrue("Find must not match hidden memory recall row", vm.uiState.value.findMatchEntryIds.isEmpty())
        vm.updateFindQuery("Lane B finished")
        assertTrue("Find must not match hidden remote_reports row", vm.uiState.value.findMatchEntryIds.isEmpty())
        vm.closeFind()

        val keptIds = vm.transcriptState.value.settledRows
            .mapNotNull { (it as? GoatBotChatRow.Item)?.entry?.id }
        assertEquals(
            listOf("u1", "session_cleared:user_clear:1", "dec-1", "u-human-paste", "b-clean-reply"),
            keptIds,
        )

        val controller = renderCompose {
            GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null)
        }
        try {
            val allText = collectSemantics(controller).joinToString("\n") { it.textOrDesc() }
            assertTrue(allText.contains("Ship the release when lanes finish."))
            assertTrue(allText.contains("Both lanes are green; releasing now."))
            assertTrue("Human pasted preamble must remain visible", allText.contains("Explain this preamble."))
            assertTrue("Session reset divider must remain visible", allText.contains("Context cleared"))
            assertTrue("Decision answer event must remain visible", allText.contains("Answered · Single line") && !allText.contains("Decision answered"))

            assertFalse(allText.contains("remote_reports"))
            assertFalse(allText.contains("Lane B finished"))
            assertFalse(allText.contains("Sent from another thread"))
            assertFalse(allText.contains("Lane C says the build is green."))
            assertFalse(allText.contains("Internal relay update."))
            assertFalse(allText.contains("Recalled 3 memories"))
            assertFalse(allText.contains("Recalled 1 memory"))
            assertFalse(allText.contains("SILENT_DEATH"))
            assertFalse(allText.contains("goat_skill"))
            assertFalse(allText.contains("NO_REPLY"))
            assertFalse(allText.contains("<USER_REQUEST>"))
            assertFalse(allText.contains("<ADDITIONAL_METADATA>"))
            assertFalse(allText.contains("internal prompt echo"))
        } finally {
            disposeActivity(controller)
        }
    }

    @Test
    fun dedicatedTaskViewRetainsCollapsibleActivityStepDetails() {
        val entries = sampleEntriesWithToolSteps()
        val taskSnapshots = listOf(
            GoatBotFullSnapshot(
                botName = "GOAT Bot",
                machineName = "Mac Studio",
                isOnline = true,
                entries = entries,
                routines = emptyList(),
                isTaskView = true,
                activeRunId = "run-task-1",
                environmentId = "env-1",
                activeThreadId = "thr-task-1",
            ),
            GoatBotFullSnapshot(
                botName = "Scout",
                machineName = "Mac Studio",
                isOnline = true,
                entries = entries,
                routines = emptyList(),
                isMember = true,
                isTaskView = false,
                taskId = "task-123",
                activeRunId = "run-task-2",
                environmentId = "env-1",
                activeThreadId = "thr-task-2",
            ),
        )
        for (snapshot in taskSnapshots) {
            val vm = GoatBotFullViewModel(
                service = PreviewGoatBotFullService(snapshot),
                clock = { 4_000L },
                zone = ZoneOffset.UTC,
                locale = Locale.US,
            )
            vm.load()
            settleCompose()

            val placement = vm.transcriptState.value.activityPlacement
            val beforeReply = placement.beforeRow["b1"] as? GoatBotActivityMark.Steps
            assertNotNull("Dedicated task view keeps steps mark above bot reply", beforeReply)
            assertEquals(2, beforeReply!!.line.steps.size)
            assertNotNull("Dedicated task view keeps trailing running step mark", placement.trailing)
            assertTrue(vm.transcriptState.value.showsTaskSteps)

            val controller = renderCompose {
                GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null)
            }
            try {
                val nodes = collectSemantics(controller)
                assertTrue(
                    "Dedicated task view renders collapsible steps toggle",
                    nodes.any { (it.testTag() ?: "").startsWith("goat-bot-steps-toggle-") },
                )
            } finally {
                disposeActivity(controller)
            }
        }
    }

    @Test
    fun streamingSilentPrefixesAndPartialTrailingXmlAreHeldWithoutCorruptingLiveStatus() {
        val heldPrefixes = listOf(
            "NO",
            "NO_REP",
            "[SIL",
            "`NO_REP",
            "```\nNO_REP",
            "NO_REPLY\nu",
            "NO_REPLY\nuser\n<USER",
            "NO_REPLY\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH]",
        )
        for (prefix in heldPrefixes) {
            val snap = GoatBotFullSnapshot(
                botName = "GOAT Bot",
                machineName = "Mac Studio",
                isOnline = true,
                entries = listOf(
                    GoatBotEntry.User("u1", "Status?", 1_000L, GoatBotDelivery.READ),
                    GoatBotEntry.WorkLog("w1", 1_500L, "Checking status", isRunning = true),
                    GoatBotEntry.Bot("streaming-thr-main", prefix, 2_000L),
                ),
                routines = emptyList(),
                activeRunId = "run-live",
                environmentId = "env-1",
                activeThreadId = "thr-main",
            )
            val vm = GoatBotFullViewModel(
                service = PreviewGoatBotFullService(snap),
                clock = { 3_000L },
                zone = ZoneOffset.UTC,
                locale = Locale.US,
            )
            vm.load()
            settleCompose()
            assertFalse(
                "Held streaming silent prefix '$prefix' must not surface as streaming tail",
                vm.transcriptState.value.hasStreaming,
            )
            assertNull(
                "Held streaming silent prefix '$prefix' must not populate streamingEntry",
                vm.streamingEntry.value,
            )
            assertEquals(
                "Held silent prefix must keep WORKING phase instead of flashing WRAPPING_UP",
                GoatBotLiveStatus.Phase(GoatBotLivePhase.WORKING),
                GoatBotLiveStatusResolver.deriveStatus(vm.uiState.value),
            )
        }

        // Partial trailing XML envelope after real prose is stripped cleanly while streaming.
        val partialTrailingSnap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = listOf(
                GoatBotEntry.User("u1", "Status?", 1_000L, GoatBotDelivery.READ),
                GoatBotEntry.Bot(
                    "streaming-thr-main",
                    "빌드 확인 완료했습니다.\nuser\n<USER_REQ",
                    2_000L,
                ),
            ),
            routines = emptyList(),
            activeRunId = "run-live",
            environmentId = "env-1",
            activeThreadId = "thr-main",
        )
        val vmPartial = GoatBotFullViewModel(
            service = PreviewGoatBotFullService(partialTrailingSnap),
            clock = { 3_000L },
            zone = ZoneOffset.UTC,
            locale = Locale.US,
        )
        vmPartial.load()
        settleCompose()
        assertEquals("빌드 확인 완료했습니다.", vmPartial.streamingEntry.value?.text)
    }

    @Test
    fun settledSilentVariantsSuppressedAndLeadingNoReplyEchoStrippedBeforeRealAnswer() {
        val suppressedVariants = listOf(
            "NO_REPLY",
            "no_reply",
            "[SILENT]",
            "[SILENT] background check complete",
            "nothing_to_do",
            "[nothing_to_do]",
            "no_report",
            "\"NO_REPLY\"",
            "\"[SILENT]\"",
            "**NO_REPLY**",
            "NO_REPLY.",
            "(no reply)",
            "No response.",
            "응답 없음",
            "답변 없음",
            "`NO_REPLY`",
            "```text\nNO_REPLY\n```",
            "\u201CNO_REPLY\u201D",
            "NO_REPLY\n[GOAT: the agent in GOAT thread \"thr-1\" sent this message, not the user.]",
        )
        val entries = buildList<GoatBotEntry> {
            add(GoatBotEntry.User("u1", "Check overnight status", 1_000L, GoatBotDelivery.READ))
            suppressedVariants.forEachIndexed { idx, body ->
                add(GoatBotEntry.Bot("b-sup-$idx", body, 1_100L + idx))
            }
            add(
                GoatBotEntry.Bot(
                    "b-leading-echo-answer",
                    "NO_REPLY\n<USER_REQUEST>[GOAT watchdog: STALLED]</USER_REQUEST>\nThe release build is ready.",
                    2_000L,
                ),
            )
            add(
                GoatBotEntry.Bot(
                    "b-inline-echo-answer",
                    "NO_REPLY\n<remote_reports>ok</remote_reports> All checks passed.",
                    2_100L,
                ),
            )
            add(
                GoatBotEntry.Bot(
                    "b-real-no-response-prose",
                    "No response from the remote server yet.",
                    2_200L,
                ),
            )
        }
        val filtered = GoatBotCleanView.filterEntries(entries, showsTaskSteps = false)
        val botTexts = filtered.filterIsInstance<GoatBotEntry.Bot>().associate { it.id to it.text }
        assertEquals(
            mapOf(
                "b-leading-echo-answer" to "The release build is ready.",
                "b-inline-echo-answer" to "All checks passed.",
                "b-real-no-response-prose" to "No response from the remote server yet.",
            ),
            botTexts,
        )

        // P2-1: taskId != null (even when isTaskView = false) resolves TASK_VIEW empty copy.
        val emptyTaskState = GoatBotFullUiState(
            loadState = GoatBotLoadState.Loaded(
                GoatBotFullSnapshot(
                    botName = "Scout",
                    machineName = "Mac Studio",
                    isOnline = true,
                    entries = emptyList(),
                    routines = emptyList(),
                    isMember = true,
                    isTaskView = false,
                    taskId = "task-empty-1",
                ),
            ),
        )
        assertEquals(
            GoatBotEmptyState.Message(GoatBotEmptyCopy.TASK_VIEW),
            GoatBotEmptyStateResolver.resolve(emptyTaskState, "Scout"),
        )
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun liveProjectEntriesPreservesLeadingEchoStrippingStreamingTailHoldAndCleanToolProjection() {
        val secretStore = object : SecureSecretStore {
            private val map = ConcurrentHashMap<String, String>()
            override fun getString(key: String): String? = map[key]
            override fun putString(key: String, value: String): Boolean {
                map[key] = value
                return true
            }
            override fun remove(key: String): Boolean = map.remove(key) != null
            override fun contains(key: String): Boolean = map.containsKey(key)
        }
        val client = LiveGoatCoreClient(
            PenChannel.DEV,
            FakeNativeClientBridge(),
            secretStore,
            UnconfinedTestDispatcher(),
        )
        val scopedKey = "env-1::thr-bot-live"
        // threadFlows stores newest-first (projectEntries iterates asReversed).
        val newestFirstItems = listOf(
            ThreadFeedItem(
                id = "tool-run-1",
                kind = ThreadMessageKind.TOOL,
                authorLabel = "Tool",
                body = "",
                timestampLabel = "now",
                createdAtEpochMs = 1_600L,
                toolCall = ToolCallPayload(
                    toolName = "web_search",
                    commandOrPath = "goat2 release notes",
                    summary = "Searched the web",
                    outputPreview = "",
                    status = ToolCallStatus.RUNNING,
                    durationLabel = "",
                ),
            ),
            ThreadFeedItem(
                id = "diff-1",
                kind = ThreadMessageKind.DIFF,
                authorLabel = "Diff",
                body = "",
                timestampLabel = "now",
                createdAtEpochMs = 1_550L,
                diff = DiffPayload(filePath = "GoatBotCleanView.kt", additions = 12, deletions = 2, hunkLines = listOf("+clean")),
            ),
            ThreadFeedItem(
                id = "sub-1",
                kind = ThreadMessageKind.SUBAGENT,
                authorLabel = "Subagent",
                body = "",
                timestampLabel = "now",
                createdAtEpochMs = 1_500L,
                subagent = SubagentCallPayload(
                    subagentId = "sub-1",
                    title = "Verify Android build",
                    status = SubagentRunStatus.COMPLETED,
                ),
            ),
            ThreadFeedItem(
                id = "a-inline-echo",
                kind = ThreadMessageKind.ASSISTANT,
                authorLabel = "GOAT Bot",
                body = "NO_REPLY\n<remote_reports>ok</remote_reports> All checks passed.",
                timestampLabel = "now",
                createdAtEpochMs = 1_400L,
            ),
            ThreadFeedItem(
                id = "a-leading-echo",
                kind = ThreadMessageKind.ASSISTANT,
                authorLabel = "GOAT Bot",
                body = "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED]\n</USER_REQUEST>\nThe release build is ready.",
                timestampLabel = "now",
                createdAtEpochMs = 1_300L,
            ),
            ThreadFeedItem(
                id = "a-pure-noreply",
                kind = ThreadMessageKind.ASSISTANT,
                authorLabel = "GOAT Bot",
                body = "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH]\n</USER_REQUEST>",
                timestampLabel = "now",
                createdAtEpochMs = 1_200L,
            ),
            ThreadFeedItem(
                id = "u-1",
                kind = ThreadMessageKind.USER,
                authorLabel = "You",
                body = "Check release readiness",
                timestampLabel = "now",
                createdAtEpochMs = 1_000L,
            ),
        )
        client.runtime.threadFlows[scopedKey] = MutableStateFlow(
            ThreadDetailSnapshot(
                threadId = scopedKey,
                title = "GOAT Bot",
                environmentName = "Mac Studio",
                modelLabel = "Gemini Neon",
                isStreaming = true,
                items = newestFirstItems,
            ),
        )

        // 1) Streaming silent prefix is held by live projectEntries -> zero streaming bubble.
        client.runtime.streamingDeltaFlows[scopedKey] = MutableStateFlow("NO_REPLY\nuser\n<USER")
        val projectedHeld = LiveGoatBotFullSupport.projectEntries(
            scopedKey = scopedKey,
            rawTid = "thr-bot-live",
            runtime = client.runtime,
            optimisticMessages = mutableListOf(),
        )
        assertTrue(
            "Live projection must hold streaming NO_REPLY prefix",
            projectedHeld.none { it.id == "streaming-thr-bot-live" },
        )
        val botById = projectedHeld.filterIsInstance<GoatBotEntry.Bot>().associate { it.id to it.text }
        assertEquals(
            mapOf(
                "a-leading-echo" to "The release build is ready.",
                "a-inline-echo" to "All checks passed.",
            ),
            botById,
        )

        // Feed projected live entries into GoatBotFullViewModel: zero WorkLog rows, zero steps marks, Working footer active.
        val liveSnap = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = projectedHeld,
            routines = emptyList(),
            activeRunId = scopedKey,
            environmentId = "env-1",
            activeThreadId = "thr-bot-live",
        )
        val vm = GoatBotFullViewModel(
            service = PreviewGoatBotFullService(liveSnap),
            clock = { 2_000L },
            zone = ZoneOffset.UTC,
            locale = Locale.US,
        )
        vm.load()
        settleCompose()
        assertEquals(GoatBotActivityPlacement.EMPTY, vm.transcriptState.value.activityPlacement)
        assertTrue(
            vm.transcriptState.value.settledRows.none { it is GoatBotChatRow.Item && it.entry is GoatBotEntry.WorkLog },
        )
        assertEquals(
            GoatBotLiveStatus.Phase(GoatBotLivePhase.WORKING),
            GoatBotLiveStatusResolver.deriveStatus(vm.uiState.value),
        )

        // 2) Streaming partial tail after closed leaked block (`</USER_REQUEST>\n<A`) and 2-char tail (`user\n<U`).
        for (rawStream in listOf(
            "빌드 확인 완료했습니다.\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED]\n</USER_REQUEST>\n<A",
            "빌드 확인 완료했습니다.\nuser\n<U",
        )) {
            client.runtime.streamingDeltaFlows[scopedKey] = MutableStateFlow(rawStream)
            val projectedStream = LiveGoatBotFullSupport.projectEntries(
                scopedKey = scopedKey,
                rawTid = "thr-bot-live",
                runtime = client.runtime,
                optimisticMessages = mutableListOf(),
            )
            val streamEntry = projectedStream.filterIsInstance<GoatBotEntry.Bot>()
                .firstOrNull { it.id == "streaming-thr-bot-live" }
            assertEquals("빌드 확인 완료했습니다.", streamEntry?.text)
        }
    }

    private fun renderCompose(content: @androidx.compose.runtime.Composable () -> Unit): org.robolectric.android.controller.ActivityController<ComponentActivity> {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent { GoatNativeTheme { content() } }
        settleCompose()
        return controller
    }

    private fun disposeActivity(controller: org.robolectric.android.controller.ActivityController<ComponentActivity>) {
        controller.pause().stop().destroy()
        settleCompose()
    }

    private fun settleCompose() {
        Snapshot.sendApplyNotifications()
        ShadowLooper.runUiThreadTasksIncludingDelayedTasks()
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
    }

    private fun collectSemantics(controller: org.robolectric.android.controller.ActivityController<ComponentActivity>): List<SemanticsNode> {
        val root = controller.get().window.decorView
        val owners = mutableListOf<ViewRootForTest>()
        fun walk(v: View) {
            if (v is ViewRootForTest) owners += v
            if (v is ViewGroup) {
                for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
        }
        walk(root)
        return owners.flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    }

    private fun SemanticsNode.textOrDesc(): String = buildString {
        config.getOrNull(SemanticsProperties.Text)?.forEach { append(it.text).append(' ') }
        config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { append(it).append(' ') }
    }.trim()

    private fun SemanticsNode.testTag(): String? = config.getOrNull(SemanticsProperties.TestTag)
}
