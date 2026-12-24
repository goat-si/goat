package si.goat.mobile.features.settings.bot.connectapps

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import org.json.JSONArray
import org.json.JSONObject
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder

/** The phone's real client against a fake computer that answers the connector routes. */
/** [purgeSheet] false is the app as it ships. True is the app once it has the sheet that explains the deletion. */
internal class LiveComputer(private val envIds: List<Pair<String, String>>, private val purgeSheet: Boolean = true) {
    val bridge = FakeNativeClientBridge()
    lateinit var client: LiveGoatCoreClient
    lateinit var viewModel: SettingsSuiteViewModel
    var snapshot = JSONObject()
    var snapshotStatus = 200
    /** Answers for a POST by path. A path without one is accepted. */
    val answers = mutableMapOf<String, (JSONObject) -> Pair<Int, String>>()
    val requests = java.util.concurrent.CopyOnWriteArrayList<Triple<String, String, String?>>()

    private fun answer(method: String, path: String, body: String?): Pair<Int, String> {
        requests += Triple(method, path, body)
        return when {
            method == "GET" && path == "/api/connectors/snapshot" -> snapshotStatus to snapshot.toString()
            method == "GET" && path == "/api/connectors/bots" -> 200 to """{"bots":[]}"""
            path in answers -> answers.getValue(path)(JSONObject(body.orEmpty()))
            path == "/api/connectors/oauth/login" -> 200 to """{"authorizationUrl":"https://accounts.example/authorize?state=st-1"}"""
            method == "POST" && path.startsWith("/api/connectors/") -> 200 to "{}"
            else -> 404 to "{}"
        }
    }

    fun posts(path: String): List<JSONObject> = requests.filter { it.first == "POST" && it.second == path }.map { JSONObject(it.third!!) }

    private lateinit var socketId: String

    /** The provider that answers for the main bot, as the computer lists it (goat2-contracts probe.rs ServerProviderAuth). */
    fun useAi(driver: String, source: String? = "subscription_oauth", plan: String? = null, email: String? = "jun@example.com", change: JSONObject.() -> Unit = {}) {
        val auth = JSONObject().put("status", "authenticated").put("source", source).put("planTier", plan).put("email", email).apply(change)
        val provider = JSONObject().put("instanceId", driver).put("driver", driver).put("probe", JSONObject().put("installed", true).put("auth", auth))
        val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("purpose", "").put("sessionThreadId", "thr-main")
            .put("defaultModelSelection", JSONObject().put("instanceId", driver).put("model", "m"))
        val env = envIds.first().first
        bridge.emitInboundFrame(env, socketId, """{"type":"cards_reset","subId":"sub-cards"}""")
        bridge.emitInboundFrame(env, socketId, JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot).toString())
        bridge.emitInboundFrame(env, socketId, """{"type":"cards_caught_up","subId":"sub-cards"}""")
        bridge.emitInboundFrame(env, socketId, JSONObject().put("type", "providers").put("providers", JSONArray().put(provider)).toString())
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    fun attach(scope: TestScope) {
        val context = RuntimeEnvironment.getApplication()
        val store = MemorySecrets()
        val hosts = JSONArray()
        envIds.forEach { (id, label) ->
            hosts.put(
                JSONObject().put("environmentId", id).put("label", label).put("nodeId", "node-$id")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 })).put("deviceId", "phone-1")
                    .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            )
        }
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, hosts.toString())
        client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler), applicationContext = context,
            penHttpExecute = { request, bytes ->
                val (status, body) = answer(request.optString("method", "GET"), request.optString("path"), bytes?.toString(Charsets.UTF_8))
                request.optString("sinkPath").takeIf { it.isNotBlank() }?.let { File(it).writeText(body) }
                JSONObject().put("status", status).put("body", body).put("bytesWritten", body.toByteArray().size.toLong())
            },
        )
        if (purgeSheet) (client.settingsSuite as LiveSettingsSuiteService).googleDisconnectPurgeConfirmationUIImplemented = true
        scope.runCurrent()
        viewModel = SettingsSuiteViewModelHolder().forClient(client, context)
        val (envId, label) = envIds.first()
        socketId = bridge.openedManagedSockets.last { it.first == envIds.first().first }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = envId,
                socketId = socketId, attachmentEpoch = 1L, connected = true,
            ),
        )
        bridge.emitInboundFrame(
            envId, socketId,
            JSONObject().put("type", "phone_hello").put("environmentId", envId).put("label", label).put("phoneId", "phone-1")
                .put("hello", JSONObject().put("protocolVersion", 2).put("hostVersion", "2.5.0").put("capabilities", JSONArray()))
                .put("scopes", JSONArray(listOf("orchestration:read", "orchestration:operate", "settings:write"))).toString(),
        )
        scope.runCurrent()
    }

    private class MemorySecrets : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }
}

/** One screen with its own recomposer: Compose's shared one stays bound to the first Robolectric test's looper. */
@OptIn(ExperimentalComposeUiApi::class)
internal class TestScreen(dark: Boolean = false, content: @Composable () -> Unit) {
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    private val frameClock = BroadcastFrameClock()
    private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frameClock
    private val recomposer = Recomposer(uiContext)
    private val job = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
    private var frameNanos = 0L
    private val view = ComposeView(controller.get())
    val density: Float get() = controller.get().resources.displayMetrics.density

    init {
        androidx.core.view.WindowCompat.setDecorFitsSystemWindows(controller.get().window, false)
        view.setParentCompositionContext(recomposer)
        view.setContent {
            GoatNativeTheme(darkTheme = dark) {
                androidx.compose.material3.Surface(androidx.compose.ui.Modifier.fillMaxSize(), color = si.goat.mobile.designsystem.theme.GoatTheme.colors.screen) { content() }
            }
        }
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

    fun await(what: String, ready: () -> Boolean) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!ready()) {
            if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what in ${texts()}")
            Thread.sleep(20) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
            settle()
        }
    }

    private fun windows(): List<android.view.View> = android.view.inspector.WindowInspector.getGlobalWindowViews()

    private fun roots(): List<ViewRootForTest> = buildList {
        fun walk(v: android.view.View) {
            if (v is ViewRootForTest) add(v)
            if (v is android.view.ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
        }
        windows().forEach(::walk)
    }

    fun nodes(merged: Boolean = true): List<SemanticsNode> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = merged) }

    private fun textsOf(node: SemanticsNode): List<String> =
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() + listOfNotNull(node.config.getOrNull(SemanticsProperties.Error))

    fun texts(): List<String> = nodes().flatMap(::textsOf)
    fun has(text: String): Boolean = texts().any { it.contains(text) }

    private fun clickable(label: String) =
        nodes().filter { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.OnClick) != null }

    private fun SemanticsNode.enabled() = config.getOrNull(SemanticsProperties.Disabled) == null
    fun canClick(label: String): Boolean = clickable(label).any { it.enabled() }

    fun click(label: String) {
        val target = clickable(label).lastOrNull { it.enabled() } ?: throw AssertionError("No enabled '$label' in ${texts()}")
        target.config[SemanticsActions.OnClick].action?.invoke()
        settle()
    }

    fun type(field: String, text: String) {
        val target = nodes().lastOrNull { node -> textsOf(node).any { it == field } && node.config.getOrNull(SemanticsActions.SetText) != null }
            ?: throw AssertionError("No '$field' field in ${texts()}")
        target.config[SemanticsActions.SetText].action?.invoke(AnnotatedString(text))
        settle()
    }

    fun fieldText(field: String): String? = nodes().lastOrNull { node ->
        textsOf(node).any { it == field } && node.config.getOrNull(SemanticsActions.SetText) != null
    }?.config?.getOrNull(SemanticsProperties.EditableText)?.text

    fun isSelected(label: String): Boolean =
        nodes().any { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsProperties.Selected) == true }

    fun isChecked(label: String): Boolean? = nodes().lastOrNull { node ->
        textsOf(node).any { it == label } && node.config.getOrNull(SemanticsProperties.ToggleableState) != null
    }?.config?.getOrNull(SemanticsProperties.ToggleableState)?.let { it == androidx.compose.ui.state.ToggleableState.On }

    fun clickContaining(text: String) {
        val target = nodes().last { node -> textsOf(node).any { it.contains(text) } && node.config.getOrNull(SemanticsActions.OnClick) != null }
        target.config[SemanticsActions.OnClick].action?.invoke()
        settle()
    }

    fun scrollToIndex(index: Int) {
        nodes().filter { it.config.getOrNull(SemanticsActions.ScrollToIndex) != null }.maxByOrNull { it.boundsInWindow.height }
            ?.config?.getOrNull(SemanticsActions.ScrollToIndex)?.action?.let { runCatching { it(index) } }
        settle()
    }

    fun scrollToEnd() {
        repeat(12) {
            nodes().filter { it.config.getOrNull(SemanticsActions.ScrollToIndex) != null }.maxByOrNull { it.boundsInWindow.height }
                ?.config?.getOrNull(SemanticsActions.ScrollBy)?.action?.invoke(0f, 4_000f)
            settle()
        }
    }

    /** How far down the lowest of these rows reaches, in dp. */
    fun lastRowBottom(vararg names: String): Float = nodes().filter { node ->
        textsOf(node).any { it in names } && node.config.getOrNull(SemanticsActions.OnClick) != null
    }.maxOf { it.positionInWindow.y + it.size.height } / density

    /** Where the text of an input is, in dp. */
    fun field(label: String): Rect {
        val box = nodes().last { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.SetText) != null }.boundsInWindow
        return Rect(box.left / density, box.top / density, box.right / density, box.bottom / density)
    }

    /** The keyboard as the system reports it. Zero closes it. */
    fun keyboard(heightDp: Int) {
        val insets = androidx.core.view.WindowInsetsCompat.Builder()
            .setInsets(androidx.core.view.WindowInsetsCompat.Type.ime(), androidx.core.graphics.Insets.of(0, 0, 0, (heightDp * density).toInt()))
            .setVisible(androidx.core.view.WindowInsetsCompat.Type.ime(), heightDp > 0).build()
        windows().forEach { androidx.core.view.ViewCompat.dispatchApplyWindowInsets(it, insets) }
        settle()
    }

    private fun topWindow() = windows().last()

    /** The system Back key on the window in front. */
    fun pressBack() {
        val window = topWindow()
        listOf(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.ACTION_UP).forEach { window.dispatchKeyEvent(android.view.KeyEvent(it, android.view.KeyEvent.KEYCODE_BACK)) }
        settle()
    }

    /** A touch beside the dialog in front. */
    fun tapOutside() {
        val dialog = org.robolectric.shadows.ShadowDialog.getLatestDialog()
        val event = android.view.MotionEvent.obtain(0L, 0L, android.view.MotionEvent.ACTION_OUTSIDE, -50f, -50f, 0)
        val down = android.view.MotionEvent.obtain(0L, 0L, android.view.MotionEvent.ACTION_DOWN, -50f, -50f, 0)
        val up = android.view.MotionEvent.obtain(0L, 10L, android.view.MotionEvent.ACTION_UP, -50f, -50f, 0)
        listOf(event, down, up).forEach { dialog.onTouchEvent(it) }
        settle()
    }

    /** Lazy lists compose only what is near the screen, so this moves on until [label] exists. */
    fun scrollTo(label: String) {
        repeat(60) { index ->
            if (has(label)) return
            nodes().firstNotNullOfOrNull { it.config.getOrNull(SemanticsActions.ScrollToIndex)?.action }?.let { runCatching { it(index) } }
            settle()
        }
        throw AssertionError("No '$label' after scrolling; saw ${texts()}")
    }

    /** Where the touch target named [label] is, in dp. */
    fun bounds(label: String): Rect {
        val node = clickable(label).lastOrNull() ?: nodes().lastOrNull { textsOf(it).any { text -> text == label } }
            ?: throw AssertionError("No '$label' in ${texts()}")
        val box = node.boundsInWindow
        return Rect(box.left / density, box.top / density, box.right / density, box.bottom / density)
    }

    /** The laid out text [label], to ask whether it was cut. */
    fun textLayout(label: String): TextLayoutResult {
        val node = nodes(merged = false).last { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } }
        val results = mutableListOf<TextLayoutResult>()
        node.config[SemanticsActions.GetTextLayoutResult].action?.invoke(results)
        return results.first()
    }

    /** True when the end of the text is missing. Compose's hasVisualOverflow also counts unused room on a single line. */
    fun isCut(label: String): Boolean = textLayout(label).let { text -> text.didOverflowHeight || (0 until text.lineCount).any(text::isLineEllipsized) }

    /** The web page the app asked the phone to open last. */
    fun openedPage(): String? = shadowOf(controller.get()).nextStartedActivity?.dataString

    /** Writes what is on screen when GOAT_RENDER_DIR names a folder. */
    fun capture(name: String) {
        val dir = System.getenv("GOAT_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File) ?: return
        dir.mkdirs()
        val decor = controller.get().window.decorView
        val bitmap = Bitmap.createBitmap(decor.width, decor.height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        windows().forEachIndexed { index, window ->
            canvas.save()
            if (index > 0) {
                canvas.drawColor(0x52000000)
                canvas.translate((decor.width - window.width) / 2f, (decor.height - window.height) / 2f)
            }
            window.draw(canvas)
            canvas.restore()
        }
        File(dir, "$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    fun close() {
        view.disposeComposition()
        shadowOf(Looper.getMainLooper()).idle()
        recomposer.cancel()
        job.cancel()
        controller.pause().stop().destroy()
    }
}

/** The connectors snapshot in the shape the computer sends it (goat2-contracts connector.rs ConnectorsSnapshot). */
internal object Wire {
    fun catalogApp(
        id: String, name: String, auth: String = "oauth_dcr", category: String = "official_remote_mcp", change: JSONObject.() -> Unit = {},
    ): JSONObject = JSONObject().put("id", id).put("displayName", name).put("category", category).put("tier", "tier1_mcp")
        .put("availability", "ready").put("authMode", auth).put("requiresAppRegistration", auth == "oauth_byo_client_id")
        .put("description", "$name via official $name MCP").put("transport", "http").put("oauthSupported", auth.startsWith("oauth"))
        .put("byoClientIdSupported", auth.startsWith("oauth")).apply(change)

    fun google(id: String, name: String) = catalogApp(id, name, "oauth_byo_client_id", "google_workspace")

    fun channelApp(id: String, name: String) = catalogApp(id, name, "first_party_channel", "first_party_channel") { put("channelPlatform", id) }

    fun connector(id: String, state: String, health: String = "healthy", change: JSONObject.() -> Unit = {}): JSONObject = JSONObject()
        .put("id", id).put("displayName", id).put("onboardingState", state).put("health", health).put("enabled", true).put("catalogPresetId", id)
        .put("surfaceHash", "sha-$id").put("accounts", JSONArray())
        .put("spec", JSONObject().put("tierKind", "mcp").put("transport", "http").put("oauth_supported", true).put("byo_client_id_supported", true))
        .apply(change)

    fun account(id: String, label: String, needsSignIn: Boolean = false, isDefault: Boolean = true, email: String? = null): JSONObject = JSONObject()
        .put("id", id).put("label", label).put("authKind", "oauth").put("isDefault", isDefault).put("needsSignIn", needsSignIn)
        .apply { if (email != null) put("email", email) }

    fun channel(platform: String, connected: Boolean): JSONObject =
        JSONObject().put("platform", platform).put("displayName", platform).put("connected", connected).put("settingsPath", "/settings/channels")

    /** The catalog of a computer that still lists GitHub (goat2-host-connectors catalog.rs without it): Figma waits for its provider, Apple Apps is not released, the rest has no newer field. */
    fun starterCatalog(): JSONArray = JSONArray(
        listOf(
            channelApp("github", "GitHub"), catalogApp("notion", "Notion"), catalogApp("linear", "Linear"), catalogApp("figma", "Figma") { put("unavailableReason", "needs_provider_approval") },
            catalogApp("sentry", "Sentry"), catalogApp("supabase", "Supabase"), catalogApp("cloudflare", "Cloudflare"),
            google("gmail", "Gmail"), google("google-calendar", "Google Calendar"), google("google-drive", "Google Drive"),
            google("google-docs", "Google Docs"), google("google-sheets", "Google Sheets"), google("google-slides", "Google Slides"),
            catalogApp("apple-apps", "Apple Apps (macOS)", "local_stdio", "local_desktop_mcp") { put("macosOnly", true).put("transport", "stdio").put("unavailableReason", "not_released") },
            channelApp("slack", "Slack"), channelApp("discord", "Discord"), channelApp("telegram", "Telegram"),
            catalogApp("generic-rest-api-key", "REST API", "phase2_declarative", "declarative_template") { put("availability", "phase2_declarative") },
        ),
    )

    fun snapshot(vararg connectors: JSONObject, change: JSONObject.() -> Unit = {}): JSONObject = JSONObject().put("machineId", "m1").put("isLocal", true)
        .put("connectors", JSONArray(connectors.toList())).put("catalog", starterCatalog())
        .put("channels", JSONArray(listOf(channel("github", false), channel("slack", false), channel("discord", false), channel("telegram", false))))
        .apply(change)

    /** One consent ruling as the computer sends it (goat2-client-core connectors google.rs). */
    fun ruling(policy: String = "personal_plan_confirm", fingerprint: String? = "fp-1", provider: String = "codex", change: JSONObject.() -> Unit = {}): JSONObject =
        JSONObject().put("policy", policy).put("providerId", provider).put("planTier", "plus").put("fingerprint", fingerprint).apply(change)
}

/** The answer as an app reads it that has the sheet about the deletion. The app as it ships leaves the parameter out. */
internal fun appsWithPurgeSheet(snapshot: JSONObject): ConnectAppsInput =
    LiveSettingsSuiteParsers.parseConnectorsSnapshot(snapshot, null, googlePurgeSheet = true).apps

/** What a computer has to send before a Google app can be connected. [Wire.snapshot] is a computer of today, which sends neither. */
internal fun JSONObject.googleOpen(): JSONObject = put("googleDisconnectPurgeSupported", true).also { if (!has("googleAiTransfer")) put("googleAiTransfer", Wire.ruling()) }
