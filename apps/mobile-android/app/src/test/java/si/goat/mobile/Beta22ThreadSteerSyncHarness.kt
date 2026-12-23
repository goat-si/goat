package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.resetMain
import org.json.JSONObject
import org.junit.After
import org.junit.Before
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadCardStateStore
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadChromeDestinations
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** What the thread tests of lane B22-A5 share: a computer with scripted answers, the real client and a mounted screen. */
@OptIn(ExperimentalCoroutinesApi::class)
abstract class Beta22ThreadSteerSyncHarness {
    protected val env = "host-mac-lan"
    protected val rawThread = "thread-m3b"
    protected val key = HostScopedThreadId.format(env, rawThread)

    @Before
    fun setUp() {
        Dispatchers.resetMain()
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
        ServerQueueAndHoldStore.clearAllForTests()
        ThreadLogFactsStore.clearAllForTests()
        ThreadCardStateStore.remove(key)
    }

    /** Compose keeps one dispatcher per class loader; work left on the looper between tests would leave it stuck. */
    @After
    fun drainLooper() {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
    }


    internal fun snapshot(
        outbox: List<OutboxMessageItem> = emptyList(), models: List<ComposerModelOption> = emptyList(),
        selection: ComposerSelection = ComposerSelection(), approvals: List<PendingApproval> = emptyList(),
        more: Boolean = false, streaming: Boolean = false,
    ) = ThreadDetailSnapshot(
        threadId = key, title = "Steer", environmentName = "Mac", modelLabel = "", isStreaming = streaming,
        items = listOf(ThreadFeedItem("m1", ThreadMessageKind.USER, "You", "First", "now", runId = "r0", createdAtEpochMs = 1)).takeIf { outbox.isEmpty() }.orEmpty(),
        outbox = outbox, availableModels = models, composerSelection = selection, pendingApprovals = approvals, hasMoreHistory = more,
        hasLoadedHistory = true,
    )

    /** The real client over a bridge that records what it sends. */
    internal fun liveClient(bridge: FakeNativeClientBridge, dispatcher: kotlinx.coroutines.CoroutineDispatcher): LiveGoatCoreClient {
        val store = object : SecureSecretStore {
            private val data = HashMap<String, String>()
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
            override fun remove(key: String) = data.remove(key) != null
            override fun contains(key: String) = key in data
        }
        CutoverPairedMachineStore(store).savePairedMachines(listOf(CutoverPairedMachineRecord(
            environmentId = HUB, label = "Mac Studio", nodeId = "pennode".padEnd(26, 'a'), remoteNoisePubB64 = "a".repeat(43), deviceId = "dev-hub",
            relays = listOf("wss://relay.example.com"), direct = emptyList(), routeKind = ConnectionRouteKind.PEN_RELAY, phoneKeyRef = null,
        )))
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, secretStore = store, ioDispatcher = dispatcher)
        connect(bridge, epoch = 1)
        return client
    }

    internal fun connect(bridge: FakeNativeClientBridge, epoch: Long) {
        val socket = bridge.openedManagedSockets.last { it.first == HUB }.second.socketId
        bridge.emitChange(NativeClientChange(
            revision = epoch * 10, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = HUB, socketId = socket, attachmentEpoch = epoch, connected = true,
        ))
        bridge.emitInboundFrame(HUB, socket, """{"type":"phone_hello","environmentId":"$HUB","label":"Mac Studio"}""")
    }

    /** One computer whose connection and answers a test decides. [answer] gives the raw result, or null for a refusal. */
    internal class HostClient(
        thread: ThreadDetailSnapshot? = null,
        online: Boolean = true,
        private val comesBack: Boolean = true,
        private val older: suspend () -> CoreActionResult = { CoreActionResult.Accepted },
        private val answer: suspend (method: String) -> String? = { null },
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base, LiveViewHostRpc {
        val connection = mutableListOf<String>()
        val calls = mutableListOf<Pair<String, JSONObject>>()
        val sent = mutableListOf<String>()
        private val threadFlow = thread?.let { MutableStateFlow<ThreadDetailSnapshot?>(it) }
        private val shell = MutableStateFlow(hosts(base.workspace.value, online))
        override val workspace: StateFlow<WorkspaceSnapshot> = shell

        fun know(threads: List<si.goat.mobile.core.models.ThreadSummary>) { shell.value = shell.value.copy(threads = threads) }

        private fun hosts(from: WorkspaceSnapshot, online: Boolean) = from.copy(
            isOffline = !online, hosts = from.hosts.map { if (it.id == "host-mac-lan") it.copy(isOnline = online) else it },
        )

        /** Names the computer, as the live client does. */
        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
        override fun observeThread(threadId: String) = threadFlow ?: base.observeThread("thread-m3b")
        override suspend fun loadOlderThreadHistory(threadId: String) = older()
        override suspend fun disconnectHost(hostId: String): CoreActionResult {
            connection += "disconnect"
            shell.value = hosts(shell.value, online = false)
            return CoreActionResult.Accepted
        }
        override suspend fun reconnectNewTaskEnvironment(environmentId: String): CoreActionResult {
            connection += "reconnect"
            if (comesBack) shell.value = hosts(shell.value, online = true)
            return CoreActionResult.Accepted
        }
        override suspend fun sendMessageWithOptions(
            threadId: String, text: String, selection: ComposerSelection, attachments: List<si.goat.mobile.features.threads.ComposerAttachment>,
        ): CoreActionResult { sent += text; return CoreActionResult.Accepted }
        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        ): CoreValueResult<String> {
            calls += method to params
            return answer(method)?.let { CoreValueResult.Success(it) } ?: if (method == "stop_computer_use" || method == "resolve_request") {
                CoreValueResult.Success("{}")
            } else {
                CoreValueResult.Failure("Not scripted: $method")
            }
        }
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    internal fun mounted(
        client: GoatCoreClient, drafts: ThreadDraftStore = ThreadDraftStore(persistence = null),
        destinations: ThreadChromeDestinations? = null, verify: Screen.() -> Unit,
    ) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        var root: RootForTest? = null
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme {
                    CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) {
                        ThreadDetailScreen(
                            threadId = rawThread, coreClient = client, onNavigateBack = null, draftStore = drafts,
                            threadRef = GoatThreadRef(env, rawThread), destinations = destinations,
                        )
                    }
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            Screen(requireNotNull(root)).apply { idle() }.verify()
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    internal class Screen(private val root: RootForTest) {
        fun idle() = repeat(6) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            root.measureAndLayoutForTest() // Nothing is drawn here, and a change inside a list waits for the next drawing.
        }

        private fun roots(view: View?, out: MutableList<RootForTest>) {
            if (view is RootForTest) out += view
            if (view is ViewGroup) for (i in 0 until view.childCount) roots(view.getChildAt(i), out)
        }

        /** Every window of the app. A menu is one of its own and no dialog. */
        private fun popups(): List<View> {
            val global = Class.forName("android.view.WindowManagerGlobal")
            val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(global.getMethod("getInstance").invoke(null)) as List<*>
            return views.filterIsInstance<View>().filter { it.isAttachedToWindow && it.javaClass.name.contains("Popup") }
        }

        private fun nodes(): List<SemanticsNode> {
            fun walk(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::walk)
            val all = mutableListOf(root)
            ShadowDialog.getShownDialogs().filter { it.isShowing }.forEach { roots(it.window?.decorView, all) }
            popups().forEach { roots(it, all) }
            return all.distinct().flatMap { walk(it.semanticsOwner.rootSemanticsNode) }
        }

        private fun texts(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        fun shown(): List<String> = nodes().flatMap(::texts)

        /** What the text fields draw, after their visual transformation. */
        fun fieldTexts(): List<String> = nodes().mapNotNull { node ->
            if (node.config.getOrNull(SemanticsActions.SetText) == null) return@mapNotNull null
            val layouts = mutableListOf<androidx.compose.ui.text.TextLayoutResult>()
            node.config.getOrNull(SemanticsActions.GetTextLayoutResult)?.action?.invoke(layouts)
            layouts.firstOrNull()?.layoutInput?.text?.text
        }
        /** Types [text] into the first field and puts the caret at [caret], as a tap into the words does. */
        fun edit(text: String, caret: Int) {
            fun field() = requireNotNull(nodes().firstOrNull { it.config.getOrNull(SemanticsActions.SetText) != null }) { "No field" }
            field().config[SemanticsActions.SetText].action?.invoke(androidx.compose.ui.text.AnnotatedString(text))
            idle()
            field().config[SemanticsActions.SetSelection].action?.invoke(caret, caret, false)
            idle()
        }
        fun find(text: String): SemanticsNode? = nodes().firstOrNull { text in texts(it) }
        fun findContaining(text: String): SemanticsNode? = nodes().firstOrNull { node -> texts(node).any { text in it } }

        fun click(text: String) {
            var node: SemanticsNode? = requireNotNull(find(text)) { "No '$text'" }
            while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
            requireNotNull(node) { "'$text' is not clickable" }.config[SemanticsActions.OnClick].action?.invoke()
            idle()
        }
    }

    protected companion object {
        const val HUB = "env-hub"
    }
}
