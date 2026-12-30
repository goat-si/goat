package si.goat.mobile.features.threads.detail

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.core.ffi.RustSideChatState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadSideChat
import si.goat.mobile.features.threads.ThreadSideChats
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Thread detail screen side-chats navigation and urgent-stop priority over side chats. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-rUS-w411dp-h891dp-xhdpi")
class ThreadSideChatsScreenTest {
    private val env = "host-mac-lan"
    private val raw = "thread-m3b"
    private val key = HostScopedThreadId.format(env, raw)

    private inner class Client(base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, ThreadExtendedActionsClient {
        private val chats = MutableStateFlow(
            ThreadSideChats(
                listOf(
                    chat("s2", "Is two seconds long enough?", "Yes. The slowest reconnect took **1.4 s**.", RustSideChatState.NEW_ANSWER),
                    chat("s1", "Which file holds the retry window?", "`src/pairing.ts` holds it.", RustSideChatState.IDLE),
                ),
                RustSideChatState.NEW_ANSWER,
            ),
        )
        private val shell = MutableStateFlow(base.workspace.value.let { now ->
            now.copy(
                connectionState = CoreConnectionState.Connected(env, "Studio", "LAN"),
                threads = now.threads.map { if (HostScopedThreadId.parse(it.id).threadId == raw) it.copy(title = "Fix the reconnect test", environmentName = "Studio") else it },
                hosts = now.hosts.map { if (it.id == env) it.copy(name = "Studio", isOnline = true, isActive = true) else it.copy(isActive = false) },
            )
        })
        private val thread = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = key, title = "Thread", environmentName = "Studio", projectName = "goat", modelLabel = "", isStreaming = false,
                items = listOf(
                    row("m2", ThreadMessageKind.ASSISTANT, "I fixed the reconnect test. The fake host closed the socket too early."),
                    row("m1", ThreadMessageKind.USER, "Fix the reconnect test, please."),
                ),
            ),
        )
        val picked = mutableListOf<String>()
        override val workspace: StateFlow<WorkspaceSnapshot> = shell
        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = thread
        override fun sideChats(threadId: String): Flow<ThreadSideChats> = chats
        override fun noteOpenedSideChat(threadId: String, sideChatId: String) { picked += "$threadId > $sideChatId" }
    }

    private fun chat(id: String, title: String, answer: String, state: RustSideChatState) = ThreadSideChat(
        ThreadSummary(HostScopedThreadId.format(env, id), title, projectName = "goat", environmentName = "Studio", updatedRelativeLabel = "", lastMessagePreview = answer), state,
    )

    private fun row(id: String, kind: ThreadMessageKind, text: String) =
        ThreadFeedItem(id, kind, "", text, "10:24", runId = "r1", seq = id.drop(1).toLong(), createdAtEpochMs = 1_797_768_000_000L)

    @Test
    fun theLineLeadsToEachSideChatInLightAndDark() {
        val client = Client()
        val state = GoatNavigationState()
        val navigator = GoatNavigator(
            state, GoatDestinationRegistry().apply { register(GoatRouteName.Thread) {} }, onUnregisteredRoute = {},
        )
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalThreadProjectionDispatcher provides Dispatchers.Main.immediate, LocalGoatNavigator provides navigator) {
                        ThreadDetailScreen(
                            threadId = raw, coreClient = client, onNavigateBack = {}, draftStore = ThreadDraftStore(persistence = null),
                            threadRef = GoatThreadRef(env, raw), destinations = null,
                        )
                    }
                }
            }
            val screen = controller.get().window.decorView
            idle(600)
            click(screen, "Side chats: 2 · New answer")
            idle(900)
            val sheet = ShadowDialog.getLatestDialog().window!!.decorView
            click(sheet, "Which file holds the retry window?")
            idle(400)
            assertEquals(listOf("$key > $env::s1"), client.picked)
            assertEquals(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(env, "s1"))), state.stack.last().route)
        } finally {
            controller.pause().stop().destroy()
            idle(300)
        }
    }

    /** When the agent uses the computer, the urgent emergency stop takes priority over side chats. */
    @Test
    @Config(qualifiers = "en-rUS-w320dp-h640dp-xhdpi", fontScale = 2f)
    fun withTheLargestTextAnUrgentStopAndTheWorkComeFirst() {
        val activity = ThreadLiveActivity(computerUse = ThreadComputerUse.Active())
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val goal = ThreadGoal("Ship the beta", "active", tokensUsed = 12_000, tokenBudget = 50_000, timeUsedSeconds = 3_900, checks = 2)
            val chats = ThreadSideChats(listOf("s1", "s2").map { chat(it, it, "", RustSideChatState.NEW_ANSWER) }, RustSideChatState.NEW_ANSWER)
            val task = ThreadBackgroundTask("p1", "npm run dev", isSubagent = false)
            controller.get().setContent {
                GoatNativeTheme(darkTheme = false) {
                    Box(Modifier.background(GoatTheme.colors.screen).padding(vertical = 16.dp)) {
                        ThreadStatusLine(
                            ThreadStatusLineState(goal, isWorking = true, ThreadRunningWork(background = listOf(task))), isStopping = false, canStop = true,
                            onOpen = {}, onStop = {}, activity = activity, sideChats = chats,
                        )
                    }
                }
            }
            val root = controller.get().window.decorView
            idle(300)
            val allNodes = nodes(root)
            assertTrue(allNodes.any { it.config.getOrNull(SemanticsProperties.TestTag) == "thread_status_line_emergency_stop" })
            assertEquals(false, allNodes.any { it.config.getOrNull(SemanticsProperties.TestTag) == "thread_side_chats" })
        } finally {
            controller.pause().stop().destroy()
            idle(300)
        }
    }

    private fun idle(ms: Long) = repeat((ms / 100).toInt()) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100)) }

    private fun click(root: View, text: String) {
        fun shows(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == text } ||
            text in node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        val all = nodes(root)
        var node = all.firstOrNull(::shows)
        assertTrue("'$text' is not in ${all.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }}", node != null)
        while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
        requireNotNull(node).config[SemanticsActions.OnClick].action?.invoke()
    }

    private fun nodes(root: View): List<SemanticsNode> {
        fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
        fun walk(view: View): List<SemanticsNode> = (if (view is ViewRootForTest) all(view.semanticsOwner.unmergedRootSemanticsNode) else emptyList()) +
            if (view is ViewGroup) (0 until view.childCount).flatMap { walk(view.getChildAt(it)) } else emptyList()
        return walk(root)
    }
}
