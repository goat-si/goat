package si.goat.mobile

import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import org.json.JSONArray
import org.json.JSONObject
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * The paired computer of the Beta .26 tests. It relays a second one, [REMOTE], and answers a request only when the test lets it.
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal class Beta26Computer private constructor(val bridge: FakeNativeClientBridge, private val scope: TestScope) {
    lateinit var client: LiveGoatCoreClient
        private set
    private val sockets = HashMap<String, String>()
    val pages = HashMap<String, String>()
    val http = HashMap<String, (JSONObject?) -> Pair<Int, String>>()
    val posts = ArrayList<Pair<String, JSONObject>>()
    val answers = HashMap<String, () -> String>()
    private val held = HashSet<String>()
    private val refused = HashMap<String, String?>()
    private val answered = HashSet<String>()

    fun hold(method: String) { held += method }
    fun release(method: String) { held -= method; pump() }
    /** With a [code], as a computer that names the reason. */
    fun refuse(method: String, code: String? = null) { refused[method] = code }
    fun accept(method: String) { refused -= method }

    /** Runs whenever the app asks for the time, which lets a test stop it in the middle of a step. */
    @Volatile var onClock: () -> Unit = {}

    /** A frame on a thread of its own, as frames of a second socket come. */
    fun emitFromAnotherThread(frame: JSONObject, env: String = ENV): Thread {
        val socket = sockets.getValue(env)
        return kotlin.concurrent.thread { bridge.emitInboundFrame(env, socket, frame.toString()) }
    }

    /** The queues between the socket and the app, as in the real bridge. Null: every frame arrives at once. */
    private var queues: UniFFIPenSocketProxy.Dispatcher? = null
    private val queued = ArrayDeque<Runnable>()

    /** From now on frames of [ENV] wait in the queues of the real bridge until [deliver]. */
    fun holdFrames() {
        queues = UniFFIPenSocketProxy.Dispatcher(
            environmentId = ENV, callbackExecutor = UniFFIPenSocketProxy.PerKeySerializingExecutor({ queued += it }), onAttach = { _, _ -> 1L },
            onIngest = { _, _, _, _ -> }, onSendRaw = { _, _ -> }, onClosed = { _, _, _, _, _, _ -> },
            onInboundFrame = { socketId, text -> bridge.emitInboundFrame(ENV, socketId, text) },
        )
    }

    fun deliver() {
        while (queued.isNotEmpty()) queued.removeFirst().run()
        scope.runCurrent()
    }

    fun emit(frame: JSONObject, env: String = ENV) {
        queues?.takeIf { env == ENV }?.let { return it.onTextFrame(sockets.getValue(env), frame.toString()) }
        bridge.emitInboundFrame(env, sockets.getValue(env), frame.toString())
        scope.runCurrent()
    }

    fun connect(env: String, epoch: Long = 1L) {
        val socketId = bridge.openedManagedSockets.last { it.first == env }.second.socketId
        sockets[env] = socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = env, socketId = socketId, attachmentEpoch = epoch, connected = true,
            ),
        )
    }

    /** The second computer is paired too, and says hello itself. */
    fun connectMacmini(scopes: List<String>) {
        connect(MINI)
        emit(
            JSONObject().put("type", "phone_hello").put("environmentId", MINI).put("label", "macmini").put("phoneId", "phone-1")
                .put("hello", JSONObject().put("hostVersion", "2.5.0").put("capabilities", JSONArray())).put("scopes", JSONArray(scopes)),
            MINI,
        )
    }

    fun sent(method: String): List<JSONObject> = bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }

    /** Answers what is not held, and what the answers lead to. */
    fun pump() {
        scope.runCurrent()
        while (true) {
            val next = bridge.sentRpcs.firstOrNull { it.requestId !in answered && it.method !in held } ?: return
            answered += next.requestId
            val params = JSONObject(next.paramsJson)
            val result = when (next.method) {
                "read_page" -> pages[params.optString("threadId")] ?: page(params.optString("threadId"))
                "list_bots" -> JSONObject().put("bots", JSONArray().put(bot())).toString()
                else -> answers[next.method]?.invoke() ?: "{}"
            }
            val ok = next.method !in refused
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = next.environmentId, requestId = next.requestId, method = next.method,
                    ok = ok, resultJson = if (ok) result else "refused by the computer", errorCodeText = refused[next.method], revision = 1_000L + answered.size,
                ),
            )
            scope.runCurrent()
        }
    }

    /** Lets real background work (the settings measure files) and the test's clock move on until [ready]. */
    fun await(what: String, ready: () -> Boolean) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!ready()) {
            if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for ${what}")
            Thread.sleep(10) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
            scope.advanceTimeBy(50)
            pump()
        }
    }

    fun hello(scopes: List<String> = listOf("orchestration:read", "orchestration:operate"), hello: JSONObject.() -> Unit = {}) = emit(
        JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Mac Studio").put("phoneId", "phone-1")
            .put("hello", JSONObject().put("hostVersion", "2.5.0").put("capabilities", JSONArray()).apply(hello)).put("scopes", JSONArray(scopes)),
    )

    fun hostStatus(change: JSONObject.() -> Unit) = emit(JSONObject().put("type", "host_status").put("contractsVersion", 2).apply(change))

    fun relaysMacmini() = emit(
        JSONObject().put("type", "fleet_summary").put(
            "machines", JSONArray().put(JSONObject().put("nodeId", REMOTE).put("name", "macmini").put("state", "online").put("path", "relay")),
        ),
    )

    fun inbox(vararg items: JSONObject, env: String = ENV) =
        emit(JSONObject().put("type", "inbox").put("subId", "sub-inbox").put("items", JSONArray(items.toList())), env)

    fun lines(threadId: String, vararg lines: JSONObject, machine: String? = null) = emit(
        JSONObject().put("type", "thread_event_batch").put("threadId", threadId).put("lines", JSONArray(lines.toList()))
            .apply { if (machine != null) put("machine", JSONObject().put("nodeId", machine).put("name", "macmini")) },
    )

    fun bot(change: JSONObject.() -> Unit = {}): JSONObject = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("purpose", "")
        .put("sessionThreadId", CHAT).put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus")).apply(change)

    fun showBot(change: JSONObject.() -> Unit = {}) {
        emit(JSONObject().put("type", "cards_reset").put("subId", "sub-cards"))
        emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot(change)))
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "sub-cards"))
    }

    companion object {
        const val ENV = "env-b26"
        const val REMOTE = "node-macmini"
        const val MINI = "env-macmini"
        const val CHAT = "thr-main"
        const val AT = "2026-12-23T08:00:00Z"
        const val NOW_MS = 1_798_012_800_000L

        fun line(seq: Long, type: String, at: String = AT, more: JSONObject.() -> Unit = {}): JSONObject =
            JSONObject().put("seq", seq).put("type", type).put("at", at).apply(more)

        fun page(threadId: String, vararg lines: JSONObject, hasMore: Boolean = false): String =
            JSONObject().put("threadId", threadId).put("hasMore", hasMore).put("lines", JSONArray(lines.toList())).toString()

        /** A summary as the paired computer makes it from another computer's thread card (feeds_inbox.rs). */
        fun summary(kind: String, title: String, threadId: String = "thr-r"): JSONObject = JSONObject()
            .put("id", (if (kind == "decision") "decision" else "pending") + ":$threadId:remote-$REMOTE-$kind").put("kind", kind)
            .put("source", if (kind == "decision") "decision" else "pending_request")
            .put("from", JSONObject().put("threadId", threadId).put("threadTitle", "Release")).put("title", title).put("context", "")
            .put("options", JSONArray()).put("status", "open").put("createdAt", AT).put("updatedAt", AT).put("truncated", true)
            .put("machine", JSONObject().put("nodeId", REMOTE).put("name", "macmini"))

        fun start(
            scope: TestScope, scopes: List<String> = listOf("orchestration:read", "orchestration:operate"), pairsMacmini: Boolean = false, saysHello: Boolean = true,
            hello: JSONObject.() -> Unit = {},
        ): Beta26Computer {
            fun paired(env: String, label: String, node: String) = JSONObject().put("environmentId", env).put("label", label).put("nodeId", node)
                .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=").put("deviceId", "phone-1")
                .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray())
            val pc = Beta26Computer(FakeNativeClientBridge(), scope)
            val store = object : SecureSecretStore {
                private val data = HashMap<String, String>()
                override fun getString(key: String) = data[key]
                override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
                override fun remove(key: String) = data.remove(key) != null
                override fun contains(key: String) = key in data
            }
            store.putString(
                LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
                JSONArray().put(paired(ENV, "Mac Studio", "node-$ENV")).apply { if (pairsMacmini) put(paired(MINI, "macmini", REMOTE)) }.toString(),
            )
            pc.client = LiveGoatCoreClient(
                PenChannel.DEV, pc.bridge, store, UnconfinedTestDispatcher(scope.testScheduler), clockMs = { pc.onClock(); NOW_MS + scope.testScheduler.currentTime },
                penHttpExecute = { request, bytes ->
                    val body = bytes?.toString(Charsets.UTF_8)?.takeIf { it.isNotBlank() }?.let(::JSONObject)
                    val path = request.optString("path")
                    if (request.optString("method") == "POST" && body != null) pc.posts += path to body
                    val (status, text) = pc.http[path]?.invoke(body) ?: (404 to "{}")
                    request.optString("sinkPath").takeIf { it.isNotBlank() }?.let { File(it).writeText(text) }
                    JSONObject().put("status", status).put("body", text).put("bytesWritten", text.toByteArray().size.toLong())
                },
            )
            scope.runCurrent()
            pc.connect(ENV)
            if (!saysHello) return pc
            pc.hello(scopes, hello)
            pc.relaysMacmini()
            pc.showBot()
            pc.pump()
            return pc
        }
    }
}

/** One screen with its own recomposer: Compose's shared one stays bound to the looper of the first Robolectric test. */
@OptIn(ExperimentalComposeUiApi::class)
internal class Beta26Ui(content: @Composable () -> Unit) {
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    private val frameClock = BroadcastFrameClock()
    private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frameClock
    private val recomposer = Recomposer(uiContext)
    private val recomposeJob = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
    private var frameNanos = 0L
    private val view = ComposeView(controller.get())

    init {
        view.setParentCompositionContext(recomposer)
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        view.setContent { GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator) { content() } } }
        controller.get().setContentView(view)
        settle()
    }

    fun settle() = repeat(8) {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
        frameNanos += 50_000_000L
        frameClock.sendFrame(frameNanos)
        roots().forEach { it.measureAndLayoutForTest() }
        shadowOf(Looper.getMainLooper()).idle()
    }

    private fun roots(): List<ViewRootForTest> = buildList {
        fun walk(v: android.view.View) {
            if (v is ViewRootForTest) add(v)
            if (v is android.view.ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
        }
        android.view.inspector.WindowInspector.getGlobalWindowViews().forEach(::walk)
    }

    private fun nodes(): List<SemanticsNode> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }

    private fun textsOf(node: SemanticsNode): List<String> =
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } + node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            listOfNotNull(node.config.getOrNull(SemanticsProperties.EditableText)?.text)

    private fun clickable(label: String) =
        nodes().filter { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.OnClick) != null }

    fun texts(): List<String> = nodes().flatMap(::textsOf)
    fun has(text: String): Boolean = texts().any { it.contains(text) }
    fun canClick(label: String): Boolean = clickable(label).any { it.config.getOrNull(SemanticsProperties.Disabled) == null }
    fun isSelected(label: String): Boolean = nodes().any { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsProperties.Selected) == true }
    fun heightOf(label: String): Int = clickable(label).first().size.height

    fun click(label: String) {
        val target = clickable(label).firstOrNull { it.config.getOrNull(SemanticsProperties.Disabled) == null } ?: throw AssertionError("No enabled '$label' in ${texts()}")
        target.config[SemanticsActions.OnClick].action?.invoke()
        settle()
    }

    fun type(fieldLabel: String, text: String) {
        val field = nodes().lastOrNull { node -> textsOf(node).any { it == fieldLabel } && node.config.getOrNull(SemanticsActions.SetText) != null }
            ?: throw AssertionError("No '$fieldLabel' field in ${texts()}")
        field.config[SemanticsActions.SetText].action?.invoke(AnnotatedString(text))
        settle()
    }

    fun close() {
        view.disposeComposition()
        shadowOf(Looper.getMainLooper()).idle()
        recomposer.cancel()
        recomposeJob.cancel()
        controller.pause().stop().destroy()
    }
}
