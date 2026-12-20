package si.goat.mobile.ui.features.thread

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import android.view.View
import android.view.ViewGroup
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.io.File
import java.time.Duration
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Before
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.richcontent.code.HighlightedCodeBlock
import si.goat.mobile.features.richcontent.code.SyntaxHighlighter
import si.goat.mobile.features.richcontent.livehtml.GenUiBudget
import si.goat.mobile.features.richcontent.markdown.RichMarkdownBlockCache
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.StreamingRichMarkdownParser
import si.goat.mobile.features.richcontent.markdown.parseRichBlocks
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.detail.MAX_THREAD_HISTORY_ITEMS
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedLoadState
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.ThreadWorkGlyph
import si.goat.mobile.features.threads.detail.ThreadWorkLabelLine
import si.goat.mobile.features.threads.detail.ThreadWorkingRow
import si.goat.mobile.features.threads.detail.onThreadFeedListComposeForTests
import si.goat.mobile.features.threads.detail.onWorkLabelLineComposeForTests
import si.goat.mobile.features.threads.detail.runWorkingTicker

/**
 * Focused regression & performance verification suite for lane Android-Perf-E (Thread 120Hz).
 * Covers all 8 required deliverables from RN-vs-Native-Perf-Audit-R1.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadPerfE120HzTest {

    @Before
    fun resetMainDispatcher() {
        Dispatchers.resetMain()
    }

    @After
    fun cleanup() {
        onThreadFeedListComposeForTests = null
        onWorkLabelLineComposeForTests = null
        Dispatchers.resetMain()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    @Test
    fun threadViewModelKillsDeadProjectionAndSnapshotCacheSelfMutation() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val initial = base.observeThread("thread-m3b").value!!
            val liveThread = MutableStateFlow<ThreadDetailSnapshot?>(initial)
            val workspaceFlow = MutableStateFlow(base.workspace.value)
            val client = object : GoatCoreClient by base {
                override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow
                override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = liveThread
            }

            // Production mode used by ThreadDetailScreen: legacy presentationRows disabled.
            val vm = ThreadViewModel(
                threadId = "thread-m3b",
                coreClient = client,
                scope = backgroundScope,
                includeLegacyPresentationRows = false,
            )
            assertTrue(vm.uiState.value.presentationRows.isEmpty())
            assertEquals(0, vm.presentationProjectionCountForTests)

            val evalsAfterInit = vm.combineEvalCountForTests
            // Single snapshot update MUST run combine ONCE (zero snapshotCache self-mutation double-fire).
            liveThread.value = initial.copy(title = "Updated title 1")
            assertEquals(evalsAfterInit + 1, vm.combineEvalCountForTests)
            liveThread.value = initial.copy(title = "Updated title 2")
            assertEquals(evalsAfterInit + 2, vm.combineEvalCountForTests)

            // Unrelated workspace churn (same connectionState) must NOT trigger combine at all.
            val evalsBeforeChurn = vm.combineEvalCountForTests
            repeat(5) { idx ->
                workspaceFlow.value = workspaceFlow.value.copy(
                    threads = workspaceFlow.value.threads.map { it.copy(unreadCount = idx + 1) },
                )
            }
            assertEquals(evalsBeforeChurn, vm.combineEvalCountForTests)

            // Transient disconnect preserves cached snapshot; explicit invalidation clears immediately.
            liveThread.value = null
            assertTrue(vm.uiState.value.hasSnapshot)
            vm.invalidateCachedSnapshot("Removed on host.")
            assertFalse(vm.uiState.value.hasSnapshot)
            assertEquals(ThreadFeedLoadState.Error("Removed on host."), vm.uiState.value.feedLoadState)

            // Legacy mode still memoizes presentationRows across draftText keystrokes.
            liveThread.value = initial
            val legacyVm = ThreadViewModel(
                threadId = "thread-m3b",
                coreClient = client,
                scope = backgroundScope,
                includeLegacyPresentationRows = true,
            )
            val projAfterInit = legacyVm.presentationProjectionCountForTests
            assertTrue(projAfterInit >= 1)
            repeat(10) { i -> legacyVm.updateDraftText("typing $i") }
            assertEquals(
                "Typing in draftText must never recompute legacy presentationRows",
                projAfterInit,
                legacyVm.presentationProjectionCountForTests,
            )
        }

    @Test
    fun threadFeedControllerCapsHistoryItemsAndIgnoresUnrelatedWorkspaceChurn() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val manyItems = (1..800).map { i ->
                val seq = 801 - i // newest first: hist-800 .. hist-1
                ThreadFeedItem(
                    id = "hist-$seq",
                    kind = if (seq % 2 == 0) ThreadMessageKind.ASSISTANT else ThreadMessageKind.USER,
                    authorLabel = if (seq % 2 == 0) "Assistant" else "You",
                    body = "Message #$seq",
                    timestampLabel = "10:00 AM",
                    createdAtEpochMs = seq * 1_000L,
                )
            }
            val hugeSnapshot = base.observeThread("thread-m3b").value!!.copy(
                items = manyItems,
                feed = null,
                runBoundaries = emptyList(),
                outbox = emptyList(),
                isStreaming = false,
                hasMoreHistory = true,
            )
            val threadFlow = MutableStateFlow<ThreadDetailSnapshot?>(hugeSnapshot)
            val workspaceFlow = MutableStateFlow(base.workspace.value)
            val loadOlderCalls = AtomicInteger(0)
            val client = object : GoatCoreClient by base {
                override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow
                override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = threadFlow
                override suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult {
                    loadOlderCalls.incrementAndGet()
                    return CoreActionResult.Accepted
                }
            }

            val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
            val rows = controller.uiState.value.rows
            assertEquals(MAX_THREAD_HISTORY_ITEMS, rows.size)
            val newestRow = rows.last() as ThreadFeedRow.Message
            val oldestRow = rows.first() as ThreadFeedRow.Message
            assertEquals("hist-800", newestRow.message.item.id)
            assertEquals("hist-301", oldestRow.message.item.id)
            assertFalse(
                "hasMoreHistory must stop pagination once history cap is reached",
                controller.uiState.value.hasMoreHistory,
            )
            controller.loadOlderHistory()
            assertEquals(
                "loadOlderHistory must no-op once history cap is reached",
                0,
                loadOlderCalls.get(),
            )

            val presentationsBefore = controller.feedState.presentationCount
            workspaceFlow.value = workspaceFlow.value.copy(
                threads = workspaceFlow.value.threads.map { it.copy(unreadCount = it.unreadCount + 1) },
            )
            assertEquals(
                "Unrelated workspace updates must not re-project ThreadFeedController",
                presentationsBefore,
                controller.feedState.presentationCount,
            )

            // P2 regression: when snapshot.feed != null has > 500 entries (activities + messages) and
            // snapshot.items has fewer entries, merge() must NOT resurrect dropped older messages.
            val feedEntries = mutableListOf<ThreadFeedSourceEntry>()
            val mergedItems = mutableListOf<ThreadFeedItem>()
            for (seq in 1..650) {
                if (seq % 2 == 1) {
                    val item = ThreadFeedItem(
                        id = "fm-$seq",
                        kind = ThreadMessageKind.ASSISTANT,
                        authorLabel = "Assistant",
                        body = "Feed message #$seq",
                        timestampLabel = "10:00 AM",
                        runId = "run-$seq",
                        createdAtEpochMs = seq * 1_000L,
                    )
                    mergedItems.add(item)
                    feedEntries.add(
                        ThreadFeedSourceEntry.Message(
                            ThreadFeedMessage(item = item, runId = "run-$seq", createdAt = seq * 1_000L),
                        ),
                    )
                } else {
                    feedEntries.add(
                        ThreadFeedSourceEntry.Activity(
                            ThreadFeedActivity(
                                id = "fa-$seq",
                                createdAt = seq * 1_000L,
                                runId = "run-${seq - 1}",
                                kind = ThreadFeedItemKind.COMMAND_EXECUTION,
                                lifecycle = ThreadFeedLifecycle.COMPLETED,
                                label = "cmd $seq",
                            ),
                        ),
                    )
                }
            }
            threadFlow.value = hugeSnapshot.copy(
                items = mergedItems.asReversed(),
                feed = ThreadFeedSource(entries = feedEntries),
                hasMoreHistory = true,
            )
            val feedRows = controller.uiState.value.rows
            val messageIds = feedRows.filterIsInstance<ThreadFeedRow.Message>().map { it.message.item.id }
            assertFalse("Dropped older feed message fm-1 must not be resurrected by merge()", "fm-1" in messageIds)
            assertTrue("Newest feed message fm-649 must be retained", "fm-649" in messageIds)
            assertTrue("Capped feed rows must remain bounded <= $MAX_THREAD_HISTORY_ITEMS", feedRows.size <= MAX_THREAD_HISTORY_ITEMS)

            // Normal < 500 thread still allows older-history pagination.
            val smallItems = (1..20).map { i ->
                ThreadFeedItem("small-$i", ThreadMessageKind.USER, "You", "Msg $i", "10:00 AM", createdAtEpochMs = i * 1_000L)
            }.asReversed()
            threadFlow.value = hugeSnapshot.copy(items = smallItems, feed = null, hasMoreHistory = true)
            assertTrue("Threads under cap must preserve hasMoreHistory=true", controller.uiState.value.hasMoreHistory)
            controller.loadOlderHistory()
            assertEquals("Threads under cap must still invoke loadOlderThreadHistory", 1, loadOlderCalls.get())
        }

    @Test
    fun threadDetailScreenIsolatesWorkspaceAndDraftTextFromThreadFeedList() {
        val base = PreviewGoatCoreClient()
        val workspaceFlow = MutableStateFlow(base.workspace.value)
        val threadKey = "env-mac::thread-m3b"
        val snapshot = base.observeThread("thread-m3b").value!!.copy(
            isStreaming = false,
            feed = null,
            runBoundaries = emptyList(),
            outbox = emptyList(),
            items = listOf(
                ThreadFeedItem("a1", ThreadMessageKind.ASSISTANT, "Assistant", "Settled reply.", "10:01 AM", createdAtEpochMs = 2_000L),
                ThreadFeedItem("u1", ThreadMessageKind.USER, "You", "Hello", "10:00 AM", createdAtEpochMs = 1_000L),
            ),
        )
        val threadFlow = MutableStateFlow<ThreadDetailSnapshot?>(snapshot)
        val client = object : GoatCoreClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = threadFlow
            override fun threadKey(environmentId: String, threadId: String): String = threadKey
        }
        val draftStore = ThreadDraftStore()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val feedCompositions = AtomicInteger(0)
        val seenActions = mutableListOf<ThreadFeedActions>()
        onThreadFeedListComposeForTests = { actions ->
            feedCompositions.incrementAndGet()
            seenActions.add(actions)
        }

        val harness = ComposeTestHarness()
        try {
            harness.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        ThreadDetailScreen(
                            threadId = "thread-m3b",
                            coreClient = client,
                            onNavigateBack = null,
                            draftStore = draftStore,
                            threadRef = GoatThreadRef("env-mac", "thread-m3b"),
                        )
                    }
                }
            }
            harness.pumpFrames(4)
            val baselineCompositions = feedCompositions.get()
            assertTrue("Expected ThreadFeedList to compose initially", baselineCompositions >= 1)
            val baselineActions = seenActions.last()

            // Simulate rapid draftText typing in composer: composer MUST update while ThreadFeedList stays untouched!
            repeat(6) { i ->
                draftStore.mutate(threadKey) { current ->
                    current.copy(
                        draftText = "Hello world $i",
                        draftRevision = current.draftRevision + 1L,
                    )
                }
                harness.pumpFrames(2)
            }
            assertTrue(
                "Composer must actually recompose with updated draftText",
                harness.collectAllText().any { it.contains("Hello world 5") },
            )
            assertEquals(
                "draftText keystrokes must not recompose ThreadFeedList",
                baselineCompositions,
                feedCompositions.get(),
            )

            // Simulate unrelated workspace churn (other threads updating): ThreadFeedList MUST NOT recompose!
            repeat(5) { i ->
                workspaceFlow.value = workspaceFlow.value.copy(
                    threads = workspaceFlow.value.threads.map { it.copy(unreadCount = i + 10) },
                )
                harness.pumpFrames(2)
            }
            assertEquals(
                "Unrelated workspace updates must not recompose ThreadFeedList",
                baselineCompositions,
                feedCompositions.get(),
            )
            assertSame(baselineActions, seenActions.last())
        } finally {
            harness.dispose()
        }
    }

    @Test
    fun richMarkdownDocumentCrossScrollLruAndAppendOnlyStreamingPrefixFreeze() {
        // 1. Cross-scroll LRU cache hits in O(1) across 120 recycles and stays bounded.
        RichMarkdownBlockCache.clearForTests()
        val doc = """
            ## Release Summary
            Paragraph with **bold** and `code`.

            - First bullet
            - Second bullet

            ```kotlin
            fun run() = 42
            ```
        """.trimIndent()
        val first = RichMarkdownBlockCache.getOrParse(doc)
        repeat(120) {
            assertEquals(first, RichMarkdownBlockCache.getOrParse(doc))
        }
        assertEquals(1L, RichMarkdownBlockCache.parseCount)

        repeat(RichMarkdownBlockCache.MAX_ENTRIES + 40) { i ->
            RichMarkdownBlockCache.getOrParse("Unique cached paragraph #$i")
        }
        assertTrue(
            "RichMarkdownBlockCache must stay bounded to <= ${RichMarkdownBlockCache.MAX_ENTRIES}",
            RichMarkdownBlockCache.cachedEntryCountForTests() <= RichMarkdownBlockCache.MAX_ENTRIES,
        )

        // 2. Append-only streaming prefix freeze matches parseRichBlocks identically in O(L) work.
        val fullStreamingMarkdown = buildString {
            repeat(30) { idx ->
                append("## Section $idx\n\n")
                append("Paragraph $idx explaining streaming optimization with `inline` and **bold** text.\n\n")
                if (idx == 5) {
                    append("```kotlin\nfun partA() {\n\n    println(\"blank line inside fence\")\n}\n```\n\n")
                }
                if (idx == 10) {
                    append("$$\n\\frac{a}{b}\n\n+ c\n$$\n\n")
                }
                if (idx == 15) {
                    append("<details>\n<summary>Logs</summary>\n\nClose with `</details>`.\n\n<!-- </details> -->\n\nInside fold paragraph\n\n</details>\n\n")
                }
                if (idx == 18) {
                    append("<details><!--\nmultiline comment\n-->\n<summary>Commented</summary>\n\nStill inside fold\n\n</details>\n\n")
                }
                if (idx == 20) {
                    append("::artifact-template{artifact_kind=\"document\" display_name=\"Spec\" skill_directory=\"/skills/doc\" skill_name=\"artifact-template-doc\"}\n\n")
                }
                if (idx == 22 || idx == 24 || idx == 26) {
                    append("```genui\n{\"title\":\"Card $idx\"}\n```\n\n")
                }
            }
            append("Final active streaming tail line")
        }

        val testBudget = GenUiBudget(cards = 2, bytes = 4_096)
        val parser = StreamingRichMarkdownParser(initialBudget = testBudget)
        val chunkCount = 80
        var naiveTotalChars = 0L
        var latestDoc = parser.update("")
        for (step in 1..chunkCount) {
            val end = ((fullStreamingMarkdown.length.toLong() * step) / chunkCount).toInt()
            val prefix = fullStreamingMarkdown.substring(0, end)
            naiveTotalChars += prefix.length
            latestDoc = parser.update(prefix)
        }

        val expectedBlocks = parseRichBlocks(fullStreamingMarkdown, streaming = true, genUiBudget = testBudget)
        assertEquals(
            "Streaming prefix freeze must produce identical blocks, sourceOffsets & GenUiBudget to full parseRichBlocks",
            expectedBlocks,
            latestDoc.blocks,
        )
        assertTrue(
            "Streaming prefix freeze must advance frozenLength past completed blocks",
            parser.frozenLengthForTests > fullStreamingMarkdown.length / 2,
        )
        assertTrue(
            "Streaming prefix freeze must eliminate O(L^2) re-parsing (parsed=${parser.totalParsedCharsForTests}, naive=$naiveTotalChars)",
            parser.totalParsedCharsForTests * 4 < naiveTotalChars,
        )

        // Non-append edit resets cleanly and stays exact.
        val replaced = "# Replaced\n\nFresh body"
        assertEquals(parseRichBlocks(replaced, streaming = true), parser.update(replaced).blocks)
    }

    @Test
    fun syntaxHighlighterLruCacheAndOffMainHighlightAsync() {
        SyntaxHighlighter.clearCacheForTests()
        val sample = """
            fun fibonacci(n: Int): Int {
                return if (n <= 1) n else fibonacci(n - 1) + fibonacci(n - 2)
            }
        """.trimIndent()

        // Cache miss before highlighting
        assertNull(SyntaxHighlighter.cachedHighlightOrNull(sample, "kotlin", isDark = true))

        // Synchronous highlight populates LRU; alias "kt" hits the exact same entry.
        val first = SyntaxHighlighter.highlight(sample, "kotlin", isDark = true)
        val alias = SyntaxHighlighter.highlight(sample, "kt", isDark = true)
        assertEquals(first, alias)
        assertEquals(1L, SyntaxHighlighter.highlightComputeCount)
        assertNotNull(SyntaxHighlighter.cachedHighlightOrNull(sample, "kotlin", isDark = true))

        // Different theme computes a separate entry.
        val light = SyntaxHighlighter.highlight(sample, "kotlin", isDark = false)
        assertEquals(2L, SyntaxHighlighter.highlightComputeCount)
        assertNotEquals(first.spanStyles.first().item.color, light.spanStyles.first().item.color)

        // highlightAsync offloads cache miss off the calling thread and populates LRU.
        val asyncCode = "val offMain = listOf(1, 2, 3).map { it * 2 }"
        val callerThread = Thread.currentThread().name
        val workerThread = AtomicReference<String?>(null)
        val executor = Executors.newSingleThreadExecutor { r ->
            Thread({
                workerThread.set(Thread.currentThread().name)
                r.run()
            }, "perf-e-highlight-worker")
        }
        try {
            val dispatcher = executor.asCoroutineDispatcher()
            val result = runBlocking {
                SyntaxHighlighter.highlightAsync(
                    code = asyncCode,
                    language = "kotlin",
                    isDark = true,
                    dispatcher = dispatcher,
                )
            }
            assertEquals("perf-e-highlight-worker", workerThread.get())
            assertNotEquals(callerThread, workerThread.get())
            assertTrue(result.spanStyles.isNotEmpty())
            assertEquals(result, SyntaxHighlighter.cachedHighlightOrNull(asyncCode, "kotlin", isDark = true))
        } finally {
            executor.shutdownNow()
        }

        // LRU remains bounded past MAX_HIGHLIGHT_ENTRIES.
        repeat(SyntaxHighlighter.MAX_HIGHLIGHT_ENTRIES + 30) { i ->
            SyntaxHighlighter.highlight("val item$i = $i", "kotlin", isDark = true)
        }
        assertTrue(
            "SyntaxHighlighter LRU must stay bounded to <= ${SyntaxHighlighter.MAX_HIGHLIGHT_ENTRIES}",
            SyntaxHighlighter.cachedEntryCountForTests() <= SyntaxHighlighter.MAX_HIGHLIGHT_ENTRIES,
        )
    }

    @Test
    fun highlightedCodeBlockShowsFreshCodeImmediatelyAcrossStreamingAndFinalize() {
        SyntaxHighlighter.clearCacheForTests()
        val codeState = mutableStateOf("val step1 = 1")
        val finalState = mutableStateOf(false)
        val darkState = mutableStateOf(false)

        val harness = ComposeTestHarness()
        try {
            harness.setContent {
                GoatNativeTheme(darkTheme = darkState.value) {
                    Box(Modifier.width(360.dp)) {
                        HighlightedCodeBlock(
                            code = codeState.value,
                            language = "kotlin",
                            isFinal = finalState.value,
                        )
                    }
                }
            }
            harness.pumpFrames(2)
            assertTrue(
                "Initial streaming code must render immediately",
                harness.collectAllText().any { it == "val step1 = 1" },
            )

            // Update streaming code -> must reflect fresh text on the exact composition without stale lag.
            codeState.value = "val step2 = 2"
            harness.pumpFrames(2)
            assertTrue(
                "Updated streaming code must replace previous code immediately",
                harness.collectAllText().any { it == "val step2 = 2" },
            )

            // Finalize AND change code simultaneously (cache miss) -> must never show stale step2 text.
            codeState.value = "val finalAnswer = 42"
            finalState.value = true
            harness.pumpFrames(1)
            val textsOnFinalize = harness.collectAllText()
            assertTrue(
                "Finalized code block must immediately display new code while async highlighting runs",
                textsOnFinalize.any { it == "val finalAnswer = 42" },
            )
            assertFalse(
                "Finalized code block must never retain stale previous code",
                textsOnFinalize.any { it == "val step2 = 2" },
            )
        } finally {
            harness.dispose()
        }
    }

    @Test
    fun threadWorkingRowPausesOneSecondTickerOnStopAndResumesOnStart() {
        // 1. Deterministic virtual-time verification of runWorkingTicker across 10s of ON_STOP.
        val testDispatcher = StandardTestDispatcher()
        Dispatchers.setMain(testDispatcher)
        try {
            runTest(testDispatcher) {
                val owner = object : LifecycleOwner {
                    val registry = LifecycleRegistry(this)
                    override val lifecycle: Lifecycle get() = registry
                }
                owner.registry.currentState = Lifecycle.State.STARTED
                val ticks = AtomicInteger(0)
                val job = backgroundScope.launch {
                    runWorkingTicker(owner.lifecycle, intervalMs = 1_000L) {
                        ticks.incrementAndGet()
                    }
                }
                runCurrent()
                advanceTimeBy(3_500L)
                runCurrent()
                assertEquals("Expected 4 ticks across 3.5s while STARTED (t=0,1,2,3s)", 4, ticks.get())

                // ON_STOP -> 10 full virtual seconds must produce 0 ticks.
                owner.registry.currentState = Lifecycle.State.CREATED
                runCurrent()
                advanceTimeBy(10_000L)
                runCurrent()
                assertEquals("Must produce 0 ticks during 10s of ON_STOP", 4, ticks.get())

                // ON_START -> resumes immediately and ticks every 1s again.
                owner.registry.currentState = Lifecycle.State.STARTED
                runCurrent()
                advanceTimeBy(2_500L)
                runCurrent()
                assertEquals("Must resume ticking on ON_START (t=0,1,2s)", 7, ticks.get())
                job.cancel()
            }
        } finally {
            Dispatchers.resetMain()
        }

        // 2. Live Compose + Robolectric verification of ThreadWorkingRow lifecycle wiring.
        val lifecycleOwner = object : LifecycleOwner {
            val registry = LifecycleRegistry(this)
            override val lifecycle: Lifecycle get() = registry
        }
        lifecycleOwner.registry.currentState = Lifecycle.State.STARTED

        val fakeNow = AtomicLong(1_000_000L)
        val clockReads = AtomicInteger(0)
        val nowProvider: () -> Long = {
            clockReads.incrementAndGet()
            fakeNow.addAndGet(1_000L)
        }

        val harness = ComposeTestHarness()
        try {
            harness.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalLifecycleOwner provides lifecycleOwner) {
                        Box(Modifier.width(240.dp)) {
                            ThreadWorkingRow(startedAt = 1_000_000L, nowProvider = nowProvider)
                        }
                    }
                }
            }
            harness.pumpFrames(3)
            val readsWhileStarted = clockReads.get()
            assertTrue("Expected initial + STARTED ticker reads, got $readsWhileStarted", readsWhileStarted >= 2)

            // Transition to ON_STOP (CREATED) -> ticker pauses.
            lifecycleOwner.registry.currentState = Lifecycle.State.CREATED
            harness.pumpFrames(3)
            val readsAfterStop = clockReads.get()

            harness.pumpFrames(3)
            assertEquals(
                "ThreadWorkingRow must perform 0 ticks while stopped (ON_STOP)",
                readsAfterStop,
                clockReads.get(),
            )

            // Transition back to ON_START (STARTED) -> ticker resumes immediately.
            lifecycleOwner.registry.currentState = Lifecycle.State.STARTED
            harness.pumpFrames(3)
            assertTrue(
                "ThreadWorkingRow must resume ticking on ON_START",
                clockReads.get() > readsAfterStop,
            )
        } finally {
            harness.dispose()
        }
    }

    @Test
    fun drawPhaseAnimationsHoistedRegexAndCollapsedSelectionContainerHold() {
        // 1. ThreadFeedPresenter regex hoisted & behavior preserved for streaming thought preview.
        val reasoning = ThreadFeedActivity(
            id = "reason-1",
            createdAt = 100L,
            runId = "run-1",
            kind = ThreadFeedItemKind.REASONING,
            lifecycle = ThreadFeedLifecycle.IN_PROGRESS,
            label = "Thinking",
            detail = "### **Analyzing 120Hz frame pacing** \nSecond line",
            isStreaming = true,
        )
        val source = ThreadFeedSource(
            entries = listOf(ThreadFeedSourceEntry.Activity(reasoning)),
            latestRun = ThreadFeedRun("run-1", ThreadFeedRunStatus.RUNNING, startedAt = 100L),
            activeWorkStartedAt = 100L,
        )
        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        val group = rows.filterIsInstance<ThreadFeedRow.WorkGroup>().single()
        assertEquals("Analyzing 120Hz frame pacing", group.thoughtPreview)

        val presenterSrc = mainSource("features/threads/detail/ThreadFeedPresenter.kt")
        val appendGroupBody = presenterSrc.substringAfter("private fun appendGroup(")
        assertFalse(
            "ThreadFeedPresenter.appendGroup must not allocate Regex(...) per call",
            appendGroupBody.contains("Regex("),
        )

        // 2. Shimmer & rotate live in draw/graphicsLayer phase (zero Modifier.rotate or TextStyle.copy(brush = ...)).
        val workLogViewsSrc = mainSource("features/threads/detail/ThreadWorkLogViews.kt")
        assertFalse(workLogViewsSrc.contains(".rotate("))
        assertFalse(workLogViewsSrc.contains("base.copy(brush ="))
        assertTrue(workLogViewsSrc.contains("drawWithContent"))
        assertTrue(workLogViewsSrc.contains("graphicsLayer"))
        assertTrue(workLogViewsSrc.contains("repeatOnLifecycle(Lifecycle.State.STARTED)"))

        val workLogComponentsSrc = mainSource("features/threads/detail/ThreadWorkLogComponents.kt")
        assertFalse(workLogComponentsSrc.contains(".rotate("))
        assertTrue(workLogComponentsSrc.contains("graphicsLayer"))

        // 3. Single root SelectionContainer in RichMarkdownDocument (zero per-paragraph explosion).
        val richDocSrc = mainSource("features/richcontent/markdown/RichMarkdownDocument.kt")
        val markdownTextBody = richDocSrc.substringAfter("internal fun MarkdownText(")
            .substringBefore("internal fun canOpenMarkdownFileLinks(")
        assertTrue(markdownTextBody.contains("LocalInsideSelectionContainer"))

        val codeBlockSrc = mainSource("features/richcontent/code/HighlightedCodeBlock.kt")
        assertTrue(codeBlockSrc.contains("LocalInsideSelectionContainer"))
        assertTrue(codeBlockSrc.contains("highlightAsync"))

        // 4. Runtime Robolectric smoke: RichMarkdownDocument + draw-phase shimmer compose cleanly without crash.
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val lifecycleOwner = object : LifecycleOwner {
            val registry = LifecycleRegistry(this)
            override val lifecycle: Lifecycle get() = registry
        }
        lifecycleOwner.registry.currentState = Lifecycle.State.STARTED
        val harness = ComposeTestHarness()
        try {
            val shimmerCompositions = AtomicInteger(0)
            onWorkLabelLineComposeForTests = { shimmerCompositions.incrementAndGet() }
            harness.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(
                        LocalGoatNavigator provides navigator,
                        LocalLifecycleOwner provides lifecycleOwner,
                    ) {
                        Box(Modifier.width(360.dp)) {
                            RichMarkdownDocument(
                                markdown = "# Title\n\nPara one.\n\nPara two.\n\n- Bullet A\n- Bullet B\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n```kotlin\nval x = 1\n```",
                            )
                            ThreadWorkLabelLine(
                                glyph = ThreadWorkGlyph.THOUGHT,
                                glyphColor = Color.Gray,
                                label = "Thinking",
                                labelColor = Color.Gray,
                                live = true,
                            )
                        }
                    }
                }
            }
            harness.pumpFrames(1)
            val beforeFrames = shimmerCompositions.get()
            assertTrue("Expected initial composition of ThreadWorkLabelLine", beforeFrames >= 1)
            // Pump 10 animation frames (160ms of shimmer): draw-phase shimmer MUST trigger 0 recompositions!
            harness.pumpFrames(10)
            assertEquals(
                "Draw-phase shimmer must not trigger ThreadWorkLabelLine recompositions across animation frames",
                beforeFrames,
                shimmerCompositions.get(),
            )
            lifecycleOwner.registry.currentState = Lifecycle.State.CREATED
            harness.pumpFrames(1)
        } finally {
            harness.dispose()
        }
    }

    /** Deterministic Robolectric Compose harness with an explicit [BroadcastFrameClock] (matches InlineMathSettingTest). */
    private class ComposeTestHarness {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val activity = controller.get()
        private val frameClock = BroadcastFrameClock()
        private val job = Job()
        private val scope = CoroutineScope(job + Dispatchers.Unconfined + frameClock)
        private val recomposer = Recomposer(scope.coroutineContext)
        private var frameNanos = 0L

        init {
            scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        }

        fun setContent(content: @Composable () -> Unit) {
            activity.setContentView(
                ComposeView(activity).apply {
                    setParentCompositionContext(recomposer)
                    setContent(content)
                },
            )
        }

        fun pumpFrames(count: Int = 1) {
            repeat(count) {
                Snapshot.sendApplyNotifications()
                frameNanos += 16_000_000L
                frameClock.sendFrame(frameNanos)
                shadowOf(Looper.getMainLooper()).idle()
            }
        }

        @OptIn(ExperimentalComposeUiApi::class)
        fun collectAllText(): List<String> {
            val roots = mutableListOf<ViewRootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) roots += view
                if (view is ViewGroup) {
                    for (i in 0 until view.childCount) walk(view.getChildAt(i))
                }
            }
            walk(activity.window.decorView)
            return roots.flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
            }.flatMap { node ->
                node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                    listOfNotNull(node.config.getOrNull(SemanticsProperties.EditableText)?.text)
            }
        }

        fun dispose() {
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
        }
    }

    private fun mainSource(relativePath: String): String {
        val path = "src/main/java/si/goat/mobile/$relativePath"
        val file = listOf(File(path), File("app/$path"), File("apps/mobile-android/app/$path"))
            .firstOrNull { it.isFile } ?: error("Missing source file: $path")
        return file.readText()
    }
}
