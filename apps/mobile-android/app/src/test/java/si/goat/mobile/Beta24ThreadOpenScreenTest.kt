package si.goat.mobile

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadCardStateStore
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.detail.LocalThreadProjectionDispatcher
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadLinkClock
import si.goat.mobile.features.threads.detail.ThreadLoadProblem
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadOpenStore
import si.goat.mobile.features.threads.detail.SlowLinkSource
import si.goat.mobile.features.threads.detail.ThreadSyncStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Android Beta .24 lane A1: the whole thread screen in the states of blueprint 4.1. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-rUS-w411dp-h891dp-xhdpi")
class Beta24ThreadOpenScreenTest {
    private val env = "host-mac-lan"
    private val raw = "thread-m3b"
    private val key = HostScopedThreadId.format(env, raw)
    private val loads = mutableListOf<Job>()

    /** One thread whose messages and connection the test decides. */
    private inner class Client(first: ThreadDetailSnapshot, private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, SlowLinkSource {
        val isSlow = MutableStateFlow(false)
        override fun observeSlowLink(environmentId: String) = isSlow
        val thread = MutableStateFlow<ThreadDetailSnapshot?>(first)
        val shell = MutableStateFlow(base.workspace.value.let { now ->
            now.copy(
                connectionState = CoreConnectionState.Connected(env, MACHINE, "LAN"),
                threads = now.threads.map { if (HostScopedThreadId.parse(it.id).threadId == raw) it.copy(title = TITLE, environmentName = MACHINE) else it },
                hosts = now.hosts.map { if (it.id == env) it.copy(name = MACHINE, isOnline = true, isActive = true) else it.copy(isActive = false) },
            )
        })
        var asked = 0
        override val workspace: StateFlow<WorkspaceSnapshot> = shell
        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> { asked += 1; return thread }

        fun goOffline(forMs: Long) {
            shell.value = shell.value.copy(
                connectionState = CoreConnectionState.Disconnected, isOffline = true,
                hosts = shell.value.hosts.map { if (it.id == env) it.copy(isOnline = false) else it },
            )
            thread.value = thread.value?.copy(isOffline = true)
            ThreadLinkClock.note(shell.value.hosts.filter { it.id == env }, System.currentTimeMillis() - forMs)
        }
    }

    @Before
    @After
    fun reset() {
        loads.forEach { it.cancel() }
        ThreadOpenStore.clearForTests()
        ThreadLinkClock.clearForTests()
        ServerQueueAndHoldStore.clearAllForTests()
        ThreadLogFactsStore.clearAllForTests()
        ThreadCardStateStore.remove(key)
        shadowOf(Looper.getMainLooper()).idle()
    }

    // ---- The states ----

    @Test
    fun state1_savedMessagesShowAtOnceAndNothingElseIsSaid() = screen({ Client(messages()).also { savedAt(minutesAgo = 12); load() } }, waitMs = 300) {
        assertShown("The build is green again")
        assertShown(TITLE)
        assertNull("Default is silence", byTag("thread_open_notice"))
        for (word in listOf("Loading", "Syncing")) assertNothingSays(word)
    }

    @Test
    fun state2_withoutSavedMessagesTheRealTitleStandsOverASkeleton() = screen({ Client(empty()).also { load() } }, waitMs = 700, awaitSkeleton = true) {
        assertShown(TITLE)
        assertShown("Loading messages…")
        assertNotNull(byTag("thread_open_skeleton"))
        assertNothingSays("Slow")
    }

    @Test
    fun state4_aSlowConnectionSaysSoAndKeepsTheMessages() = screen({ Client(messages()).also { savedAt(12); load(); it.isSlow.value = true } }, waitMs = 1_000) {
        assertShown("The build is green again")
        assertShown("Slow connection · Showing saved messages")
        assertShown("Slow connection")
        assertNothingSays("ffline")
        val retry = requireNotNull(byTag("thread_open_retry")) { "A slow thread can be asked for again" }
        assertTrue("${retry.size}", retry.size.height >= 48 * density && retry.size.width >= 48 * density)
    }

    /** The words the owner saw over messages that were complete and live. */
    @Test
    fun state4_aLongSyncOverAConnectionThatWorksIsNotCalledSlow() = screen({ Client(messages()).also { savedAt(12); load() } }, waitMs = 9_000) {
        assertShown("The build is green again")
        assertNothingSays("Slow")
    }

    @Test
    fun state4_aSlowFirstLoadHasOneCaption() = screen({ Client(empty()).also { load(); it.isSlow.value = true } }, waitMs = 1_000, awaitSkeleton = true) {
        assertShown("Slow connection. Still loading.")
        assertNothingSays("ffline")
    }

    @Test
    fun state5_aFailedRefreshKeepsEverythingAndOffersRetry() = screen({
        Client(messages()).also { savedAt(12); ThreadOpenStore.failed(key, ThreadLoadProblem.NO_ANSWER, RAW_ERROR) }
    }) {
        assertShown("The build is green again")
        assertShown("Couldn't update · Saved 12 min ago")
        assertShown("goat · $MACHINE", partly = true)
        assertNoRawText()
        val retry = requireNotNull(byTag("thread_open_retry"))
        assertTrue("${retry.size}", retry.size.height >= 48 * density && retry.size.width >= 48 * density)
        assertEquals(listOf("Retry loading messages"), retry.config.getOrNull(SemanticsProperties.ContentDescription))
        val before = client.asked
        retry.config[SemanticsActions.OnClick].action?.invoke()
        idle(300)
        assertTrue("Retry asks for the thread again", client.asked > before)
    }

    @Test
    fun state6_offlineNamesTheComputerAndKeepsTheMessages() = screen({
        Client(messages()).also { savedAt(180); it.goOffline(forMs = 60_000) }
    }) {
        assertShown("The build is green again")
        assertShown("$MACHINE is offline · Saved 3 h ago")
        assertShown("$MACHINE · Offline")
    }

    @Test
    fun state6_offlineWithNothingSavedSaysWhenItLoads() = screen({ Client(empty()).also { it.goOffline(forMs = 60_000) } }) {
        assertShown("No saved messages on this device. They load when $MACHINE is back online.")
        assertShown("Retry")
    }

    @Test
    fun state7_aColdFailureIsPlainAndKeepsTheReasonBehindCopy() = screen({
        Client(empty()).also { ThreadOpenStore.failed(key, ThreadLoadProblem.NO_ANSWER, RAW_ERROR) }
    }) {
        assertShown("Couldn't load messages")
        assertShown("The connection is slow or $MACHINE didn't answer.")
        assertShown(TITLE)
        assertNoRawText()
        assertNothingSays("ffline")
        click("Copy details")
        val clipboard = RuntimeEnvironment.getApplication().getSystemService(android.content.ClipboardManager::class.java)
        assertEquals(RAW_ERROR, clipboard.primaryClip?.getItemAt(0)?.text?.toString())
    }

    @Test
    fun aSavedApprovalShowsAndCannotBeAnsweredYet() = screen({
        Client(messages().copy(pendingApprovals = listOf(PendingApproval("req-1", ProviderRequestKind.COMMAND, detail = "cargo test")))).also { savedAt(12); load() }
    }) {
        assertShown("Checking the latest status…")
        assertShown("cargo test")
        val labels = listOf("Allow once", "Allow session", "Decline")
        val buttons = labels.map(::button)
        assertNothingSays("Decline with feedback")
        assertTrue("$buttons", buttons.all { it.config.getOrNull(SemanticsProperties.Disabled) != null })
        ThreadOpenStore.confirmed(key, System.currentTimeMillis())
        idle(300)
        assertNothingSays("Checking the latest")
        assertNull("Confirmed, it can be answered", button(labels.first()).config.getOrNull(SemanticsProperties.Disabled))
    }

    // ---- What must never happen ----

    @Test
    fun aFailureLeavesTheReaderWhereTheyWere() {
        val many = messages().copy(items = (40 downTo 1).map { row("m$it", if (it % 2 == 0) ThreadMessageKind.ASSISTANT else ThreadMessageKind.USER, "Message number $it") })
        screen({ Client(many).also { savedAt(12); load() } }) {
            val list = nodes().first { it.config.getOrNull(SemanticsActions.ScrollBy) != null && it.size.height > 400 * density }
            list.config[SemanticsActions.ScrollBy].action?.invoke(0f, 900f)
            idle(400)
            val before = positions()
            assertTrue("Scrolled up: $before", before.isNotEmpty() && before.keys.none { it == "Message number 40" })
            loads.forEach { it.cancel() }
            ThreadOpenStore.failed(key, ThreadLoadProblem.NO_ANSWER, RAW_ERROR)
            idle(1_000)
            val after = positions()
            val moved = before.keys.intersect(after.keys).map { after.getValue(it) - before.getValue(it) }.toSet()
            assertNotNull(byTag("thread_open_notice"))
            assertTrue("The same messages stay on screen: $before $after", before.keys.intersect(after.keys).size >= before.size - 1)
            assertTrue("They move together, by the height of the notice at most: $moved", moved.all { kotlin.math.abs(it) <= 60 * density })
        }
    }

    @Test
    fun aMessageOnThisPhoneSaysWhatItWaitsFor() {
        fun waiting(id: String, status: OutboxStatus) = OutboxMessageItem(id, key, "Text $id", status = status)
        screen({ Client(messages().copy(outbox = listOf(waiting("outbox-a", OutboxStatus.QUEUED), waiting("outbox-b", OutboxStatus.SENDING)))) }) {
            assertShown("Waiting for connection")
            assertShown("Sending…")
        }
    }

    @Test
    fun aThreadThatIsGoneOffersNoRetryAndTakesNoMessage() = screen({
        Client(empty()).also { ThreadOpenStore.failed(key, ThreadLoadProblem.DELETED, "thread_not_found") }
    }) {
        assertShown("This thread was deleted or is no longer available.")
        assertNothingSays("Retry")
    }

    // ---- Harness ----

    private fun screen(client: () -> Client, waitMs: Long = 400, awaitSkeleton: Boolean = false, check: Shown.() -> Unit) {
        val shownClient = client()
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalThreadProjectionDispatcher provides Dispatchers.Main.immediate, LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})) {
                        ThreadDetailScreen(
                            threadId = raw, coreClient = shownClient, onNavigateBack = {}, draftStore = ThreadDraftStore(persistence = null),
                            threadRef = GoatThreadRef(env, raw), destinations = null,
                        )
                    }
                }
            }
            Shown(controller.get().window.decorView, shownClient).apply {
                idle(waitMs)
                if (awaitSkeleton) awaitTag("thread_open_skeleton")
                draw() // What just came has no size before this.
                check()
            }
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        }
    }

    private class Shown(private val root: View, val client: Client) {
        val density = root.resources.displayMetrics.density

        fun idle(ms: Long) = repeat((ms / 100).toInt().coerceAtLeast(1)) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100)) }

        /** A delay inside a composition runs on the real clock here, unlike the ones of the view model. */
        fun awaitTag(tag: String) {
            val end = System.nanoTime() + 10_000_000_000L
            var frame = 0L
            while (byTag(tag) == null && System.nanoTime() < end) {
                // Both clocks move together, or a fast machine would run past the four seconds of a slow load.
                if (System.nanoTime() - frame < 16_000_000L) continue
                frame = System.nanoTime()
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
            }
            assertNotNull(tag, byTag(tag))
            idle(300) // Its fade.
        }

        fun nodes(): List<SemanticsNode> {
            val owners = mutableListOf<RootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) owners += view
                if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
            walk(root)
            fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
            return owners.flatMap { all(it.semanticsOwner.unmergedRootSemanticsNode) }
        }

        fun texts(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        private fun words() = nodes().flatMap(::texts)
        fun byTag(tag: String) = nodes().firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
        fun assertShown(text: String, partly: Boolean = false) = assertTrue("'$text' is not in ${words()}", words().any { if (partly) text in it else it == text })
        fun assertNothingSays(vararg parts: String) = assertTrue("${parts.toList()} in ${words()}", words().none { word -> parts.any { it in word } })
        fun assertNoRawText() = assertNothingSays("read_page", "timed out", "Request", "Exception")
        fun positions() = nodes().flatMap { node -> texts(node).filter { it.startsWith("Message number") }.map { it to node.boundsInRoot.top } }.toMap()

        /** The control that holds [text]. */
        fun button(text: String): SemanticsNode {
            var node: SemanticsNode? = nodes().first { text in texts(it) }
            while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
            return requireNotNull(node)
        }

        fun click(text: String) {
            button(text).config[SemanticsActions.OnClick].action?.invoke()
            idle(200)
        }

        fun draw(): Bitmap = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888).also { root.draw(Canvas(it)) }
    }

    private fun savedAt(minutesAgo: Int) = ThreadOpenStore.showsSaved(key, System.currentTimeMillis() - minutesAgo * 60_000L)
    private fun load() { loads += ThreadSyncStore.launchTracked(CoroutineScope(Dispatchers.Unconfined), key) { awaitCancellation() } }

    private fun row(id: String, kind: ThreadMessageKind, text: String) =
        ThreadFeedItem(id, kind, "", text, "10:24", runId = "r1", seq = id.filter(Char::isDigit).toLong(), createdAtEpochMs = 1_797_768_000_000L)

    private fun empty() = messages().copy(items = emptyList(), runBoundaries = emptyList(), hasLoadedHistory = false)
    private fun messages() = ThreadDetailSnapshot(
        threadId = key, title = "Thread", environmentName = MACHINE, projectName = "goat", modelLabel = "", isStreaming = false,
        items = listOf(
            row("m4", ThreadMessageKind.ASSISTANT, "The build is green again"),
            row("m3", ThreadMessageKind.USER, "Run the tests once more, please."),
            row("m2", ThreadMessageKind.ASSISTANT, "I fixed the reconnect test. It waited for a frame that never came, because the fake host closed the socket first."),
            row("m1", ThreadMessageKind.USER, "Why does the reconnect test fail on CI?"),
        ),
        runBoundaries = listOf(ThreadRunBoundary("r1", 1_797_767_900_000L, 1_797_768_000_000L)), hasLoadedHistory = true,
    )

    private companion object {
        const val MACHINE = "Mac Studio"
        const val TITLE = "Fix the flaky reconnect test"
        const val RAW_ERROR = "Request 'read_page' timed out."
    }
}
