package si.goat.mobile
// discipline-allow: test-bloat-ratio The Android 14 capture session, real image surface and thread rendering share this activity harness across production modules.

import si.goat.mobile.features.threads.detail.LocalThreadProjectionDispatcher
import si.goat.mobile.features.threads.detail.ThreadOpenStore
import android.view.MotionEvent
import android.view.InputDevice
import android.os.SystemClock
import si.goat.mobile.features.threads.detail.ThreadFeedAnchor
import si.goat.mobile.features.threads.AttachmentKind
import androidx.compose.runtime.key
import android.os.Looper
import android.view.Choreographer
import android.view.View
import android.graphics.Bitmap
import android.graphics.PixelFormat
import android.graphics.Point
import android.graphics.Rect
import android.media.ImageReader
import android.os.CancellationSignal
import android.view.ScrollCaptureTarget
import android.view.ScrollCaptureSession
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.compose.foundation.MutatePriority
import androidx.compose.foundation.gestures.ScrollScope
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import androidx.core.view.drawToBitmap
import androidx.test.platform.app.InstrumentationRegistry
import java.time.Duration
import kotlin.random.Random
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.detail.ThreadPendingApprovalCard
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.onThreadComposerBarComposeForTests
import si.goat.mobile.features.threads.detail.onThreadComposerSectionComposeForTests
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.PreviewRichContentHost

/**
 * The open thread while an agent works (AND-B29-L4): a reader stays where he is, the end is followed without a jump, and typing
 * leaves the messages alone. Every check looks at each frame, because a jump that is put right one frame later is still seen.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta29scroll"])
class Beta29ScrollComposerStabilityTest : Beta23BranchingHarness() {

    @After
    fun forgetObservers() {
        onThreadComposerSectionComposeForTests = null
        onThreadComposerBarComposeForTests = null
    }

    // ---- Rows ----

    private fun message(id: String, kind: ThreadMessageKind, text: String, key: String = "message:$id") = ThreadFeedRow.Message(
        key, ThreadFeedMessage(ThreadFeedItem(id, kind, "", text, "now", runId = "r1", createdAtEpochMs = 1), runId = "r1", createdAt = 1),
        showsAssistantMeta = false,
    )
    private fun user(id: String) = message(id, ThreadMessageKind.USER, "Message $id")

    private fun actions() = ThreadFeedActions(
        onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
        onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null,
    )

    private fun feed(state: LazyListState, rows: () -> List<ThreadFeedRow>, verify: Stage.() -> Unit) = feed({ state }, ThreadFeedAnchor(), rows, verify)

    private fun feed(state: () -> LazyListState, anchor: ThreadFeedAnchor, rows: () -> List<ThreadFeedRow>, verify: Stage.() -> Unit) = stage(
        {
            val text = remember { mutableStateOf("") }
            CompositionLocalProvider(LocalRichContentScope provides RichContentScope(PreviewRichContentHost(), env, rawThread, "Mac")) {
                Box(Modifier.height(500.dp)) {
                    key(state()) {
                        ThreadFeedList(rows(), ThreadContentPresentation.Ready(), state(), text, actions(), hasFloatingChips = false, anchor = anchor)
                    }
                }
            }
        },
        verify,
    )

    private fun LazyListState.row(index: Int) = layoutInfo.visibleItemsInfo.first { it.index == index }

    /** A repeated key in one frame crashes the list, so no order of repeats, files and earlier keys may make one. */
    @Test
    fun noFrameHasAKeyTwice() {
        val random = Random(29)
        val anchor = ThreadFeedAnchor()
        repeat(2_000) { frame ->
            val rows = List(random.nextInt(0, 14)) {
                val id = "m" + random.nextInt(6)
                val key = listOf("message:$id", "message:$id#1", "user-att:up-" + random.nextInt(2), "work-toggle:" + random.nextInt(3)).random(random)
                val files = if (random.nextBoolean()) emptyList() else listOf(ComposerAttachment("up-" + random.nextInt(2), "a.png", AttachmentKind.IMAGE, "1 KB"))
                message(id, ThreadMessageKind.USER, id, key).let { row -> row.copy(message = row.message.copy(item = row.message.item.copy(attachments = files))) }
            }
            val keys = anchor.keyed(rows).map { it.first }
            assertEquals("Frame $frame: $keys", keys.size, keys.toSet().size)
        }
    }

    // ---- The whole screen ----

    private open class RunningClient(thread: ThreadDetailSnapshot, private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
        val thread = MutableStateFlow<ThreadDetailSnapshot?>(thread)
        val streaming = MutableStateFlow("")
        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = thread
        override fun observeStreamingDelta(threadId: String): StateFlow<String> = streaming
        override suspend fun sendMessageWithOptions(threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>): CoreActionResult {
            val waiting = OutboxMessageItem("outbox-1", threadId, text, status = OutboxStatus.SENDING, clientRequestId = "crq-own")
            thread.value = thread.value!!.let { it.copy(outbox = it.outbox + waiting) }
            return CoreActionResult.Accepted
        }
    }

    private fun items(count: Int) = (1..count).map {
        ThreadFeedItem(
            "i$it", if (it % 2 == 0) ThreadMessageKind.ASSISTANT else ThreadMessageKind.USER, "", "Line $it", "now",
            runId = "r" + (it + 1) / 2, createdAtEpochMs = it * 1_000L,
        )
    }.asReversed()

    private fun tool(n: Int) = ThreadFeedItem(
        "tool-$n", ThreadMessageKind.TOOL, "Tool", "gradle $n", "now", runId = "r-live", createdAtEpochMs = 900_000L + n,
        toolCall = ToolCallPayload("run_command", "./gradlew $n", "./gradlew $n", "ok", ToolCallStatus.RUNNING, "1.2s"),
    )

    private fun running(count: Int = 40) = snapshot(streaming = true).copy(items = items(count))

    private fun screen(client: RunningClient, verify: Stage.() -> Unit) = stage({
        ThreadDetailScreen(threadId = rawThread, coreClient = client, onNavigateBack = null, draftStore = drafts, threadRef = GoatThreadRef(env, rawThread))
    }, verify)

    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test fun onlyFilesForThePersonShowInTheThread() {
        val summary = "Checked the release branches and their latest builds."
        val report = "<remote_reports>\nReport 1 from thread \"Build review\" on \"Studio\" [\"review\"]: progress\n> $summary\n</remote_reports>"
        fun input(seq: Int, source: String, name: String, body: String, mime: String = "application/json") =
            accepted(seq, name, "", from = source, extra = ""","attachments":[{"id":"$name","name":"$name","mimeType":"$mime","sizeBytes":79872}]""")
                .let { JSONObject(it).put("text", body).toString() }
        val page = load(listOf(
            input(1, "user", "branches.json", "Check these branches and send me the results."), started(2, "review", "branches.json"),
            input(3, "child", "internal-checks.json", report),
            """{"seq":4,"type":"item.completed","runId":"review","item":{"id":"answer","type":"assistant_message","text":"Here are the checks for the release.","attachments":[{"id":"results","name":"results.json","mimeType":"application/json","sizeBytes":79872}]}}""",
        ), "review", streaming = true).copy(threadId = "review", title = "Release review")
        for (dark in listOf(false, true)) stage({ GoatNativeTheme(darkTheme = dark) {
            ThreadDetailScreen("review", remember { RunningClient(page) }, onNavigateBack = {}, threadRef = GoatThreadRef(env, "review"))
        } }) {
            val theme = if (dark) "dark" else "light"
            val file = java.io.File("build/outputs/thread-reports").apply { mkdirs() }.resolve("android-headless-$theme.png")
            file.outputStream().use { check(window.drawToBitmap().compress(Bitmap.CompressFormat.PNG, 100, it)) }
            assertTrue(has(summary) && has("branches.json") && has("results.json"))
            assertTrue("Internal report attachments must stay off the timeline", !has("internal-checks.json"))
        }
        val pasted = load(listOf(input(1, "user", "pasted.json", report), input(2, "user", "shot.png", "", "image/png")))
        assertTrue("A photo needs no caption", pasted.items.any { it.kind == ThreadMessageKind.USER && it.attachments.singleOrNull()?.kind == AttachmentKind.IMAGE })
        screen(RunningClient(pasted)) { assertTrue("A pasted report keeps the person's upload", has("pasted.json")) }
        val echoed = load(listOf("user", "child").flatMapIndexed { i, source ->
            val original = input(2 * i + 1, source, "$source.json", report)
            val echo = JSONObject(original).put("type", "user_message").put("messageId", "$source.json").put("creationSource", "provider")
            listOf(original, """{"seq":${2 * i + 2},"type":"item.completed","item":$echo}""")
        })
        screen(RunningClient(echoed)) { assertTrue(has("user.json") && !has("child.json")) }
    }

    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test fun longScreenshotHandlesFoldingCommandsAndResolvedApprovals() = listOf("during", "before", "approval", "replacement", "sibling", "nested").forEach { scenario ->
        val early = scenario == "before"
        val nested = scenario == "nested"
        val state = LazyListState()
        val detail = "output\n".repeat(60).trimEnd()
        val command = ThreadFeedActivity("test", 1, "r1", kind = ThreadFeedItemKind.COMMAND_EXECUTION,
            lifecycle = ThreadFeedLifecycle.IN_PROGRESS, label = "Running", detail = detail)
        val client = RunningClient(snapshot(approvals = listOf(PendingApproval("request", ProviderRequestKind.COMMAND, detail = detail))))
        var expanded by mutableStateOf(true)
        val capture: Stage.() -> Unit = {
            val target = captureTarget()
            val bounds = target.scrollBounds!!
            val tile = Rect(0, 0, bounds.width(), 80)
            ImageReader.newInstance(tile.width(), tile.height(), PixelFormat.RGBA_8888, 3).use { reader ->
                val session = ScrollCaptureSession(reader.surface, bounds, target.positionInWindow)
                expanded = !early
                frames(4)
                target.callback.onScrollCaptureStart(session, CancellationSignal()) {}
                try {
                    for (top in listOf(0, tile.height(), -tile.height())) {
                        expanded = nested || (!early && top == 0)
                        if (nested && top == tile.height()) state.scrollTo(16)
                        if (scenario == "approval" && top != 0) client.thread.value = snapshot()
                        if (scenario == "sibling" && top != 0) client.thread.value = client.thread.value!!.let { it.copy(pendingApprovals = it.pendingApprovals.drop(1)) }
                        tile.offsetTo(0, top)
                        frames(4)
                        if (nested && top != 0) assertTrue("A fresh search selects the nested output", captureTarget().scrollBounds != bounds)
                        var result: Rect? = null
                        target.callback.onScrollCaptureImageRequest(session, CancellationSignal(), tile) { result = it }
                        frames(6)
                        val visible = !early && (scenario == "during" || top == 0 || scenario == "sibling" || nested)
                        if (scenario == "replacement" && top != 0) assertEquals(bounds, captureTarget().scrollBounds)
                        if (scenario == "sibling") assertEquals(bounds, captureTarget().scrollBounds)
                        assertEquals("$scenario tile at $top", if (visible) tile else Rect(), result)
                        assertEquals(visible && scenario != "sibling" && (!nested || top != 0), has(detail))
                    }
                } finally {
                    target.callback.onScrollCaptureEnd {}
                    frames(3)
                }
                assertEquals("Only the unchanged output remains", nested, has(detail))
            }
        }
        if (scenario == "replacement") stage({
            val next = PendingApproval("request-$expanded", ProviderRequestKind.COMMAND, detail = if (expanded) detail else detail.replaceFirst("output", "line"))
            key(next.requestId) { ThreadPendingApprovalCard(next, resolveApprovalPresentation(next), true, false, false, {}) }
        }, capture)
        else if (scenario == "sibling") {
            client.thread.value = running().copy(pendingApprovals = List(4) { PendingApproval("request-$it", ProviderRequestKind.COMMAND, detail = "Read $it") })
            screen(client, capture)
        } else if (scenario == "approval") screen(client, capture)
        else feed(state, {
            val work = ThreadFeedRow.WorkRow("work", command, expanded = expanded)
            if (nested) List(16) { user("old-$it") } + work + List(16) { user("new-$it") } else listOf(work)
        }, capture)
    }

    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test fun childQuestionsCanDisappearWhileTheOuterSlotWaitsToDraw() {
        val base = PreviewGoatCoreClient()
        val worker = ThreadSummary("$env::worker", "Builder", "", "Mac", "now", environmentId = env, parentThreadId = rawThread)
        val client = object : RunningClient(snapshot(), base), InboxQueueClient by base {
            override val workspace = MutableStateFlow(base.workspace.value.copy(threads = listOf(worker)))
        }
        val questions = InboxQueueSnapshot(List(8) {
            InboxQueueItem("q$it", InboxQueueKind.QUESTION, env, "Mac", "Builder", "Question $it", env, "req$it", "worker")
        })
        base.setPreviewInboxQueue(questions)
        screen(client) {
            for (resolve in listOf(true, false)) {
                val target = captureTarget()
                val bounds = target.scrollBounds!!
                assertEquals("The outer slot occupies 30% of the 891dp screen", 267 * 2, bounds.height())
                assertTrue(bounds.contains(bounds.centerX(), requireNotNull(topOf("Question 0"))))
                val tile = Rect(0, 0, bounds.width(), 80)
                ImageReader.newInstance(tile.width(), tile.height(), PixelFormat.RGBA_8888, 2).use { reader ->
                    val session = ScrollCaptureSession(reader.surface, bounds, target.positionInWindow)
                    val results = mutableListOf<Rect>()
                    val main = Thread.currentThread()
                    val originalHandler = main.uncaughtExceptionHandler
                    val failures = mutableListOf<Throwable>()
                    target.callback.onScrollCaptureStart(session, CancellationSignal()) {}
                    try {
                        main.uncaughtExceptionHandler = Thread.UncaughtExceptionHandler { _, problem -> failures.add(problem) }
                        shadowOf(Looper.getMainLooper()).idle()
                        target.callback.onScrollCaptureImageRequest(session, CancellationSignal(), tile) { results.add(it) }
                        if (resolve) base.setPreviewInboxQueue(InboxQueueSnapshot())
                        frames(6)
                    } finally {
                        try {
                            target.callback.onScrollCaptureEnd {}
                            frames(3)
                        } finally {
                            main.uncaughtExceptionHandler = originalHandler
                        }
                    }
                    failures.firstOrNull()?.let { throw it }
                    assertEquals(!resolve, has("Question 0"))
                    assertEquals(listOf(if (resolve) Rect() else tile), results)
                }
                if (resolve) {
                    base.setPreviewInboxQueue(questions)
                    frames(6)
                }
            }
        }
    }

    // ---- 3. The composer during tool calls ----

    @Test
    fun fiftyToolCallsLeaveTheComposerAndTheHangulAlone() {
        val client = RunningClient(snapshot(streaming = true).copy(items = items(40).mapIndexed { i, row -> row.copy(isStreaming = i == 0) }))
        screen(client) {
            val keys = keyboard()
            listOf("ㅎ", "하", "한").forEach { keys.setComposingText(it, 1); frames(3) }
            frames(10)
            var section = 0
            var bar = 0
            onThreadComposerSectionComposeForTests = { section += 1 }
            onThreadComposerBarComposeForTests = { bar += 1 }
            repeat(50) { step ->
                val last = System.currentTimeMillis()
                while (System.currentTimeMillis() == last) Thread.onSpinWait() // The view model reads the real clock.
                client.streaming.value += "word "
                ThreadOpenStore.confirmed(key, 1_000L + step)
                client.thread.value = client.thread.value!!.let { it.copy(items = listOf(tool(step)) + it.items, unreadBelowCount = step) }
                val before = captureTarget().scrollBounds
                frames(1)
                assertEquals(before, captureTarget().scrollBounds)
            }
            frames(6)
            assertEquals("Compositions of the composer section and of the composer", 0 to 0, section to bar)
            keys.setComposingText("한글", 1)
            frames(4)
            assertEquals("The syllable was still being composed", "한글", typed())
            keys.commitText("한글", 1)
            frames(4)
            assertEquals("한글", typed())
            assertTrue("Typing does compose the composer, so the count works", bar > 0)
        }
    }

    // ---- 4. Typing and new lines ----

    /** Hangul that is still composed, drags, tool calls, a feed that empties and a draft that is replaced, in any order. */
    @Test
    fun typingScrollingAndNewRowsInAnyOrderDoNotEndTheApp() {
        val failures = mutableListOf<String>()
        var typedSteps = 0
        val places = HashSet<Int?>()
        for (seed in 1..24) {
            val random = Random(seed)
            val log = ArrayDeque<String>()
            val client = RunningClient(running(30))
            try {
                screen(client) {
                    var keys = keyboard()
                    var syllable = 0
                    var n = 0
                    repeat(90) { step ->
                        val op = random.nextInt(14)
                        log.addLast("$step:$op"); if (log.size > 12) log.removeFirst()
                        if (typed().isNotEmpty()) typedSteps++
                        places += topOf("Line 20")
                        when (op) {
                            0, 1, 2 -> { keys.setComposingText(listOf("ㅎ", "하", "한", "한ㄱ", "한그", "한글")[syllable++ % 6], 1) }
                            3 -> keys.commitText(listOf("글 ", "[@Browser](capability:browser) ", "\n", "@파일 ", "/com", "[a](src/main/App.kt) ")[random.nextInt(6)], 1)
                            4 -> keys.deleteSurroundingText(random.nextInt(6), random.nextInt(3))
                            5 -> { val end = random.nextInt(40); keys.setSelection(random.nextInt(40), end) }
                            6 -> keys.setComposingRegion(random.nextInt(20), random.nextInt(20))
                            7, 8 -> {
                                touch(MotionEvent.ACTION_DOWN, 900f)
                                for (move in 1..random.nextInt(2, 9)) {
                                    touch(MotionEvent.ACTION_MOVE, 900f - move * 70f)
                                    if (random.nextBoolean()) keys.setComposingText("한", 1)
                                    if (random.nextBoolean()) frames(1)
                                }
                                touch(MotionEvent.ACTION_UP, 300f)
                            }
                            9 -> { client.streaming.value += "word "; client.thread.value = client.thread.value!!.let { it.copy(items = listOf(tool(1000 + n++)) + it.items) } }
                            10 -> client.thread.value = client.thread.value!!.let { it.copy(items = if (random.nextInt(4) == 0) emptyList() else it.items.drop(random.nextInt(5))) }
                            11 -> drafts.mutate(key) { it.copy(draftText = listOf("", "새 초안", "[@Browser](capability:browser) 보기")[random.nextInt(3)], draftRevision = it.draftRevision + 1) }
                            12 -> keys = keyboard()
                            13 -> keys.finishComposingText()
                        }
                        if (random.nextInt(3) > 0) frames(random.nextInt(1, 4))
                    }
                    frames(20)
                }
            } catch (error: Throwable) {
                failures += "seed $seed after $log: " + error.stackTraceToString().lines().take(14).joinToString("\n")
            }
        }
        assertTrue(failures.size.toString() + " of 24\n" + failures.take(4).joinToString("\n\n"), failures.isEmpty())
        assertTrue("The run typed ($typedSteps steps) and scrolled (${places.size} places)", typedSteps > 1_000 && places.size > 5)
    }

    // ---- Harness ----

    private fun stage(content: @Composable () -> Unit, verify: Stage.() -> Unit) {
        // As a phone in the hand. With a keyboard Compose gives the first control on screen the focus, and the list scrolls to show it.
        InstrumentationRegistry.getInstrumentation().setInTouchMode(true)
        val activity = Robolectric.buildActivity(MainActivity::class.java).setup()
        var root: RootForTest? = null
        var scope: CoroutineScope? = null
        try {
            activity.get().setContent {
                root = LocalView.current as RootForTest
                scope = rememberCoroutineScope()
                GoatNativeTheme {
                    CompositionLocalProvider(LocalThreadProjectionDispatcher provides Dispatchers.Main.immediate, LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()), content = content)
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            Stage(requireNotNull(root), requireNotNull(scope)).apply { frames(20) }.verify()
        } finally {
            activity.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private class Stage(private val root: RootForTest, private val scope: CoroutineScope) {
        val window: View get() = (root as View).rootView
        fun captureTarget() = buildList<ScrollCaptureTarget> {
            window.dispatchScrollCaptureSearch(Rect(0, 0, window.width, window.height), Point()) { add(it) }
        }.single().apply {
            callback.onScrollCaptureSearch(CancellationSignal()) { scrollBounds = requireNotNull(it).also { r -> check(!r.isEmpty) } }
        }

        fun frames(count: Int) { sample(count) {} }

        /**
         * Reads what each frame draws. Composition runs first, then layout, then this. Work that effects do after the frame shows only
         * in the next one, as on a phone.
         */
        fun <T> sample(count: Int, read: () -> T): List<T> = buildList {
            repeat(count) {
                Snapshot.sendApplyNotifications()
                shadowOf(Looper.getMainLooper()).idle()
                Choreographer.getInstance().postFrameCallback {
                    root.measureAndLayoutForTest()
                    add(read())
                    Snapshot.sendApplyNotifications()
                }
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
                check(size == it + 1) { "Frame $it was not drawn" }
            }
        }

        fun LazyListState.scrollTo(index: Int) { scope.launch { scrollToItem(index) }; frames(6) }
        fun launch(block: suspend CoroutineScope.() -> Unit) { scope.launch(block = block) }

        /** A finger that stays on the screen until [Drag.release]. */
        fun LazyListState.drag(block: Drag.() -> Unit) { frames(1); dragNow { frames(2); block() } }

        /** The finger comes down between two frames. */
        fun LazyListState.dragNow(block: Drag.() -> Unit) {
            val lifted = CompletableDeferred<Unit>()
            var fingers: ScrollScope? = null
            scope.launch { scroll(MutatePriority.UserInput) { fingers = this; lifted.await() } }
            shadowOf(Looper.getMainLooper()).idle()
            Drag(requireNotNull(fingers), lifted).block()
            lifted.complete(Unit)
            frames(2)
        }

        class Drag(private val fingers: ScrollScope, private val lifted: CompletableDeferred<Unit>) {
            fun scrollBy(pixels: Float) { fingers.scrollBy(pixels) }
            fun release() { lifted.complete(Unit) }
        }

        private var downAt = 0L
        fun touch(action: Int, y: Float) {
            val now = SystemClock.uptimeMillis()
            if (action == MotionEvent.ACTION_DOWN) downAt = now
            val event = MotionEvent.obtain(downAt, now, action, 300f, y, 0).apply { source = InputDevice.SOURCE_TOUCHSCREEN }
            (root as View).dispatchTouchEvent(event)
            event.recycle()
        }

        private fun nodes(): List<SemanticsNode> {
            fun walk(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::walk)
            return walk(root.semanticsOwner.unmergedRootSemanticsNode)
        }
        private fun SemanticsNode.words() = config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        private fun field() = nodes().last { it.config.getOrNull(SemanticsActions.SetText) != null }

        fun has(text: String) = nodes().any { text in it.words() }
        fun topOf(text: String): Int? = nodes().firstOrNull { text in it.words() }?.positionInRoot?.y?.toInt()

        fun press(vararg labels: String) {
            val all = nodes()
            val node = all.lastOrNull { n -> n.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it in labels } }
            var target: SemanticsNode? = node ?: error("None of " + labels.toList() + " in " + all.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() })
            while (target != null && target.config.getOrNull(SemanticsActions.OnClick) == null) target = target.parent
            requireNotNull(target).config[SemanticsActions.OnClick].action!!.invoke()
        }

        fun keyboard(): InputConnection {
            field().config[SemanticsActions.RequestFocus].action!!.invoke()
            frames(4)
            return requireNotNull((root as View).onCreateInputConnection(EditorInfo())) { "The composer has no input session" }
        }

        fun typed() = field().config[SemanticsProperties.EditableText].text
        fun room() = nodes().first { it.config.getOrNull(SemanticsProperties.TestTag) == "room" }.size.height
    }
}
