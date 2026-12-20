package si.goat.mobile.ui.features.thread

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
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
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.ThreadDetailSnapshot
import si.goat.mobile.core.ThreadFeedActivity
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadFeedItemKind
import si.goat.mobile.core.ThreadFeedLifecycle
import si.goat.mobile.core.ThreadFeedRun
import si.goat.mobile.core.ThreadFeedRunStatus
import si.goat.mobile.core.ThreadFeedSource
import si.goat.mobile.core.ThreadFeedSourceEntry
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.features.richcontent.code.SyntaxHighlighter
import si.goat.mobile.features.richcontent.markdown.RichMarkdownBlockCache
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.StreamingRichMarkdownParser
import si.goat.mobile.features.richcontent.markdown.parseRichBlocks
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatNativeTheme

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

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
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
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            val baselineCompositions = feedCompositions.get()
            assertTrue("Expected ThreadFeedList to compose initially", baselineCompositions >= 1)
            val baselineActions = seenActions.last()

            // Simulate rapid draftText typing in composer: ThreadFeedList MUST NOT recompose!
            repeat(6) { i ->
                draftStore.mutate(threadKey) { current ->
                    current.copy(
                        draftText = "Hello world $i",
                        draftRevision = current.draftRevision + 1L,
                    )
                }
                Snapshot.sendApplyNotifications()
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
            }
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
                Snapshot.sendApplyNotifications()
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
            }
            assertEquals(
                "Unrelated workspace updates must not recompose ThreadFeedList",
                baselineCompositions,
                feedCompositions.get(),
            )
            assertSame(baselineActions, seenActions.last())
        } finally {
            controller.pause().stop().destroy()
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
                    append("<details>\n<summary>Logs</summary>\n\nInside fold paragraph\n\n</details>\n\n")
                }
            }
            append("Final active streaming tail line")
        }

        val parser = StreamingRichMarkdownParser()
        val chunkCount = 80
        var naiveTotalChars = 0L
        var latestDoc = parser.update("")
        for (step in 1..chunkCount) {
            val end = ((fullStreamingMarkdown.length.toLong() * step) / chunkCount).toInt()
            val prefix = fullStreamingMarkdown.substring(0, end)
            naiveTotalChars += prefix.length
            latestDoc = parser.update(prefix)
        }

        val expectedBlocks = parseRichBlocks(fullStreamingMarkdown, streaming = true)
        assertEquals(
            "Streaming prefix freeze must produce identical blocks & sourceOffsets to full parseRichBlocks",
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

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalLifecycleOwner provides lifecycleOwner) {
                        Box(Modifier.width(240.dp)) {
                            ThreadWorkingRow(startedAt = 1_000_000L, nowProvider = nowProvider)
                        }
                    }
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            val readsWhileStarted = clockReads.get()
            assertTrue("Expected initial + STARTED ticker reads, got $readsWhileStarted", readsWhileStarted >= 2)

            // Transition to ON_STOP (CREATED) -> ticker pauses.
            lifecycleOwner.registry.currentState = Lifecycle.State.CREATED
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            val readsAfterStop = clockReads.get()

            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200))
            assertEquals(
                "ThreadWorkingRow must perform 0 ticks while stopped (ON_STOP)",
                readsAfterStop,
                clockReads.get(),
            )

            // Transition back to ON_START (STARTED) -> ticker resumes immediately.
            lifecycleOwner.registry.currentState = Lifecycle.State.STARTED
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            assertTrue(
                "ThreadWorkingRow must resume ticking on ON_START",
                clockReads.get() > readsAfterStop,
            )
        } finally {
            controller.pause().stop().destroy()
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

        val presenterSrc = mainSource("ui/features/thread/ThreadFeedPresenter.kt")
        val appendGroupBody = presenterSrc.substringAfter("private fun appendGroup(")
        assertFalse(
            "ThreadFeedPresenter.appendGroup must not allocate Regex(...) per call",
            appendGroupBody.contains("Regex("),
        )

        // 2. Shimmer & rotate live in draw/graphicsLayer phase (zero Modifier.rotate or TextStyle.copy(brush = ...)).
        val workLogViewsSrc = mainSource("ui/features/thread/ThreadWorkLogViews.kt")
        assertFalse(workLogViewsSrc.contains(".rotate("))
        assertFalse(workLogViewsSrc.contains("base.copy(brush ="))
        assertTrue(workLogViewsSrc.contains("drawWithContent"))
        assertTrue(workLogViewsSrc.contains("graphicsLayer"))
        assertTrue(workLogViewsSrc.contains("repeatOnLifecycle(Lifecycle.State.STARTED)"))

        val workLogComponentsSrc = mainSource("ui/features/thread/ThreadWorkLogComponents.kt")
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
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            val shimmerCompositions = AtomicInteger(0)
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(
                        LocalGoatNavigator provides navigator,
                        LocalLifecycleOwner provides lifecycleOwner,
                    ) {
                        Box(Modifier.width(360.dp)) {
                            RichMarkdownDocument(
                                markdown = "# Title\n\nPara one.\n\nPara two.\n\n- Bullet A\n- Bullet B\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n```kotlin\nval x = 1\n```",
                            )
                            shimmerCompositions.incrementAndGet()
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
            val beforeFrames = shimmerCompositions.get()
            assertTrue("Expected initial composition of ThreadWorkLabelLine", beforeFrames >= 1)
            // Step a single Choreographer task (do not call unbounded idleFor while infinite transition is active).
            shadowOf(Looper.getMainLooper()).runOneTask()
            assertEquals(
                "Draw-phase shimmer must not trigger recompositions across animation frames",
                beforeFrames,
                shimmerCompositions.get(),
            )
            // Stop lifecycle before teardown so infinite transition detaches cleanly before @After drain.
            lifecycleOwner.registry.currentState = Lifecycle.State.CREATED
        } finally {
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
