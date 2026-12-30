package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONObject
import org.junit.After
import org.junit.Before
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.detail.LocalThreadProjectionDispatcher
import si.goat.mobile.features.threads.detail.LocalThreadBranchControls
import si.goat.mobile.features.threads.detail.ThreadBranchController
import si.goat.mobile.features.threads.detail.ThreadBranchHostStore
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** A thread with scripted log lines, a computer that records what it is asked, and mounted branch controls. */
abstract class Beta23BranchingHarness : Beta22ThreadSteerSyncHarness() {
    protected val hub = "env-studio"
    protected val feedback = mutableListOf<String>()
    protected val opened = mutableListOf<String>()
    internal val drafts = ThreadDraftStore(persistence = null)
    private val scopes = mutableListOf<CoroutineScope>()

    @Before
    fun forgetHosts() = ThreadBranchHostStore.clearForTests()

    @After
    fun endControllers() {
        scopes.forEach { it.cancel() }
        ThreadBranchHostStore.clearForTests()
    }

    protected fun accepted(seq: Int, id: String, text: String = id, mode: String = "followup", from: String = "user", extra: String = "") =
        """{"seq":$seq,"type":"input.accepted","inputId":"$id","text":"$text","mode":"$mode","from":{"kind":"$from"}$extra}"""
    protected fun started(seq: Int, run: String, vararg inputs: String) =
        """{"seq":$seq,"type":"run.started","runId":"$run","inputIds":[${inputs.joinToString(",") { "\"$it\"" }}]}"""
    protected fun delivered(seq: Int, id: String, run: String, how: String, outcome: String = "accepted") =
        """{"seq":$seq,"type":"input.delivered","inputId":"$id","runId":"$run","as":"$how","outcome":"$outcome"}"""
    protected fun answered(seq: Int, run: String) =
        """{"seq":$seq,"type":"item.completed","runId":"$run","item":{"id":"i-$run","type":"assistant_message","text":"Answer $run","status":"completed"}}"""
    protected fun finished(seq: Int, run: String) = """{"seq":$seq,"type":"run.finished","runId":"$run","outcome":"completed"}"""
    protected fun switched(seq: Int, head: String?, before: String? = null) =
        """{"seq":$seq,"type":"branch.switched","activeHeadRunId":${head?.let { "\"$it\"" }}${before?.let { ""","rewoundBeforeRunId":"$it"""" }.orEmpty()}}"""

    /** Two turns, then the second message edited: r1 is followed by r2 and by its newer version r3. */
    protected fun branchedLines() = listOf(
        """{"seq":1,"type":"thread.created"}""",
        accepted(2, "m1", "Build it"), started(3, "r1", "m1"), answered(4, "r1"), finished(5, "r1"),
        accepted(6, "m2", "Use Java"), started(7, "r2", "m2"), answered(8, "r2"), finished(9, "r2"),
        switched(10, "r1", before = "r2"),
        accepted(11, "m3", "Use Kotlin"), started(12, "r3", "m3"), answered(13, "r3"), finished(14, "r3"),
    )

    /** Reads the lines like a page from the host, so the facts and the feed items come from the production parser. */
    internal fun load(lines: List<String>, thread: String = rawThread, streaming: Boolean = false, more: Boolean = false): ThreadDetailSnapshot {
        val page = LiveGoatCoreClientFeedParser.parseThreadPage("""{"threadId":"$thread","hasMore":$more,"lines":[${lines.joinToString(",")}]}""")
        return snapshot(streaming = streaming, more = more).copy(items = page.items, runBoundaries = page.runBoundaries)
    }

    /** Runs what waits on the main thread. The harness keeps its looper paused. */
    protected fun settle() = repeat(4) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50)) }

    protected fun hostStatus(environmentId: String, fields: String = "") {
        HostLiveFeatureFrameBus.dispatch(environmentId, JSONObject("""{"type":"host_status"$fields}"""))
        settle()
    }
    protected val branching = ""","conversationBranching":true"""
    protected val remoteBranching = ""","remoteConversationBranching":true"""

    internal inner class BranchClient(
        thread: ThreadDetailSnapshot,
        relayed: Boolean = false,
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base, LiveViewHostRpc, ThreadExtendedActionsClient {
        val thread = MutableStateFlow<ThreadDetailSnapshot?>(thread)
        val rewinds = mutableListOf<Pair<String, String?>>()
        val rewindIds = mutableListOf<String?>()
        val switches = mutableListOf<String>()
        val forks = mutableListOf<String>()
        val calls = mutableListOf<Triple<String?, String, JSONObject>>()
        val requestIds = mutableListOf<String?>()
        val subscriptions = mutableListOf<String>()
        var older: () -> Unit = {}
        var result: suspend () -> CoreActionResult = { CoreActionResult.Accepted }
        var answer: suspend (method: String, params: JSONObject) -> CoreValueResult<String> = { _, _ -> CoreValueResult.Failure("Not scripted") }
        private val shell = MutableStateFlow(base.workspace.value.let { ws ->
            val own = ws.hosts.first { it.id == env }.copy(isOnline = true)
            ws.copy(isOffline = false, hosts = listOf(own, own.copy(id = hub, name = "Studio")))
        })
        override val workspace: StateFlow<WorkspaceSnapshot> = shell
        override val newTaskCatalog = MutableStateFlow(NewTaskCatalog(
            attached = true,
            environments = listOf(NewTaskEnvironment(
                env, "MacBook", NewTaskConnectionPhase.CONNECTED,
                fleet = if (relayed) NewTaskFleetMachine(hub, NewTaskFleetStatus.ONLINE) else null,
            )),
        ))

        fun setOnline(id: String, online: Boolean) {
            shell.value = shell.value.let { ws -> ws.copy(hosts = ws.hosts.map { if (it.id == id) it.copy(isOnline = online) else it }) }
            settle()
        }

        fun params(method: String) = calls.filter { it.second == method }.map { it.third }

        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
        override fun observeThread(threadId: String) = thread
        override suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult { older(); return CoreActionResult.Accepted }
        override suspend fun forkThreadFromMessage(threadId: String, messageId: String): Pair<CoreActionResult, String?> {
            forks += messageId
            return result().let { it to if (it == CoreActionResult.Accepted) "$env::forked" else null }
        }
        override suspend fun rewindThreadBranch(threadId: String, targetRunId: String, newText: String?, clientRequestId: String?): CoreActionResult {
            rewinds += targetRunId to newText
            rewindIds += clientRequestId
            return result()
        }
        override suspend fun switchThreadBranch(threadId: String, targetRunId: String): CoreActionResult { switches += targetRunId; return result() }
        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        ): CoreValueResult<String> {
            calls += Triple(environmentId, method, params)
            requestIds += clientRequestId
            return answer(method, params)
        }
        override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String {
            subscriptions += "+$topic@$environmentId"
            return "sub-1"
        }
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) { subscriptions += "-$subId@$environmentId" }
    }

    internal fun controller(client: BranchClient, canOperate: Boolean = true): ThreadBranchController {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate).also(scopes::add)
        return ThreadBranchController(
            coreClient = client, threadKey = key, scope = scope, drafts = drafts, canOperate = MutableStateFlow(canOperate),
            onFeedback = { feedback += it }, text = { RuntimeEnvironment.getApplication().getString(it) },
        ).also { it.onOpenThread = { id -> opened += id }; settle() }
    }

    internal fun shown(controller: ThreadBranchController, content: @Composable () -> Unit, verify: Ui.() -> Unit) =
        shown({ CompositionLocalProvider(LocalThreadBranchControls provides controller, content = content) }, verify)

    internal fun shown(content: @Composable () -> Unit, verify: Ui.() -> Unit) {
        val activity = Robolectric.buildActivity(MainActivity::class.java).setup()
        var root: RootForTest? = null
        try {
            activity.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme {
                    CompositionLocalProvider(LocalThreadProjectionDispatcher provides Dispatchers.Main.immediate, LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()), content = content)
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            Ui(requireNotNull(root)).apply { settle() }.verify()
        } finally {
            activity.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    internal class Ui(private val root: RootForTest) {
        fun settle() = repeat(6) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            root.measureAndLayoutForTest() // Nothing is drawn here, and a change inside a list waits for the next drawing.
        }

        private fun roots(view: View?, out: MutableList<RootForTest>) {
            if (view is RootForTest) out += view
            if (view is ViewGroup) for (i in 0 until view.childCount) roots(view.getChildAt(i), out)
        }

        private fun nodes(): List<SemanticsNode> {
            settle()
            fun walk(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::walk)
            val all = mutableListOf(root)
            // A menu or a dialog has a window of its own.
            WindowInspector.getGlobalWindowViews().forEach { roots(it, all) }
            return all.distinct().flatMap { walk(it.semanticsOwner.rootSemanticsNode) }
        }

        fun texts(): List<String> = nodes().flatMap(::textsOf)
        private fun textsOf(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            listOfNotNull(node.config.getOrNull(SemanticsProperties.StateDescription))

        fun has(text: String) = text in texts()
        fun hasPart(text: String) = texts().any { text in it }

        private fun button(text: String, first: Boolean = false): SemanticsNode {
            val matches = nodes().filter { text in textsOf(it) }
            var node: SemanticsNode? = (if (first) matches.firstOrNull() else matches.lastOrNull()) ?: error("No '$text' in ${texts()}")
            while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
            return requireNotNull(node) { "'$text' cannot be pressed" }
        }

        fun isEnabled(text: String) = button(text).config.getOrNull(SemanticsProperties.Disabled) == null

        /** The feed lists its newest row first, so [first] is the button nearest to the composer. */
        fun press(text: String, first: Boolean = false) {
            check(isEnabled(text)) { "'$text' is disabled" }
            button(text, first).config[SemanticsActions.OnClick].action?.invoke()
            settle()
        }

        fun type(text: String) {
            nodes().last { it.config.getOrNull(SemanticsActions.SetText) != null }.config[SemanticsActions.SetText].action?.invoke(AnnotatedString(text))
            settle()
        }

        fun typed(): String? = nodes().lastOrNull { it.config.getOrNull(SemanticsActions.SetText) != null }
            ?.config?.getOrNull(SemanticsProperties.EditableText)?.text
    }
}
